// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use crate::{Ctx, ExprLow, FunCtx, TypeLow, TypeMatch};

use qwc_ast as ast;
use qwc_diagnostic::{
	Label, Message,
	Status::{self, Success},
	StatusApi2, Summary,
	msg::*,
	ret_err, send_err,
};
use qwc_hir::{self as hir, ExprCategory, PushOkApi};


// Cast
pub fn low_cast(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	expr: ast::ExprId,
	target: ast::TypeId,
) -> Status<hir::ExprId> {
	let expr = ExprLow::low(ctx, fctx, sum, expr)?;
	let target = TypeLow::low(ctx, sum, target)?;

	let expr_ty = ctx.cre.get(expr).ety;

	// Identity cast
	if expr_ty == target {
		return Success(expr);
	}


	// Quick
	let is_int = |ty: hir::TypeId| -> bool {
		matches!(
			ctx.get(ctx.resolve_infer(ty)).kind,
			hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(..) | hir::TypeKind::InferInt(..)
		)
	};
	let is_int_like = |ty: hir::TypeId| -> bool {
		matches!(
			ctx.get(ctx.resolve_infer(ty)).kind,
			hir::TypeKind::Int(..)
				| hir::TypeKind::ArchInt(..)
				| hir::TypeKind::InferInt(..)
				| hir::TypeKind::Char
				| hir::TypeKind::ItemEnum { .. }
				| hir::TypeKind::ItemFlag { .. }
		)
	};
	let is_float = |ty: hir::TypeId| -> bool {
		matches!(
			ctx.get(ctx.resolve_infer(ty)).kind,
			hir::TypeKind::Float(..) | hir::TypeKind::InferFloat(..)
		)
	};


	// Every `u8` is a character, but not every wider number
	let to_char = matches!(ctx.get(target).kind, hir::TypeKind::Char)
		&& ctx.resolve_infer(expr_ty) == ctx.prims.ty_u8;

	// Inter integer / character / enum / flags cast
	if is_int_like(expr_ty) && is_int(target) || to_char {
		return hir::Expr {
			kind: hir::ExprKind::IntCast(expr),
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: target,
		}
		.push_ok(ctx.cre);
	}

	// Raw pointer / reference / function -> integer cast (requires unsafe)
	if matches!(
		ctx.get(expr_ty).kind,
		hir::TypeKind::Ptr { .. } | hir::TypeKind::Ref { .. } | hir::TypeKind::Fun { .. }
	) && is_int(target)
	{
		if ctx.cmap.unsafe_level == 0 {
			ret_err!(
				sum,
				Message::error(REQUIRES_UNSAFE_BLOCK, Label::new_pos(it.pos))
			);
		}
		return hir::Expr {
			kind: hir::ExprKind::IntCast(expr),
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: target,
		}
		.push_ok(ctx.cre);
	}

	// Inter float cast
	if is_float(expr_ty) && is_float(target) {
		return hir::Expr {
			kind: hir::ExprKind::FloatCast(expr),
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: target,
		}
		.push_ok(ctx.cre);
	}

	// float -> int cast
	if is_float(expr_ty) && is_int(target) {
		return hir::Expr {
			kind: hir::ExprKind::FloatToIntCast(expr),
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: target,
		}
		.push_ok(ctx.cre);
	}

	// int -> float cast
	if is_int(expr_ty) && is_float(target) {
		return hir::Expr {
			kind: hir::ExprKind::IntToFloatCast(expr),
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: target,
		}
		.push_ok(ctx.cre);
	}


	// Choose
	let ret: Option<(fn(_, _, _, _, _, _) -> _, hir::TypeId)> = match ctx.get(target).kind {
		hir::TypeKind::Ref { kind: target, .. } => match ctx.get(target).kind {
			hir::TypeKind::DynTrait(trait_ty, _) => Some((cast_to_iface_ref, trait_ty)),

			_ => None,
		},

		hir::TypeKind::Ptr { kind: target, .. } => Some((cast_to_ptr, target)),

		hir::TypeKind::ItemTrait { .. } => Some((cast_to_trait, target)),

		_ => None,
	};

	match ret {
		Some((fun, target_unwrap)) => fun(ctx, sum, it, expr, target, target_unwrap),

		None => ret_err!(
			sum,
			Message::error(
				CANNOT_CAST_X_TO_Y.args(&[&ctx.type_name(sum, expr_ty), &ctx.type_name(sum, target)]),
				Label::new(it.pos, CANNOT_CAST),
			)
		),
	}
}


fn cannot_cast(
	ctx: &Ctx,
	sum: &mut Summary,
	pos: hir::Span,
	from: hir::TypeId,
	to: hir::TypeId,
) -> Message {
	Message::error(
		CANNOT_CAST_X_TO_Y.args(&[&ctx.type_name(sum, from), &ctx.type_name(sum, to)]),
		Label::new(pos, CANNOT_CAST),
	)
}

fn cast_to_iface_ref(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	expr: hir::ExprId,
	target: hir::TypeId,
	target_unwrap: hir::TypeId,
) -> Status<hir::ExprId> {
	let expr_ty = ctx.cre.get(expr).ety;

	// Any value with a size may stand behind a `&dyn`
	let (hir::TypeKind::Ref { kind, ism, .. }, hir::TypeKind::Ref { ism: want, .. }) =
		(ctx.get(expr_ty).kind, ctx.get(target).kind)
	else {
		ret_err!(sum, cannot_cast(ctx, sum, it.pos, expr_ty, target));
	};
	let kind = ctx.resolve_infer(kind);
	let default = match ctx.get(kind).kind {
		hir::TypeKind::InferInt(..) => Some(ctx.prims.ty_i32),
		hir::TypeKind::InferFloat(..) => Some(ctx.prims.ty_f32),
		_ => None,
	};
	let expr_unwrap = match default {
		Some(default) => {
			TypeMatch::matches(ctx, sum, default, kind, it.pos, None)?;
			default
		}
		None => kind,
	};
	let has_size = !matches!(
		ctx.get(expr_unwrap).kind,
		hir::TypeKind::Slice(_) | hir::TypeKind::Str | hir::TypeKind::DynTrait(..)
	);
	if !has_size || want && !ism {
		ret_err!(sum, cannot_cast(ctx, sum, it.pos, expr_ty, target));
	}

	if !crate::Bounds::implements(ctx, sum, expr_unwrap, target_unwrap) {
		ret_err!(
			sum,
			Message::error(
				X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
					"trait",
					&ctx.type_name(sum, target_unwrap),
					&ctx.type_name(sum, expr_unwrap)
				]),
				Label::new_pos(it.pos),
			)
		);
	}
	crate::Bounds::check_dyn_types(ctx, sum, expr_unwrap, target, it.pos)?;

	if crate::GenericImpl::generic_in(ctx, expr_unwrap).is_none() {
		crate::Bounds::materialize_dyn(ctx, sum, expr_unwrap, target_unwrap);
	}


	// Post
	hir::Expr {
		kind: hir::ExprKind::CastToIfaceRef {
			ref_of_expr: expr,
			ref_of_type: expr_unwrap,
			target_iface: target_unwrap,
		},
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: target,
	}
	.push_ok(ctx.cre)
}

fn cast_to_trait(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	expr: hir::ExprId,
	target: hir::TypeId,
	_: hir::TypeId,
) -> Status<hir::ExprId> {
	let expr_ty = ctx.cre.get(expr).ety;

	// Choose
	match ctx.get(expr_ty).kind {
		hir::TypeKind::Struct(..) | hir::TypeKind::ItemStruct { .. } => Some(()),

		_ => None,
	}
	.status()
	.map_err(|| {
		send_err!(
			sum,
			Message::error(
				CANNOT_CAST_X_TO_Y.args(&[&ctx.type_name(sum, expr_ty), &ctx.type_name(sum, target)]),
				Label::new(it.pos, CANNOT_CAST),
			)
		)
	})?;


	// Search
	ctx
		.type_impls
		.get(&expr_ty)
		.and_then(|tyfuns| tyfuns.traits.get(&target))
		.status()
		.map_err(|| {
			send_err!(
				sum,
				Message::error(
					X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
						"trait",
						&ctx.type_name(sum, target),
						&ctx.type_name(sum, expr_ty)
					]),
					Label::new_pos(it.pos),
				)
			)
		})?;


	// Static & Hidden
	let hidden = ctx.tin.ty_trait_from(ctx.cre, expr_ty, target);


	// Post
	hir::Expr {
		kind: hir::ExprKind::CastToTrait {
			expr,
			target_trait: target,
		},
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: hidden,
	}
	.push_ok(ctx.cre)
}


fn cast_to_ptr(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	expr: hir::ExprId,
	target: hir::TypeId,
	target_unwrap: hir::TypeId,
) -> Status<hir::ExprId> {
	let expr_ty = ctx.cre.get(expr).ety;

	// Integer -> raw pointer or raw pointer -> raw pointer (requires unsafe)
	if matches!(
		ctx.get(expr_ty).kind,
		hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(..) | hir::TypeKind::Ptr { .. }
	) {
		if ctx.cmap.unsafe_level == 0 {
			ret_err!(
				sum,
				Message::error(REQUIRES_UNSAFE_BLOCK, Label::new_pos(it.pos))
			);
		}
		return hir::Expr {
			kind: hir::ExprKind::CastToPtr { expr },
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: target,
		}
		.push_ok(ctx.cre);
	}

	// Choose
	let expr_unwrap = match ctx.get(expr_ty).kind {
		hir::TypeKind::Ref { kind: expr_ty, .. } => Some(expr_ty),
		_ => None,
	}
	.status()
	.map_err(|| {
		send_err!(
			sum,
			Message::error(
				CANNOT_CAST_X_TO_Y.args(&[&ctx.type_name(sum, expr_ty), &ctx.type_name(sum, target)]),
				Label::new(it.pos, CANNOT_CAST),
			)
		)
	})?;

	// `&T as ^u8` reinterprets any reference as a byte pointer.
	let is_byte_ptr = matches!(ctx.get(target_unwrap).kind, hir::TypeKind::Int(8, false));

	if !is_byte_ptr {
		let mut scratch = Summary::new();
		if let Status::Fail =
			TypeMatch::matches(ctx, &mut scratch, target_unwrap, expr_unwrap, it.pos, None)
		{
			ret_err!(
				sum,
				Message::error(
					CANNOT_CAST_X_TO_Y.args(&[&ctx.type_name(sum, expr_ty), &ctx.type_name(sum, target)]),
					Label::new(it.pos, CANNOT_CAST),
				)
			);
		}
	}


	if ctx.cmap.unsafe_level == 0 {
		ret_err!(
			sum,
			Message::error(REQUIRES_UNSAFE_BLOCK, Label::new_pos(it.pos))
		);
	}


	// Post
	hir::Expr {
		kind: hir::ExprKind::CastToPtr { expr },
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: target,
	}
	.push_ok(ctx.cre)
}
