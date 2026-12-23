// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast as ast;
use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err, send_err,
};
use qwc_hir::{self as hir, ExprCategory, LangKey, PushOkApi};

use crate::{Ctx, FunCtx, ExprLow, HiddenSpace, Infer, LangOp};


// Unary
pub fn low_unary(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	op: ast::UnaryOp,
	it: &ast::Expr,
	id: ast::ExprId,
) -> Status<hir::ExprId> {
	use ast::UnaryOp::*;

	match op {
		Deref => low_unary_deref(ctx, fctx, sum, it, id, false),

		Ref {
			ism,
			poly_mut,
			view,
		} => low_unary_ref(ctx, fctx, sum, it, id, ism, poly_mut, view),

		Not => low_unary_not(ctx, fctx, sum, it, id),

		Neg => low_unary_neg(ctx, fctx, sum, it, id),
		Poz => ExprLow::low(ctx, fctx, sum, id),

		Unwrap => super::try_p::TryLow::unwrap(ctx, fctx, sum, it, id),
		Try => super::try_p::TryLow::try_(ctx, fctx, sum, it, id),

		_ => ret_err!(
			sum,
			Message::error(
				X_IS_NOT_SUPPORTED_YET.args(&["this operator"]),
				Label::new_pos(it.pos)
			)
		),
	}
}

/// `x.^`: through a reference or raw pointer, otherwise `Deref::deref` or, to assign through
/// (`want_mut`), `DerefMut::deref_mut`; both give a place.
pub fn low_unary_deref(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	id: ast::ExprId,
	want_mut: bool,
) -> Status<hir::ExprId> {
	let val = super::operator_p::low_place(ctx, fctx, sum, id, want_mut)?;
	err_bypass!(ctx, it.pos, val);

	let val_ety = ctx.cre.get(val).ety;
	let val_ty = ctx.get(val_ety);

	// Primitive ref deref
	if let hir::TypeKind::Ref {
		kind: ty,
		ism,
		view,
		..
	} = val_ty.kind
	{
		if view.is_partial() {
			ret_err!(
				sum,
				Message::error(PARTIAL_BORROW_CANNOT_DEREF_WHOLE, Label::new_pos(it.pos))
			);
		}
		return hir::Expr {
			kind: hir::ExprKind::Deref(val, ctx.cmap.volatile_level > 0),
			category: ExprCategory::lvalue(ism),
			pos: it.pos,
			ety: ty,
		}
		.push_ok(ctx.cre);
	}

	// Primitive ptr deref
	if let hir::TypeKind::Ptr { kind: ty, ism, .. } = val_ty.kind {
		if ctx.cmap.unsafe_level == 0 {
			ret_err!(
				sum,
				Message::error(REQUIRES_UNSAFE_BLOCK, Label::new_pos(it.pos))
			)
		}

		return hir::Expr {
			kind: hir::ExprKind::Deref(val, ctx.cmap.volatile_level > 0),
			category: ExprCategory::lvalue(ism),
			pos: it.pos,
			ety: ty,
		}
		.push_ok(ctx.cre);
	}

	deref_place(ctx, sum, val, want_mut, it.pos)
}

/// `val.^` of a lowered value that is not a reference or pointer, through `Deref` or `DerefMut`.
pub fn deref_place(
	ctx: &mut Ctx,
	sum: &mut Summary,
	val: hir::ExprId,
	want_mut: bool,
	pos: Span,
) -> Status<hir::ExprId> {
	let val_ety = ctx.cre.get(val).ety;
	// Trait lookup: Deref (`&?uniq self -> &?uniq Output`, or read-only `&self -> &Output`)
	if want_mut {
		match ctx.cre.get(val).category {
			ExprCategory::LValueMut => {}
			ExprCategory::LValueImm => {
				ret_err!(
					sum,
					Message::error(CANNOT_ASSIGN_IMMUTABLE, Label::new_pos(pos))
				);
			}
			ExprCategory::RValue => {
				ret_err!(
					sum,
					Message::error(CANNOT_ASSIGN_RVALUE, Label::new_pos(pos))
				);
			}
		}
	}
	let op_trt = ctx.lang_trait(sum, LangKey::TraitDeref, pos)?;
	let op_sid = ctx.sin.sid_deref();

	let (op_fun, op_ret) = Infer::lookup_method_with_trait_unary(ctx, sum, op_trt, val, op_sid, pos)
		.map_err(|| {
			send_err!(
				sum,
				Message::error(
					X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
						"trait",
						&ctx.type_name(sum, op_trt),
						&ctx.type_name(sum, val_ety),
					]),
					Label::new_pos(pos)
				)
			)
		})?;

	let self_ref_ty = HiddenSpace::ref_ty(ctx, val, val_ety, want_mut);
	let self_ref = hir::Expr {
		kind: hir::ExprKind::Ref(val, want_mut),
		category: ExprCategory::RValue,
		pos,
		ety: self_ref_ty,
	}
	.push(ctx.cre);

	let (op_fun, op_ret) = HiddenSpace::op_call(ctx, sum, op_fun, op_ret, &[self_ref], pos)?;
	let op_ret = super::operator_p::instantiate_poly_mut(ctx, op_ret, want_mut, false);
	let call = hir::Expr {
		kind: hir::ExprKind::Call {
			callee: op_fun,
			args: ctx.cre.extra(&[self_ref]),
		},
		category: ExprCategory::RValue,
		pos,
		ety: op_ret,
	}
	.push(ctx.cre);

	// Unwrap the `&Output` / `&uniq Output` returned
	let hir::TypeKind::Ref { kind, ism, .. } = ctx.get(op_ret).kind else {
		return Success(call);
	};
	if want_mut && !ism {
		ret_err!(
			sum,
			Message::error(CANNOT_ASSIGN_IMMUTABLE, Label::new_pos(pos))
		);
	}


	// Post
	let place = hir::Expr {
		kind: hir::ExprKind::Deref(call, ctx.cmap.volatile_level > 0),
		category: ExprCategory::lvalue(ism),
		pos,
		ety: kind,
	}
	.push(ctx.cre);
	if !want_mut {
		ctx
			.cmap
			.imm_places
			.insert(place, super::ImmPlace::Deref { val, pos });
	}
	Success(place)
}

fn place_is_poly_mut(ctx: &Ctx, mut expr: hir::ExprId) -> bool {
	loop {
		match ctx.cre.get(expr).kind {
			hir::ExprKind::Deref(inner, _) => {
				if let hir::TypeKind::Ref { poly_mut: true, .. } = ctx.get(ctx.cre.get(inner).ety).kind {
					return true;
				}
				expr = inner;
			}
			hir::ExprKind::Field { target, .. } | hir::ExprKind::Index { target, .. } => {
				expr = target;
			}
			_ => return false,
		}
	}
}

#[allow(clippy::too_many_arguments)]
fn low_unary_ref(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	id: ast::ExprId,
	ism: bool,
	poly_mut: bool,
	view: Option<ast::ThingRng>,
) -> Status<hir::ExprId> {
	if ctx
		.dialect
		.contains(qwc_target::DialectOption::DENY_POINTERS)
	{
		ret_err!(
			sum,
			Message::error(POINTERS_NOT_ALLOWED_IN_DIALECT, Label::new_pos(it.pos))
		);
	}

	let need_mut_prelim = ism
		|| view.is_some_and(|vrng| {
			ctx.src
				.extra_get(vrng)
				.any(|tid| matches!(ctx.src.get(tid).kind, ast::ThingKind::ViewField(_, true)))
		});

	let id = super::operator_p::low_place(ctx, fctx, sum, id, need_mut_prelim)?;
	err_bypass!(ctx, ctx.cre.get(id).pos, id);

	let ty = ctx.cre.get(id).ety;
	let view_mask = if let Some(vrng) = view {
		crate::TypeLow::resolve_view_mask(ctx, sum, ty, vrng, it.pos)?
	} else {
		hir::ViewMask::NONE
	};
	let eff_ism = if view_mask.is_partial() {
		view_mask.uniq != 0
	} else {
		ism
	};

	if poly_mut {
		if ctx.cre.get(id).category != ExprCategory::LValueMut && !place_is_poly_mut(ctx, id) {
			ret_err!(
				sum,
				Message::error(POLY_MUT_REQUIRES_MUT_OR_POLY_PLACE, Label::new_pos(it.pos))
			);
		}
	} else if eff_ism {
		match ctx.cre.get(id).category {
			ExprCategory::LValueMut => {}
			ExprCategory::LValueImm => {
				ret_err!(
					sum,
					Message::error(CANNOT_ASSIGN_IMMUTABLE, Label::new_pos(it.pos))
				);
			}
			ExprCategory::RValue => {
				ret_err!(
					sum,
					Message::error(CANNOT_ASSIGN_RVALUE, Label::new_pos(it.pos))
				);
			}
		}
	}

	if ctx
		.dialect
		.contains(qwc_target::DialectOption::SPECIFIED_ADDRESS_SPACES)
		&& matches!(
			ctx.get(ctx.resolve_infer(ty)).kind,
			hir::TypeKind::Ref { .. } | hir::TypeKind::Ptr { .. }
		) {
		ret_err!(
			sum,
			Message::error(
				REFERENCE_TO_REFERENCE_NOT_ALLOWED_IN_DIALECT,
				Label::new_pos(it.pos)
			)
		);
	}

	let space = if ctx
		.dialect
		.contains(qwc_target::DialectOption::SPECIFIED_ADDRESS_SPACES)
	{
		HiddenSpace::of_place(ctx, id)
	} else {
		None
	};
	let ty = ctx.tin.ty_ref_full(
		ctx.cre,
		ty,
		eff_ism,
		poly_mut,
		space,
		hir::Lifetime::Elided,
		view_mask,
	);

	// Post
	hir::Expr {
		kind: hir::ExprKind::Ref(id, eff_ism),
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: ty,
	}
	.push_ok(ctx.cre)
}

fn low_unary_not(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	id: ast::ExprId,
) -> Status<hir::ExprId> {
	let val = ExprLow::low(ctx, fctx, sum, id)?;
	err_bypass!(ctx, it.pos, val);

	let val_ety = ctx.cre.get(val).ety;

	// Trait lookup: Not
	let op_trt = ctx.lang_trait(sum, LangKey::TraitNot, it.pos)?;
	let op_sid = ctx.sin.sid_not();

	if let Some(expr) = LangOp::literal(ctx, op_trt, op_sid, &[val], |_, ty| ty, it.pos) {
		return Success(expr);
	}

	let (op_fun, op_ret) =
		Infer::lookup_method_with_trait_unary(ctx, sum, op_trt, val, op_sid, it.pos).map_err(|| {
			send_err!(
				sum,
				Message::error(
					X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
						"trait",
						&ctx.type_name(sum, op_trt),
						&ctx.type_name(sum, val_ety),
					]),
					Label::new_pos(it.pos)
				)
			)
		})?;

	if let Some(expr) = LangOp::inline(ctx, sum, op_fun, &[val], op_ret, it.pos)? {
		return Success(expr);
	}

	let op_fun_ty = ctx.cre.get(op_fun).ety;
	let self_kind = if let hir::TypeKind::Fun { self_kind, .. } = ctx.get(op_fun_ty).kind {
		self_kind
	} else {
		None
	};

	let val_arg = match self_kind {
		Some(self_ty) if matches!(ctx.get(self_ty).kind, hir::TypeKind::Ref { ism: true, .. }) => {
			let ty = HiddenSpace::ref_ty(ctx, val, val_ety, true);
			hir::Expr {
				kind: hir::ExprKind::Ref(val, true),
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: ty,
			}
			.push(ctx.cre)
		}
		Some(self_ty) if matches!(ctx.get(self_ty).kind, hir::TypeKind::Ref { ism: false, .. }) => {
			let ty = HiddenSpace::ref_ty(ctx, val, val_ety, false);
			hir::Expr {
				kind: hir::ExprKind::Ref(val, false),
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: ty,
			}
			.push(ctx.cre)
		}
		_ => val,
	};

	let (op_fun, op_ret) = HiddenSpace::op_call(ctx, sum, op_fun, op_ret, &[val_arg], it.pos)?;
	let args = ctx.cre.extra(&[val_arg]);


	// Post
	hir::Expr {
		kind: hir::ExprKind::Call {
			callee: op_fun,
			args,
		},
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: op_ret,
	}
	.push_ok(ctx.cre)
}

fn low_unary_neg(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	id: ast::ExprId,
) -> Status<hir::ExprId> {
	let val = ExprLow::low(ctx, fctx, sum, id)?;
	err_bypass!(ctx, it.pos, val);

	let val_ety = ctx.cre.get(val).ety;

	// Trait lookup: Neg
	let op_trt = ctx.lang_trait(sum, LangKey::TraitNeg, it.pos)?;
	let op_sid = ctx.sin.sid_neg();

	if let Some(expr) = LangOp::literal(ctx, op_trt, op_sid, &[val], |_, ty| ty, it.pos) {
		return Success(expr);
	}

	let (op_fun, op_ret) =
		Infer::lookup_method_with_trait_unary(ctx, sum, op_trt, val, op_sid, it.pos).map_err(|| {
			send_err!(
				sum,
				Message::error(
					X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
						"trait",
						&ctx.type_name(sum, op_trt),
						&ctx.type_name(sum, val_ety),
					]),
					Label::new_pos(it.pos)
				)
			)
		})?;

	if let Some(expr) = LangOp::inline(ctx, sum, op_fun, &[val], op_ret, it.pos)? {
		return Success(expr);
	}

	let op_fun_ty = ctx.cre.get(op_fun).ety;
	let self_kind = if let hir::TypeKind::Fun { self_kind, .. } = ctx.get(op_fun_ty).kind {
		self_kind
	} else {
		None
	};

	let val_arg = match self_kind {
		Some(self_ty) if matches!(ctx.get(self_ty).kind, hir::TypeKind::Ref { ism: true, .. }) => {
			let ty = HiddenSpace::ref_ty(ctx, val, val_ety, true);
			hir::Expr {
				kind: hir::ExprKind::Ref(val, true),
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: ty,
			}
			.push(ctx.cre)
		}
		Some(self_ty) if matches!(ctx.get(self_ty).kind, hir::TypeKind::Ref { ism: false, .. }) => {
			let ty = HiddenSpace::ref_ty(ctx, val, val_ety, false);
			hir::Expr {
				kind: hir::ExprKind::Ref(val, false),
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: ty,
			}
			.push(ctx.cre)
		}
		_ => val,
	};

	let (op_fun, op_ret) = HiddenSpace::op_call(ctx, sum, op_fun, op_ret, &[val_arg], it.pos)?;
	let args = ctx.cre.extra(&[val_arg]);


	// Post
	hir::Expr {
		kind: hir::ExprKind::Call {
			callee: op_fun,
			args,
		},
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: op_ret,
	}
	.push_ok(ctx.cre)
}
