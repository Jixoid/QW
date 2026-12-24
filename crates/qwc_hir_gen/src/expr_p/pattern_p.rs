// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast::{self as ast, Ident};
use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir::{self as hir, ExprCategory, PushOkApi};
use qwc_string_interner::Sid;

use super::{list_p::List, operator_p, resolve_p, variant_p::VariantLow};
use crate::{Ctx, ExprLow, FunCtx, HiddenSpace, Privacy, TypeMatch};


pub enum Pat {
	Any,
	Bind(Ident),
	Case {
		case: u32,
		subs: Vec<Pat>,
		/// The name of all it carries together.
		whole: Option<Ident>,
	},
	/// The parts of a tuple, struct or array that are looked at, by index.
	Parts(Vec<Part>),
	/// A value an `enum` lists, by its number.
	Member(u32, hir::ExprId),
	Value(hir::ExprId),
	Range {
		low: hir::ExprId,
		high: hir::ExprId,
		/// `..=`: `high` fits too.
		ends: bool,
	},
	Or(Vec<Pat>),
	/// The matched value is a reference, `&uniq` when set, and the pattern is for what it refers
	/// to, of the given type. The names in it are references as well.
	Behind(Box<Pat>, hir::TypeId, bool),
}

impl Pat {
	pub fn is_irrefutable(&self) -> bool {
		match self {
			Pat::Any | Pat::Bind(_) => true,
			Pat::Parts(parts) => parts.iter().all(|part| part.pat.is_irrefutable()),
			Pat::Or(alts) => alts.iter().any(Pat::is_irrefutable),
			Pat::Behind(pat, ..) => pat.is_irrefutable(),
			Pat::Case { .. } | Pat::Member(..) | Pat::Value(_) | Pat::Range { .. } => false,
		}
	}

	/// The case `case` with `count` values, which are together what `self` is for.
	fn in_case(self, case: u32, count: usize) -> Pat {
		let mut whole = None;
		let mut subs: Vec<Pat> = (0..count).map(|_| Pat::Any).collect();
		match self {
			Pat::Or(alts) => {
				let alts = alts.into_iter().map(|alt| alt.in_case(case, count));
				return Pat::Or(alts.collect());
			}
			Pat::Bind(name) => whole = Some(name),
			Pat::Parts(parts) => {
				for part in parts {
					subs[part.idx as usize] = part.pat;
				}
			}
			_ => {}
		}
		Pat::Case { case, subs, whole }
	}

	/// The names the pattern binds.
	fn names(&self, out: &mut Vec<Ident>) {
		match self {
			Pat::Bind(name) => out.push(*name),
			Pat::Case { subs, whole, .. } => {
				out.extend(*whole);
				subs.iter().for_each(|sub| sub.names(out));
			}
			Pat::Parts(parts) => parts.iter().for_each(|part| part.pat.names(out)),
			Pat::Or(alts) => alts[0].names(out),
			Pat::Behind(pat, ..) => pat.names(out),
			Pat::Any | Pat::Member(..) | Pat::Value(_) | Pat::Range { .. } => {}
		}
	}
}

pub struct Part {
	pub idx: u32,
	pub step: Step,
	pub ty: hir::TypeId,
	pub pat: Pat,
}

#[derive(Copy, Clone)]
pub enum Root {
	/// A value kept in a hidden local.
	Local(u32),
	/// A place that evaluates to itself every time, looked at where it is.
	Expr(hir::ExprId),
}

/// A place inside another: payloads, fields and array elements.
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
	/// What the reference there refers to.
	Deref,
}

impl Place {
	pub fn of(root: Root) -> Self {
		Self {
			root,
			steps: vec![],
		}
	}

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

/// What a name of a pattern stands for.
pub struct Bound {
	pub name: Ident,
	pub init: hir::ExprId,
	pub ty: hir::TypeId,
}


/// Patterns: read against the type they match, then turned into a test and the values of the
/// names.
pub struct PatLow;

impl PatLow {
	pub fn read(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		id: ast::ExprId,
		ty: hir::TypeId,
	) -> Status<Pat> {
		let ty = ctx.resolve_infer(ty);
		let it = ctx.src.get(id);
		if let hir::TypeKind::Ref { kind, ism, .. } = ctx.get(ty).kind
			&& Self::looks_inside(ctx, id, kind)
		{
			let pat = Self::read(ctx, fctx, sum, id, kind)?;
			return Success(Pat::Behind(Box::new(pat), kind, ism));
		}

		match it.kind {
			ast::ExprKind::Wildcard => return Success(Pat::Any),

			ast::ExprKind::Nick(name) => match Self::member_named(ctx, ty, name.sid()) {
				Some(at) => return Self::member(ctx, fctx, sum, ty, at, name, &[], it.pos),
				None => return Success(Pat::Bind(name)),
			},

			ast::ExprKind::Path(_) => {
				if let Some((at, name)) = Self::path_member(ctx, ty, id) {
					return Self::member(ctx, fctx, sum, ty, at, name, &[], it.pos);
				}
			}

			ast::ExprKind::Call { callee, args } => {
				if let Some((at, name)) = Self::path_member(ctx, ty, callee) {
					let args: Vec<_> = ctx.src.extra_get(args).collect();
					return Self::member(ctx, fctx, sum, ty, at, name, &args, it.pos);
				}
				ret_err!(
					sum,
					Message::error(
						NOT_FOUND_CASE_X_IN_X.args(&[
							ctx.src.get(callee).pos.str(ctx.far),
							&ctx.type_name(sum, ty)
						]),
						Label::new_pos(it.pos)
					)
				);
			}

			ast::ExprKind::Unit if ctx.get(ty).kind == hir::TypeKind::Unit => {
				return Success(Pat::Any);
			}

			ast::ExprKind::Tuple(subs) => {
				let list = List::tuple(ctx, sum, ty, it.pos)?;
				return Self::list(ctx, fctx, sum, &list, subs, it.pos);
			}

			ast::ExprKind::Array(subs) => {
				let list = List::array(ctx, sum, ty, it.pos)?;
				return Self::list(ctx, fctx, sum, &list, subs, it.pos);
			}

			ast::ExprKind::FieldCreate {
				lhs, fields, rest, ..
			} => return Self::fields_of(ctx, fctx, sum, ty, lhs, fields, rest.is_some(), it.pos),

			ast::ExprKind::Binary {
				op: ast::BinaryOp::BitOr,
				lhs,
				rhs,
			} => {
				let mut alts = vec![];
				for side in [lhs, rhs] {
					match Self::read(ctx, fctx, sum, side, ty)? {
						Pat::Or(subs) => alts.extend(subs),
						pat => alts.push(pat),
					}
				}
				return Self::same_names(ctx, sum, &alts, it.pos).map(|_| Pat::Or(alts));
			}

			ast::ExprKind::Binary { op, lhs, rhs } => {
				return Success(Pat::Range {
					low: ExprLow::low_as(ctx, fctx, sum, lhs, Some(ty))?,
					high: ExprLow::low_as(ctx, fctx, sum, rhs, Some(ty))?,
					ends: op == ast::BinaryOp::RangeEq,
				});
			}

			_ => {}
		}

		Success(Pat::Value(ExprLow::low_as(ctx, fctx, sum, id, Some(ty))?))
	}

	/// Whether the pattern `id` for a reference is one for the `ty` it refers to.
	fn looks_inside(ctx: &Ctx, id: ast::ExprId, ty: hir::TypeId) -> bool {
		let through = matches!(ctx.get(ty).kind, hir::TypeKind::Ref { .. });
		match ctx.src.get(id).kind {
			ast::ExprKind::Nick(name) => Self::member_named(ctx, ty, name.sid()).is_some(),
			ast::ExprKind::Path(_) => Self::path_member(ctx, ty, id).is_some(),
			ast::ExprKind::Call { .. }
			| ast::ExprKind::Tuple(_)
			| ast::ExprKind::Array(_)
			| ast::ExprKind::FieldCreate { .. } => true,
			ast::ExprKind::Number(_)
			| ast::ExprKind::Float(_)
			| ast::ExprKind::Char(..)
			| ast::ExprKind::Bool(..)
			| ast::ExprKind::Unary { .. } => !through,
			ast::ExprKind::Binary { lhs, rhs, .. } => {
				Self::looks_inside(ctx, lhs, ty) || Self::looks_inside(ctx, rhs, ty)
			}
			_ => false,
		}
	}

	/// The alternatives of a `|` have to bind the same names.
	fn same_names(ctx: &Ctx, sum: &mut Summary, alts: &[Pat], pos: Span) -> Status<()> {
		let names = |pat: &Pat| {
			let mut out = vec![];
			pat.names(&mut out);
			out.sort_by_key(|name| name.str(ctx.far));
			out
		};
		let first = names(&alts[0]);
		for alt in &alts[1..] {
			let other = names(alt);
			let same = first
				.iter()
				.map(Ident::sid)
				.eq(other.iter().map(Ident::sid));
			if !same {
				ret_err!(
					sum,
					Message::error(ALTERNATIVES_BIND_OTHER_NAMES, Label::new_pos(pos))
				);
			}
		}
		Success(())
	}

	fn list(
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
			let pat = Self::read(ctx, fctx, sum, subs[sub], ty)?;
			parts.push(Part { idx, step, ty, pat });
		}
		Success(Pat::Parts(parts))
	}

	/// `Type { x, y: pattern, .. }`
	#[allow(clippy::too_many_arguments)]
	fn fields_of(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		ty: hir::TypeId,
		lhs: ast::ExprId,
		subs: ast::ThingRng,
		has_rest: bool,
		pos: Span,
	) -> Status<Pat> {
		let named = ExprLow::low_open(ctx, fctx, sum, lhs, None)?;
		let is_it = match ctx.cre.get(named).kind {
			hir::ExprKind::TypeOf { kind } => match ctx.get(kind).kind {
				hir::TypeKind::GenericRaw { kind, .. } => ctx
					.spec_of_type(ty)
					.is_some_and(|spec| spec.origin == hir::SpecOrigin::Type(kind)),
				_ => TypeMatch::matches(ctx, &mut Summary::new(), ty, kind, pos, None).is_success(),
			},
			_ => false,
		};
		let krate = ctx.get_krate(ty.cid());
		let (hir::TypeKind::Struct(fields) | hir::TypeKind::ItemStruct { fields, .. }) =
			krate.get(ty).kind
		else {
			return List::mismatch(ctx, sum, "a struct", ty, pos);
		};
		if !is_it {
			return List::mismatch(ctx, sum, "this", ty, pos);
		}
		let fields: Vec<(Sid, hir::TypeId)> = krate
			.extra_get(fields)
			.map(|id| match *krate.get(id) {
				hir::Thing::NamedType(name, ty) => (name, ty),
				_ => unreachable!(),
			})
			.collect();

		let mut parts: Vec<Part> = vec![];
		for sub in ctx.src.extra_get(subs) {
			let ast::ThingKind::NamedExpr(name, sub) = ctx.src.get(sub).kind else {
				unreachable!()
			};
			let text = name.str(ctx.far);
			let Some(idx) = fields.iter().position(|&(field, _)| field == name.sid()) else {
				ret_err!(
					sum,
					Message::error(HAS_NO_FIELD_NAMED_X.args(&[text]), Label::new_pos(name))
				);
			};
			let (idx, ty_of) = (idx as u32, fields[idx].1);
			if !Privacy::sees_field(ctx, ty, idx) {
				return Privacy::refuse(sum, text, name.into());
			}
			if parts.iter().any(|part| part.idx == idx) {
				ret_err!(
					sum,
					Message::error(
						FIELD_X_SPECIFIED_MORE_THAN_ONCE.args(&[text]),
						Label::new_pos(name)
					)
				);
			}
			ctx.note_member(name, ty, name.sid());
			// `x` alone binds the field; it is no case of its type.
			let shorthand = matches!(ctx.src.get(sub).kind, ast::ExprKind::Nick(sub) if sub == name);
			parts.push(Part {
				idx,
				step: Step::Field(idx),
				ty: ty_of,
				pat: match shorthand {
					true => Pat::Bind(name),
					false => Self::read(ctx, fctx, sum, sub, ty_of)?,
				},
			});
		}

		let missing: Vec<_> = (0..fields.len() as u32)
			.filter(|&idx| !parts.iter().any(|part| part.idx == idx))
			.map(|idx| format!("`{}`", ctx.sin.str(fields[idx as usize].0)))
			.collect();
		if !has_rest && !missing.is_empty() {
			ret_err!(
				sum,
				Message::error(
					PATTERN_LEAVES_OUT_THE_FIELDS_X.args(&[&missing.join(", ")]),
					Label::new_pos(pos)
				)
			);
		}
		Success(Pat::Parts(parts))
	}

	fn rests(ctx: &Ctx, subs: &[ast::ExprId]) -> Vec<bool> {
		let is_rest = |&sub: &ast::ExprId| matches!(ctx.src.get(sub).kind, ast::ExprKind::Rest);
		subs.iter().map(is_rest).collect()
	}

	/// The value or case number `at` of `ty`, with what a case carries.
	#[allow(clippy::too_many_arguments)]
	fn member(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		ty: hir::TypeId,
		at: u32,
		name: Ident,
		args: &[ast::ExprId],
		pos: Span,
	) -> Status<Pat> {
		ctx.note_member(name, ty, name.sid());
		if !matches!(ctx.get(ty).kind, hir::TypeKind::ItemVariant { .. }) {
			let value = resolve_p::low_assoc(ctx, sum, ty, name, pos)?;
			return Success(match ctx.get(ty).kind {
				hir::TypeKind::ItemEnum { .. } => Pat::Member(at, value),
				_ => Pat::Value(value),
			});
		}

		let fields = Self::fields(ctx, ty, at);
		let rests = Self::rests(ctx, args);
		if rests == [false] && VariantLow::is_one_tuple(ctx, ty, at) {
			let payload = VariantLow::payload(ctx, ty, at);
			let pat = Self::read(ctx, fctx, sum, args[0], payload)?;
			return Success(pat.in_case(at, fields.len()));
		}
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
			let field_ty = fields[idx as usize].1;
			subs[idx as usize] = Self::read(ctx, fctx, sum, args[arg], field_ty)?;
		}
		Success(Pat::Case {
			case: at,
			subs,
			whole: None,
		})
	}

	/// The values a case carries, each with the step that reaches it from the payload.
	pub fn fields(ctx: &Ctx, ty: hir::TypeId, case: u32) -> Vec<(Option<Step>, hir::TypeId)> {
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

	fn member_named(ctx: &Ctx, ty: hir::TypeId, sid: Sid) -> Option<u32> {
		let names = ctx.get_krate(ty.cid()).member_names(ty)?;
		names.iter().position(|&name| name == sid).map(|i| i as u32)
	}

	/// `V::Case` or `Case` naming a case of `ty`.
	fn path_member(ctx: &Ctx, ty: hir::TypeId, id: ast::ExprId) -> Option<(u32, Ident)> {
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
		Some((Self::member_named(ctx, ty, name.sid())?, name))
	}

	/// Whether the pattern `id` is one for what is present in a `ty`, as `x` in
	/// `let x = find() else { .. }`, and not for the `ty` itself.
	pub fn is_for_present(ctx: &Ctx, id: ast::ExprId, ty: hir::TypeId) -> bool {
		match ctx.src.get(id).kind {
			ast::ExprKind::Nick(name) => Self::member_named(ctx, ty, name.sid()).is_none(),
			ast::ExprKind::Wildcard => true,
			ast::ExprKind::Tuple(_) | ast::ExprKind::Array(_) | ast::ExprKind::FieldCreate { .. } => {
				VariantLow::present(ctx, ty).is_some()
			}
			_ => false,
		}
	}

	/// The condition under which `pat` fits what is at `place`; none if it always does.
	pub fn test(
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
			Pat::Member(_, rhs) => {
				let lhs = Self::place(ctx, place, pos);
				let kind = hir::ExprKind::IntCondition {
					op: hir::IntConditionOp::Eq,
					lhs,
					rhs,
				};
				Success(Some(Self::expr(ctx, kind, pos, ctx.prims.ty_bool)))
			}
			Pat::Range { low, high, ends } => {
				let val_pos = ctx.cre.get(low).pos;
				let below = match ends {
					true => ast::BinaryOp::LtEq,
					false => ast::BinaryOp::Lt,
				};
				let lhs = Self::place(ctx, place, pos);
				let from = operator_p::low_order(ctx, sum, val_pos, ast::BinaryOp::GtEq, lhs, low)?;
				let lhs = Self::place(ctx, place, pos);
				let to = operator_p::low_order(ctx, sum, val_pos, below, lhs, high)?;
				Success(Some(Self::both(ctx, from, to, pos)))
			}
			Pat::Or(ref alts) => {
				let mut any = None;
				for alt in alts.iter().rev() {
					let Some(test) = Self::test(ctx, sum, place, ty, alt, pos)? else {
						return Success(None);
					};
					any = Some(match any {
						Some(any) => {
							let yes = hir::ExprKind::Const(hir::Const::Bool(true));
							let then = Self::expr(ctx, yes, pos, ctx.prims.ty_bool);
							let kind = hir::ExprKind::If {
								cond: test,
								then,
								elsb: Some(any),
							};
							Self::expr(ctx, kind, pos, ctx.prims.ty_bool)
						}
						None => test,
					});
				}
				Success(any)
			}
			Pat::Behind(ref pat, ty, _) => Self::test(ctx, sum, &place.with(Step::Deref), ty, pat, pos),
			Pat::Case { case, ref subs, .. } => {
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

	/// The values of the names in `pat`, once it fits what is at `place`. Behind a reference they
	/// are references, `&uniq` when `by` is set.
	pub fn binds(
		ctx: &mut Ctx,
		sum: &mut Summary,
		place: &Place,
		ty: hir::TypeId,
		pat: &Pat,
		by: Option<bool>,
		out: &mut Vec<Bound>,
	) -> Status<()> {
		match *pat {
			Pat::Bind(name) => {
				let pos = name.into();
				let ty = ctx.resolve_infer(ty);
				let init = Self::place(ctx, place, pos);
				let (init, ty) = match by {
					Some(ism) => {
						let ty = HiddenSpace::ref_ty(ctx, init, ty, ism);
						let kind = hir::ExprKind::Ref(init, ism);
						(Self::expr(ctx, kind, pos, ty), ty)
					}
					None => (init, ty),
				};
				out.push(Bound { name, init, ty });
			}
			Pat::Case {
				case,
				ref subs,
				whole,
			} => {
				if let Some(name) = whole {
					let payload = VariantLow::payload(ctx, ty, case);
					let inner = place.then(case, None);
					Self::binds(ctx, sum, &inner, payload, &Pat::Bind(name), by, out)?;
				}
				for (sub, (step, field_ty)) in subs.iter().zip(Self::fields(ctx, ty, case)) {
					let inner = place.then(case, step);
					Self::binds(ctx, sum, &inner, field_ty, sub, by, out)?;
				}
			}
			Pat::Parts(ref parts) => {
				for part in parts {
					let inner = place.with(part.step);
					Self::binds(ctx, sum, &inner, part.ty, &part.pat, by, out)?;
				}
			}
			Pat::Behind(ref pat, ty, ism) => {
				let by = Some(ism && by != Some(false));
				Self::binds(ctx, sum, &place.with(Step::Deref), ty, pat, by, out)?;
			}
			Pat::Or(ref alts) => return Self::alt_binds(ctx, sum, place, ty, alts, by, out),
			Pat::Any | Pat::Member(..) | Pat::Value(_) | Pat::Range { .. } => {}
		}
		Success(())
	}

	/// Each name has the value it has in the first alternative that fits.
	#[allow(clippy::too_many_arguments)]
	fn alt_binds(
		ctx: &mut Ctx,
		sum: &mut Summary,
		place: &Place,
		ty: hir::TypeId,
		alts: &[Pat],
		by: Option<bool>,
		out: &mut Vec<Bound>,
	) -> Status<()> {
		let mut found: Vec<Bound> = vec![];
		for (at, alt) in alts.iter().enumerate().rev() {
			let mut binds = vec![];
			Self::binds(ctx, sum, place, ty, alt, by, &mut binds)?;
			if at + 1 == alts.len() {
				found = binds;
				continue;
			}
			for bound in &mut found {
				let of_name = |other: &&Bound| other.name.sid() == bound.name.sid();
				let first = binds.iter().find(of_name).unwrap();
				let pos = first.name.into();
				TypeMatch::matches(ctx, sum, bound.ty, first.ty, pos, None)?;
				let Some(cond) = Self::test(ctx, sum, place, ty, alt, pos)? else {
					bound.init = first.init;
					continue;
				};
				let kind = hir::ExprKind::If {
					cond,
					then: first.init,
					elsb: Some(bound.init),
				};
				bound.init = Self::expr(ctx, kind, pos, bound.ty);
				bound.name = first.name;
			}
		}
		out.extend(found);
		Success(())
	}

	/// The statements that declare the names of `binds`.
	pub fn lets(ctx: &mut Ctx, binds: Vec<Bound>, ism: bool) -> Vec<hir::ExprId> {
		let ty_unit = ctx.prims.ty_unit;
		let declare = |Bound { name, init, ty }| {
			let local = ctx.loc.insert(name.sid(), ty, ism, name);
			Self::expr(
				ctx,
				hir::ExprKind::Let { local, init },
				name.into(),
				ty_unit,
			)
		};
		binds.into_iter().map(declare).collect()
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
				Step::Deref => {
					let cur_ty = ctx.resolve_infer(cur_ty);
					let hir::TypeKind::Ref { kind, ism, .. } = ctx.get(cur_ty).kind else {
						unreachable!()
					};
					cur = hir::Expr {
						kind: hir::ExprKind::Deref(cur, false),
						category: ExprCategory::lvalue(ism),
						pos,
						ety: kind,
					}
					.push(ctx.cre);
					continue;
				}
				Step::Payload(case) => (
					hir::ExprKind::VariantPayload { val: cur, case },
					VariantLow::payload(ctx, cur_ty, case),
				),
				Step::Field(idx) => {
					let field = Self::field_ty(ctx, cur_ty, idx);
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

	fn field_ty(ctx: &Ctx, ty: hir::TypeId, idx: u32) -> hir::TypeId {
		let krate = ctx.get_krate(ty.cid());
		let idx = idx as usize;
		match krate.get(ty).kind {
			hir::TypeKind::Tuple(rng) | hir::TypeKind::ItemTuple { fields: rng, .. } => {
				krate.extra_get(rng).nth(idx).unwrap()
			}
			hir::TypeKind::Struct(rng) | hir::TypeKind::ItemStruct { fields: rng, .. } => {
				let field = krate.extra_get(rng).nth(idx).unwrap();
				let hir::Thing::NamedType(_, ty) = *krate.get(field) else {
					unreachable!()
				};
				ty
			}
			_ => unreachable!(),
		}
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
