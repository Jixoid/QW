// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::collections::BTreeMap;

use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir::{self as hir, ExprCategory, PushOkApi};
use qwc_ast::{self as ast, Ident};
use qwc_string_interner::Sid;

use super::{helper, list_p::List, operator_p, variant_p::VariantLow};
use crate::{Ctx, ExprLow, FunCtx};


enum Pat {
	Any,
	Bind(Ident),
	Case {
		case: u32,
		subs: Vec<Pat>,
	},
	/// The parts of a tuple or array that are looked at, by index.
	Parts(Vec<Part>),
	Value(hir::ExprId),
}

impl Pat {
	fn is_irrefutable(&self) -> bool {
		match self {
			Pat::Any | Pat::Bind(_) => true,
			Pat::Parts(parts) => parts.iter().all(|part| part.pat.is_irrefutable()),
			Pat::Case { .. } | Pat::Value(_) => false,
		}
	}
}

struct Part {
	idx: u32,
	step: Step,
	ty: hir::TypeId,
	pat: Pat,
}

#[derive(Copy, Clone)]
pub enum Root {
	/// A value kept in a hidden local.
	Local(u32),
	/// A place that evaluates to itself every time, looked at where it is.
	Expr(hir::ExprId),
}

/// A place inside another: payloads, tuple fields and array elements.
#[derive(Clone)]
pub struct Place {
	pub root: Root,
	pub steps: Vec<Step>,
}

#[derive(Copy, Clone)]
pub enum Step {
	Payload(u32),
	Field(u32),
	Elem(u32),
}


/// `match x { pattern => value, ... }`, lowered to a chain of `if`s over a hidden local.
pub struct MatchLow;

impl MatchLow {
	#[allow(clippy::too_many_arguments)]
	pub fn low(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		it: &ast::Expr,
		cond: ast::ExprId,
		arms: ast::ThingRng,
		want: Option<hir::TypeId>,
	) -> Status<hir::ExprId> {
		let scrut = ExprLow::low(ctx, fctx, sum, cond)?;
		let scrut_ty = ctx.resolve_infer(ctx.cre.get(scrut).ety);
		let scrut_pos = ctx.src.get(cond).pos;
		// Looking at a place does not move out of it; only a binding does.
		let hidden = (!Self::is_path(ctx, scrut))
			.then(|| ctx.loc.insert_hidden(ctx.sin.sid_core(), scrut_ty, it.pos));
		let root = Place {
			root: hidden.map_or(Root::Expr(scrut), Root::Local),
			steps: vec![],
		};

		let mut lowered = vec![];
		for arm in ctx.src.extra_get(arms) {
			let ast::ThingKind::MatchArm(pat, body) = ctx.src.get(arm).kind else {
				unreachable!()
			};
			let pat = Self::pat(ctx, fctx, sum, pat, scrut_ty)?;

			ctx.loc.push_scope(ctx.src.get(arm).pos);
			let test = Self::test(ctx, sum, &root, scrut_ty, &pat, scrut_pos);
			let then = Self::arm(ctx, fctx, sum, &root, scrut_ty, &pat, body, want);
			ctx.loc.pop_scope();
			let (test, then) = (test?, then?);
			lowered.push((pat, test, then));
		}

		let pats: Vec<&Pat> = lowered.iter().map(|(pat, ..)| pat).collect();
		if !Cover::all(ctx, &pats, scrut_ty) {
			let name = ctx.type_name(sum, scrut_ty);
			ret_err!(
				sum,
				Message::error(
					MATCH_DOES_NOT_COVER_X.args(&[&name]),
					Label::new_pos(it.pos)
				)
			);
		}

		let mut ety = None;
		for &(_, _, then) in &lowered {
			let (then_ty, then_pos) = (ctx.cre.get(then).ety, ctx.cre.get(then).pos);
			ety = Some(match ety {
				None => then_ty,
				Some(prev) => helper::find_duo_res_ty(ctx, sum, then_pos, prev, Some(then_ty))?,
			});
		}
		let ety = ety.unwrap_or(ctx.prims.ty_never);
		for (_, _, then) in &mut lowered {
			*then = VariantLow::fit(ctx, ety, Some(*then), it.pos).unwrap();
		}

		// The last arm needs no test, since the arms cover every value; an arm without a test
		// hides the ones after it.
		let mut chain = None;
		for (_, test, then) in lowered.into_iter().rev() {
			chain = Some(match (chain, test) {
				(Some(elsb), Some(cond)) => Self::expr(
					ctx,
					hir::ExprKind::If {
						cond,
						then,
						elsb: Some(elsb),
					},
					it.pos,
					ety,
				),
				_ => then,
			});
		}

		let Some(local) = hidden else {
			let stmt = ctx.cre.extra::<hir::Expr>(&[]);
			return Success(Self::expr(
				ctx,
				hir::ExprKind::Block { stmt, expr: chain },
				it.pos,
				ety,
			));
		};
		let init = hir::Expr {
			kind: hir::ExprKind::Let { local, init: scrut },
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: ctx.prims.ty_unit,
		}
		.push(ctx.cre);
		let stmt = ctx.cre.extra(&[init]);

		hir::Expr {
			kind: hir::ExprKind::Block { stmt, expr: chain },
			category: ExprCategory::RValue,
			pos: it.pos,
			ety,
		}
		.push_ok(ctx.cre)
	}

	pub fn is_path(ctx: &Ctx, id: hir::ExprId) -> bool {
		match ctx.cre.get(id).kind {
			hir::ExprKind::LocalRef(_) => true,
			hir::ExprKind::GlobalRef(item) => {
				matches!(ctx.get(item).kind, hir::ItemKind::Variable { .. })
			}
			hir::ExprKind::Field { target, .. } | hir::ExprKind::Deref(target, false) => {
				Self::is_path(ctx, target)
			}
			_ => false,
		}
	}

	/// The body of one arm with its bindings in front.
	#[allow(clippy::too_many_arguments)]
	fn arm(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		root: &Place,
		ty: hir::TypeId,
		pat: &Pat,
		body: ast::ExprId,
		want: Option<hir::TypeId>,
	) -> Status<hir::ExprId> {
		let pos = ctx.src.get(body).pos;

		let mut binds = vec![];
		Self::binds(ctx, root, ty, pat, &mut binds);
		let mut lets = vec![];
		for (name, place, ty) in binds {
			let init = Self::place(ctx, &place, name.into());
			let local = ctx.loc.insert(name.sid(), ty, false, name);
			lets.push(Self::expr(
				ctx,
				hir::ExprKind::Let { local, init },
				name.into(),
				ctx.prims.ty_unit,
			));
		}

		let body = ExprLow::low_branch(ctx, fctx, sum, body, want)?;
		let then = if lets.is_empty() {
			body
		} else {
			let body_ty = ctx.cre.get(body).ety;
			let stmt = ctx.cre.extra(&lets);
			Self::expr(
				ctx,
				hir::ExprKind::Block {
					stmt,
					expr: Some(body),
				},
				pos,
				body_ty,
			)
		};

		Success(then)
	}

	fn pat(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		id: ast::ExprId,
		ty: hir::TypeId,
	) -> Status<Pat> {
		let it = ctx.src.get(id);
		match it.kind {
			ast::ExprKind::Wildcard => return Success(Pat::Any),

			ast::ExprKind::Nick(name) => match Self::case_named(ctx, ty, name.sid()) {
				Some(case) => {
					ctx.note_member(name, ty, name.sid());
					return Self::case_pat(ctx, fctx, sum, ty, case, name, &[], it.pos);
				}
				None => return Success(Pat::Bind(name)),
			},

			ast::ExprKind::Path(_) => {
				if let Some((case, name)) = Self::path_case(ctx, ty, id) {
					return Self::case_pat(ctx, fctx, sum, ty, case, name, &[], it.pos);
				}
			}

			ast::ExprKind::Call { callee, args } => {
				if let Some((case, name)) = Self::path_case(ctx, ty, callee) {
					let args: Vec<_> = ctx.src.extra_get(args).collect();
					return Self::case_pat(ctx, fctx, sum, ty, case, name, &args, it.pos);
				}
			}

			ast::ExprKind::Unit if ctx.get(ty).kind == hir::TypeKind::Unit => {
				return Success(Pat::Any);
			}

			ast::ExprKind::Tuple(subs) => {
				let list = List::tuple(ctx, sum, ty, it.pos)?;
				return Self::list_pat(ctx, fctx, sum, &list, subs, it.pos);
			}

			ast::ExprKind::Array(subs) => {
				let list = List::array(ctx, sum, ty, it.pos)?;
				return Self::list_pat(ctx, fctx, sum, &list, subs, it.pos);
			}

			_ => {}
		}

		Success(Pat::Value(ExprLow::low(ctx, fctx, sum, id)?))
	}

	fn list_pat(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		list: &List,
		subs: ast::ExprRng,
		pos: Span,
	) -> Status<Pat> {
		let subs: Vec<_> = ctx.src.extra_get(subs).collect();
		let mut parts = vec![];
		for (sub, idx) in list.spread(ctx, sum, &Self::rests(ctx, &subs), pos)? {
			let (step, ty) = list.part(idx);
			let ty = ctx.resolve_infer(ty);
			let pat = Self::pat(ctx, fctx, sum, subs[sub], ty)?;
			parts.push(Part { idx, step, ty, pat });
		}
		Success(Pat::Parts(parts))
	}

	fn rests(ctx: &Ctx, subs: &[ast::ExprId]) -> Vec<bool> {
		let is_rest = |&sub: &ast::ExprId| matches!(ctx.src.get(sub).kind, ast::ExprKind::Rest);
		subs.iter().map(is_rest).collect()
	}

	#[allow(clippy::too_many_arguments)]
	fn case_pat(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		ty: hir::TypeId,
		case: u32,
		name: Ident,
		args: &[ast::ExprId],
		pos: Span,
	) -> Status<Pat> {
		let fields = Self::fields(ctx, ty, case);
		let rests = Self::rests(ctx, args);
		let Some(spread) = List::spread_over(sum, &rests, fields.len(), pos)? else {
			ret_err!(
				sum,
				Message::error(
					CASE_X_CARRIES_X_VALUES_PATTERN_HAS_X.args(&[
						name.str(ctx.far),
						&fields.len().to_string(),
						&rests.iter().filter(|&&rest| !rest).count().to_string()
					]),
					Label::new_pos(pos)
				)
			);
		};

		let mut subs: Vec<Pat> = fields.iter().map(|_| Pat::Any).collect();
		for (arg, idx) in spread {
			let field_ty = ctx.resolve_infer(fields[idx as usize].1);
			subs[idx as usize] = Self::pat(ctx, fctx, sum, args[arg], field_ty)?;
		}
		Success(Pat::Case { case, subs })
	}

	/// The values a case carries, each with the step that reaches it from the payload.
	fn fields(ctx: &Ctx, ty: hir::TypeId, case: u32) -> Vec<(Option<Step>, hir::TypeId)> {
		let payload = VariantLow::payload(ctx, ty, case);
		match ctx.get(payload).kind {
			hir::TypeKind::Unit => vec![],
			hir::TypeKind::Tuple(rng) => ctx
				.get_krate(payload.cid())
				.extra_get(rng)
				.enumerate()
				.map(|(i, ty)| (Some(Step::Field(i as u32)), ty))
				.collect(),
			_ => vec![(None, payload)],
		}
	}

	fn case_named(ctx: &Ctx, ty: hir::TypeId, sid: Sid) -> Option<u32> {
		let krate = ctx.get_krate(ty.cid());
		let hir::TypeKind::ItemVariant { cases, .. } = krate.get(ty).kind else {
			return None;
		};
		krate
			.extra_get(cases)
			.position(|id| matches!(*krate.get(id), hir::Thing::Case(name, ..) if name == sid))
			.map(|i| i as u32)
	}

	/// `V::Case` or `Case` naming a case of `ty`.
	fn path_case(ctx: &Ctx, ty: hir::TypeId, id: ast::ExprId) -> Option<(u32, Ident)> {
		let name = match ctx.src.get(id).kind {
			ast::ExprKind::Nick(name) => name,
			ast::ExprKind::Path(rng) => {
				let last = ctx.src.extra_get(rng).last()?;
				let ast::ExprKind::Nick(name) = ctx.src.get(last).kind else {
					return None;
				};
				name
			}
			_ => return None,
		};
		let case = Self::case_named(ctx, ty, name.sid())?;
		ctx.note_member(name, ty, name.sid());
		Some((case, name))
	}

	fn test(
		ctx: &mut Ctx,
		sum: &mut Summary,
		place: &Place,
		ty: hir::TypeId,
		pat: &Pat,
		pos: Span,
	) -> Status<Option<hir::ExprId>> {
		match *pat {
			Pat::Any | Pat::Bind(_) => Success(None),
			Pat::Value(val) => {
				let lhs = Self::place(ctx, place, pos);
				if let Success(eq) = operator_p::low_eq(ctx, &mut Summary::new(), pos, lhs, val) {
					return Success(Some(eq));
				}
				// A comparison that is refused is the pattern's fault, not the matched value's.
				let val_pos = ctx.cre.get(val).pos;
				Success(Some(operator_p::low_eq(ctx, sum, val_pos, lhs, val)?))
			}
			Pat::Case { case, ref subs } => {
				let val = Self::place(ctx, place, pos);
				let mut test = Self::expr(
					ctx,
					hir::ExprKind::VariantIs { val, case },
					pos,
					ctx.prims.ty_bool,
				);
				for (sub, (step, field_ty)) in subs.iter().zip(Self::fields(ctx, ty, case)) {
					let inner = place.then(case, step);
					if let Some(sub_test) = Self::test(ctx, sum, &inner, field_ty, sub, pos)? {
						test = Self::both(ctx, test, sub_test, pos);
					}
				}
				Success(Some(test))
			}
			Pat::Parts(ref parts) => {
				let mut test = None;
				for part in parts {
					let inner = place.with(part.step);
					if let Some(sub) = Self::test(ctx, sum, &inner, part.ty, &part.pat, pos)? {
						test = Some(match test {
							Some(test) => Self::both(ctx, test, sub, pos),
							None => sub,
						});
					}
				}
				Success(test)
			}
		}
	}

	/// `then`, looked at only if `cond` holds.
	fn both(ctx: &mut Ctx, cond: hir::ExprId, then: hir::ExprId, pos: Span) -> hir::ExprId {
		let ty_bool = ctx.prims.ty_bool;
		let no = hir::ExprKind::Const(hir::Const::Bool(false));
		let elsb = Some(Self::expr(ctx, no, pos, ty_bool));
		Self::expr(ctx, hir::ExprKind::If { cond, then, elsb }, pos, ty_bool)
	}

	fn binds(
		ctx: &Ctx,
		place: &Place,
		ty: hir::TypeId,
		pat: &Pat,
		out: &mut Vec<(Ident, Place, hir::TypeId)>,
	) {
		match *pat {
			Pat::Bind(name) => out.push((name, place.clone(), ty)),
			Pat::Case { case, ref subs } => {
				for (sub, (step, field_ty)) in subs.iter().zip(Self::fields(ctx, ty, case)) {
					Self::binds(ctx, &place.then(case, step), field_ty, sub, out);
				}
			}
			Pat::Parts(ref parts) => {
				for part in parts {
					Self::binds(ctx, &place.with(part.step), part.ty, &part.pat, out);
				}
			}
			Pat::Any | Pat::Value(_) => {}
		}
	}

	pub fn place(ctx: &mut Ctx, place: &Place, pos: Span) -> hir::ExprId {
		let mut cur = match place.root {
			Root::Local(local) => hir::Expr {
				kind: hir::ExprKind::LocalRef(local),
				category: ExprCategory::lvalue(false),
				pos,
				ety: ctx.loc.get_local(local).ty,
			}
			.push(ctx.cre),
			Root::Expr(expr) => expr,
		};

		for &step in &place.steps {
			let cur_ty = ctx.cre.get(cur).ety;
			let (kind, ety) = match step {
				Step::Payload(case) => (
					hir::ExprKind::VariantPayload { val: cur, case },
					VariantLow::payload(ctx, cur_ty, case),
				),
				Step::Field(idx) => {
					let (hir::TypeKind::Tuple(rng) | hir::TypeKind::ItemTuple { fields: rng, .. }) =
						ctx.get(cur_ty).kind
					else {
						unreachable!()
					};
					let field = ctx
						.get_krate(cur_ty.cid())
						.extra_get(rng)
						.nth(idx as usize)
						.unwrap();
					(hir::ExprKind::Field { target: cur, idx }, field)
				}
				Step::Elem(idx) => {
					let hir::TypeKind::Array(elem, _) = ctx.get(cur_ty).kind else {
						unreachable!()
					};
					let index = Self::expr(
						ctx,
						hir::ExprKind::Const(hir::Const::U64(idx as u64)),
						pos,
						ctx.prims.ty_usize,
					);
					(
						hir::ExprKind::Index {
							target: cur,
							index,
							volatile: false,
							checked: false,
						},
						elem,
					)
				}
			};
			cur = Self::expr(ctx, kind, pos, ety);
		}
		cur
	}

	pub fn expr(ctx: &mut Ctx, kind: hir::ExprKind, pos: Span, ety: hir::TypeId) -> hir::ExprId {
		hir::Expr {
			kind,
			category: ExprCategory::RValue,
			pos,
			ety,
		}
		.push(ctx.cre)
	}
}

impl Place {
	pub fn with(&self, step: Step) -> Self {
		let mut steps = self.steps.clone();
		steps.push(step);
		Self {
			root: self.root,
			steps,
		}
	}

	fn then(&self, case: u32, field: Option<Step>) -> Self {
		let mut place = self.with(Step::Payload(case));
		place.steps.extend(field);
		place
	}
}


/// Whether patterns together match every value. Each row holds one pattern per column; the first
/// column is split by what its patterns look at, until none is left.
struct Cover;

static ANY: Pat = Pat::Any;

impl Cover {
	fn all(ctx: &Ctx, pats: &[&Pat], ty: hir::TypeId) -> bool {
		Self::rows(ctx, pats.iter().map(|&pat| vec![pat]).collect(), &[ty])
	}

	fn rows(ctx: &Ctx, rows: Vec<Vec<&Pat>>, tys: &[hir::TypeId]) -> bool {
		let Some((&ty, rest)) = tys.split_first() else {
			return !rows.is_empty();
		};
		let ty = ctx.resolve_infer(ty);
		let kind = ctx.get(ty).kind;
		if let hir::TypeKind::ItemVariant { cases, .. } = kind
			&& cases.count() == 0
		{
			return true;
		}
		if rows.is_empty() {
			return false;
		}

		if rows.iter().any(|row| matches!(row[0], Pat::Case { .. })) {
			let hir::TypeKind::ItemVariant { cases, .. } = kind else {
				unreachable!()
			};
			return (0..cases.count()).all(|want| {
				let mut tys: Vec<_> = MatchLow::fields(ctx, ty, want)
					.into_iter()
					.map(|(_, ty)| ty)
					.collect();
				let count = tys.len();
				tys.extend(rest);
				let split = Self::split(&rows, |pat| match pat {
					&Pat::Case { case, ref subs } => (case == want).then(|| subs.iter().collect()),
					_ => pat.is_irrefutable().then(|| vec![&ANY; count]),
				});
				Self::rows(ctx, split, &tys)
			});
		}

		if rows.iter().any(|row| matches!(row[0], Pat::Parts(_))) {
			// Only the parts some pattern looks at, since an array may be long.
			let mut looked: BTreeMap<u32, hir::TypeId> = BTreeMap::new();
			for row in &rows {
				if let Pat::Parts(parts) = row[0] {
					looked.extend(parts.iter().map(|part| (part.idx, part.ty)));
				}
			}
			let tys: Vec<_> = looked.values().chain(rest).copied().collect();
			let split = Self::split(&rows, |pat| match pat {
				Pat::Parts(parts) => Some(
					looked
						.keys()
						.map(|&idx| {
							let part = parts.iter().find(|part| part.idx == idx);
							part.map_or(&ANY, |part| &part.pat)
						})
						.collect(),
				),
				_ => pat.is_irrefutable().then(|| vec![&ANY; looked.len()]),
			});
			return Self::rows(ctx, split, &tys);
		}

		if kind == hir::TypeKind::Bool && rows.iter().any(|row| matches!(row[0], Pat::Value(_))) {
			return [true, false].iter().all(|&want| {
				let split = |pat: &Pat| match pat {
					Pat::Value(val) => {
						let is = hir::ExprKind::Const(hir::Const::Bool(want));
						(ctx.cre.get(*val).kind == is).then(Vec::new)
					}
					_ => Some(vec![]),
				};
				Self::rows(ctx, Self::split(&rows, split), rest)
			});
		}

		let split = |pat: &Pat| pat.is_irrefutable().then(Vec::new);
		Self::rows(ctx, Self::split(&rows, split), rest)
	}

	/// The rows whose first pattern `split` keeps, with what it looks at in its place.
	fn split<'p>(
		rows: &[Vec<&'p Pat>],
		split: impl Fn(&'p Pat) -> Option<Vec<&'p Pat>>,
	) -> Vec<Vec<&'p Pat>> {
		rows
			.iter()
			.filter_map(|row| {
				let mut out = split(row[0])?;
				out.extend(&row[1..]);
				Some(out)
			})
			.collect()
	}
}
