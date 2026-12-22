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


	// Inter integer / enum / flags cast
	if is_int_like(expr_ty) && is_int(target) {
		return hir::Expr {
			kind: hir::ExprKind::IntCast(expr),
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: target,
		}
		.push_ok(ctx.cre);
	}

	// Raw pointer / reference -> integer cast (requires unsafe)
	if matches!(
		ctx.get(expr_ty).kind,
		hir::TypeKind::Ptr { .. } | hir::TypeKind::Ref { .. }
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
			hir::TypeKind::DynTrait(trait_ty) => Some((cast_to_iface_ref, trait_ty)),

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


fn cast_to_iface_ref(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	expr: hir::ExprId,
	target: hir::TypeId,
	target_unwrap: hir::TypeId,
) -> Status<hir::ExprId> {
	let expr_ty = ctx.cre.get(expr).ety;

	// Choose
	let expr_unwrap = match ctx.get(expr_ty).kind {
		hir::TypeKind::Ref { kind: expr_ty, .. } => {
			// Choose
			match ctx.get(expr_ty).kind {
				hir::TypeKind::Struct(..) | hir::TypeKind::ItemStruct { .. } => Some(expr_ty),

				_ => None,
			}
		}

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


	// Search local impls, then dependency crate impls
	let found_local = ctx
		.type_impls
		.get(&expr_unwrap)
		.and_then(|tyfuns| tyfuns.traits.get(&target_unwrap))
		.is_some();

	let found_dep = if found_local {
		true
	} else {
		ctx.imods.iter().any(|&cid| {
			let dep_krate = ctx.ideps.get(cid);
			dep_krate.impl_items().into_iter().any(|impl_id| {
				matches!(
					ctx.get(impl_id).kind,
					hir::ItemKind::Impl {
						type_ty,
						trait_ty: Some(t),
						..
					} if type_ty == expr_unwrap && t == target_unwrap
				)
			})
		})
	};

	if !found_dep {
		ret_err!(
			sum,
			Message::error(
				X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
					"iface",
					&ctx.type_name(sum, target),
					&ctx.type_name(sum, expr_ty)
				]),
				Label::new_pos(it.pos),
			)
		);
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
