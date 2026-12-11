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
	Label, Message,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err, send_err,
};
use qwc_hir::{self as hir, ExprCategory, LangKey, PushOkApi};

use crate::{Ctx, FunCtx, ExprLow, Infer};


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
		Deref => low_unary_deref(ctx, fctx, sum, it, id),

		Ref { ism } => low_unary_ref(ctx, fctx, sum, it, id, ism),

		Not => low_unary_not(ctx, fctx, sum, it, id),

		Neg => low_unary_neg(ctx, fctx, sum, it, id),
		Poz => ExprLow::low(ctx, fctx, sum, id),

		_ => todo!("{op:#?}"),
	}
}

fn low_unary_deref(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	id: ast::ExprId,
) -> Status<hir::ExprId> {
	let val = ExprLow::low(ctx, fctx, sum, id)?;
	err_bypass!(ctx, it.pos, val);

	let val_ety = ctx.cre.get(val).ety;
	let val_ty = ctx.get(val_ety);

	// Primitive ref deref
	if let hir::TypeKind::Ref { kind: ty, ism, .. } = val_ty.kind {
		return hir::Expr {
			kind: hir::ExprKind::Deref(val),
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
			kind: hir::ExprKind::Deref(val),
			category: ExprCategory::lvalue(ism),
			pos: it.pos,
			ety: ty,
		}
		.push_ok(ctx.cre);
	}

	// Trait lookup: Deref
	let op_trt = ctx.lang_trait(sum, LangKey::TraitDeref, it.pos)?;
	let op_sid = ctx.sin.sid_deref();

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

	let op_fun_ty = ctx.cre.get(op_fun).ety;
	let self_kind = if let hir::TypeKind::Fun { self_kind, .. } = ctx.get(op_fun_ty).kind {
		self_kind
	} else {
		None
	};

	let val_arg = match self_kind {
		Some(self_ty) if matches!(ctx.get(self_ty).kind, hir::TypeKind::Ref { ism: true, .. }) => {
			let ty = ctx.tin.ty_ref(ctx.cre, val_ety, true, None);
			hir::Expr {
				kind: hir::ExprKind::Ref(val, true),
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: ty,
			}
			.push(ctx.cre)
		}
		Some(self_ty) if matches!(ctx.get(self_ty).kind, hir::TypeKind::Ref { ism: false, .. }) => {
			let ty = ctx.tin.ty_ref(ctx.cre, val_ety, false, None);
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

fn low_unary_ref(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	id: ast::ExprId,
	ism: bool,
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

	let id = if let ast::ExprKind::Index { callee, args } = ctx.src.get(id).kind {
		let idx_ast = ctx.src.get(id);
		super::operator_p::low_index(ctx, fctx, sum, idx_ast, callee, args, ism)?
	} else {
		ExprLow::low(ctx, fctx, sum, id)?
	};
	err_bypass!(ctx, ctx.cre.get(id).pos, id);

	if ism {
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

	let ty = ctx.cre.get(id).ety;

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

	let ty = ctx.tin.ty_ref(ctx.cre, ty, ism, None);

	// Post
	hir::Expr {
		kind: hir::ExprKind::Ref(id, ism),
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
	let val_ty = ctx.get(val_ety);

	// Primitive bool not
	if let hir::TypeKind::Bool = val_ty.kind {
		return hir::Expr {
			kind: hir::ExprKind::BoolNot(val),
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: val_ety,
		}
		.push_ok(ctx.cre);
	}

	// Primitive integer bitwise not (`!int`)
	if let hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(..) | hir::TypeKind::InferInt(..) =
		val_ty.kind
	{
		return hir::Expr {
			kind: hir::ExprKind::IntNot(val),
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: val_ety,
		}
		.push_ok(ctx.cre);
	}

	// Primitive flags bitwise not (`!flags`): invert and zero out undefined bits
	if let hir::TypeKind::ItemFlag { repr, values, .. } = val_ty.kind {
		let mask: u128 = {
			let krate = ctx.get_krate(val_ety.cid());
			let mut acc = 0u128;
			for field_id in krate.extra_get(values) {
				if let hir::Thing::NamedConst(_, cons) = *krate.get(field_id) {
					let bits = match cons {
						hir::Const::U8(v) => v as u128,
						hir::Const::U16(v) => v as u128,
						hir::Const::U32(v) => v as u128,
						hir::Const::U64(v) => v as u128,
						hir::Const::U128(v) => v,
						_ => 0,
					};
					acc |= bits;
				}
			}
			acc
		};
		let mask_const = match ctx.get(repr).kind {
			hir::TypeKind::Int(8, false) => hir::Const::U8(mask as u8),
			hir::TypeKind::Int(16, false) => hir::Const::U16(mask as u16),
			hir::TypeKind::Int(32, false) => hir::Const::U32(mask as u32),
			hir::TypeKind::Int(64, false) => hir::Const::U64(mask as u64),
			hir::TypeKind::Int(128, false) => hir::Const::U128(mask),
			_ => hir::Const::U32(mask as u32),
		};

		let not_expr = hir::Expr {
			kind: hir::ExprKind::IntNot(val),
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: val_ety,
		}
		.push(ctx.cre);

		let mask_expr = hir::Expr {
			kind: hir::ExprKind::Const(mask_const),
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: val_ety,
		}
		.push(ctx.cre);

		return hir::Expr {
			kind: hir::ExprKind::IntLogic {
				op: hir::IntLogicOp::And,
				lhs: not_expr,
				rhs: mask_expr,
			},
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: val_ety,
		}
		.push_ok(ctx.cre);
	}

	// Trait lookup: Not
	let op_trt = ctx.lang_trait(sum, LangKey::TraitNot, it.pos)?;
	let op_sid = ctx.sin.sid_not();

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

	let op_fun_ty = ctx.cre.get(op_fun).ety;
	let self_kind = if let hir::TypeKind::Fun { self_kind, .. } = ctx.get(op_fun_ty).kind {
		self_kind
	} else {
		None
	};

	let val_arg = match self_kind {
		Some(self_ty) if matches!(ctx.get(self_ty).kind, hir::TypeKind::Ref { ism: true, .. }) => {
			let ty = ctx.tin.ty_ref(ctx.cre, val_ety, true, None);
			hir::Expr {
				kind: hir::ExprKind::Ref(val, true),
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: ty,
			}
			.push(ctx.cre)
		}
		Some(self_ty) if matches!(ctx.get(self_ty).kind, hir::TypeKind::Ref { ism: false, .. }) => {
			let ty = ctx.tin.ty_ref(ctx.cre, val_ety, false, None);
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
	let val_ty = ctx.get(val_ety);

	// Primitive signed integer negation
	if let hir::TypeKind::ArchInt(true) | hir::TypeKind::Int(_, true) | hir::TypeKind::InferInt(..) =
		val_ty.kind
	{
		return hir::Expr {
			kind: hir::ExprKind::IntNeg(val),
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: val_ety,
		}
		.push_ok(ctx.cre);
	}

	// Primitive float negation
	if let hir::TypeKind::Float(..) | hir::TypeKind::InferFloat(..) = val_ty.kind {
		return hir::Expr {
			kind: hir::ExprKind::FloatNeg(val),
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: val_ety,
		}
		.push_ok(ctx.cre);
	}

	// Trait lookup: Neg
	let op_trt = ctx.lang_trait(sum, LangKey::TraitNeg, it.pos)?;
	let op_sid = ctx.sin.sid_neg();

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

	let op_fun_ty = ctx.cre.get(op_fun).ety;
	let self_kind = if let hir::TypeKind::Fun { self_kind, .. } = ctx.get(op_fun_ty).kind {
		self_kind
	} else {
		None
	};

	let val_arg = match self_kind {
		Some(self_ty) if matches!(ctx.get(self_ty).kind, hir::TypeKind::Ref { ism: true, .. }) => {
			let ty = ctx.tin.ty_ref(ctx.cre, val_ety, true, None);
			hir::Expr {
				kind: hir::ExprKind::Ref(val, true),
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: ty,
			}
			.push(ctx.cre)
		}
		Some(self_ty) if matches!(ctx.get(self_ty).kind, hir::TypeKind::Ref { ism: false, .. }) => {
			let ty = ctx.tin.ty_ref(ctx.cre, val_ety, false, None);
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
