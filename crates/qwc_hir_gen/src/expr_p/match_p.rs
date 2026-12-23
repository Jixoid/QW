// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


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

use super::{helper, operator_p, variant_p::VariantLow};
use crate::{Ctx, ExprLow, FunCtx};


enum Pat {
	Any,
	Bind(Ident),
	Case { case: u32, subs: Vec<Pat> },
	Value(hir::ExprId),
}

impl Pat {
	fn is_irrefutable(&self) -> bool {
		matches!(self, Pat::Any | Pat::Bind(_))
	}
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
	pub fn low(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		it: &ast::Expr,
		cond: ast::ExprId,
		arms: ast::ThingRng,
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
			let then = Self::arm(ctx, fctx, sum, &root, scrut_ty, &pat, body);
			ctx.loc.pop_scope();
			let (test, then) = (test?, then?);
			lowered.push((pat, test, then));
		}

		let pats: Vec<&Pat> = lowered.iter().map(|(pat, ..)| pat).collect();
		if !Self::covers(ctx, &pats, scrut_ty) {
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
	fn arm(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		root: &Place,
		ty: hir::TypeId,
		pat: &Pat,
		body: ast::ExprId,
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
				pos,
				ctx.prims.ty_unit,
			));
		}

		let body = ExprLow::low(ctx, fctx, sum, body)?;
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
				Some(case) => return Self::case_pat(ctx, fctx, sum, ty, case, name, &[], it.pos),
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

			_ => {}
		}

		Success(Pat::Value(ExprLow::low(ctx, fctx, sum, id)?))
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
		if fields.len() != args.len() {
			ret_err!(
				sum,
				Message::error(
					CASE_X_CARRIES_X_VALUES_PATTERN_HAS_X.args(&[
						name.str(ctx.far),
						&fields.len().to_string(),
						&args.len().to_string()
					]),
					Label::new_pos(pos)
				)
			);
		}

		let mut subs = vec![];
		for (&arg, &(_, field_ty)) in args.iter().zip(&fields) {
			subs.push(Self::pat(ctx, fctx, sum, arg, field_ty)?);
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
		Some((Self::case_named(ctx, ty, name.sid())?, name))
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
						let no = Self::expr(
							ctx,
							hir::ExprKind::Const(hir::Const::Bool(false)),
							pos,
							ctx.prims.ty_bool,
						);
						test = Self::expr(
							ctx,
							hir::ExprKind::If {
								cond: test,
								then: sub_test,
								elsb: Some(no),
							},
							pos,
							ctx.prims.ty_bool,
						);
					}
				}
				Success(Some(test))
			}
		}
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
			Pat::Any | Pat::Value(_) => {}
		}
	}

	/// Whether the patterns together match every value of `ty`.
	fn covers(ctx: &Ctx, pats: &[&Pat], ty: hir::TypeId) -> bool {
		if pats.iter().any(|pat| pat.is_irrefutable()) {
			return true;
		}

		match ctx.get(ty).kind {
			hir::TypeKind::ItemVariant { cases, .. } => (0..cases.count()).all(|case| {
				let subs: Vec<&Vec<Pat>> = pats
					.iter()
					.filter_map(|pat| match pat {
						Pat::Case { case: c, subs } if *c == case => Some(subs),
						_ => None,
					})
					.collect();
				if subs.iter().any(|subs| subs.iter().all(Pat::is_irrefutable)) {
					return true;
				}
				match Self::fields(ctx, ty, case)[..] {
					[(_, field_ty)] => {
						let column: Vec<&Pat> = subs.iter().map(|subs| &subs[0]).collect();
						Self::covers(ctx, &column, field_ty)
					}
					_ => false,
				}
			}),
			hir::TypeKind::Bool => [true, false].iter().all(|&want| {
				pats.iter().any(|pat| {
					matches!(pat, Pat::Value(val)
						if matches!(ctx.cre.get(*val).kind, hir::ExprKind::Const(hir::Const::Bool(b)) if b == want))
				})
			}),
			_ => false,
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
