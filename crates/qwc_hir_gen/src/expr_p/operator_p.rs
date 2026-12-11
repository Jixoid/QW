// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use itertools::{Itertools, izip};
use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err, send_err,
};
use qwc_hir::{self as hir, ExprCategory, LangKey, PushOkApi};
use qwc_ast::{self as ast, Ident};
use qwc_string_interner::Sid;
use rustc_hash::FxHashMap;

use super::helper;
use crate::{Ctx, ExprLow, TypeMatch, expr_p::const_p, FunCtx, Infer};


// Binary
pub fn low_binary(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	op: ast::BinaryOp,
	lhs: ast::ExprId,
	rhs: ast::ExprId,
) -> Status<hir::ExprId> {
	let lhs = ExprLow::low(ctx, fctx, sum, lhs)?;
	let rhs = ExprLow::low(ctx, fctx, sum, rhs)?;

	err_bypass!(ctx, it.pos, lhs, rhs);

	use ast::BinaryOp::*;

	let ex = match op {
		// Arithmetic
		Add | Sub | Mul | Div | Rem => low_binary_arithmetic(ctx, sum, it, op, lhs, rhs)?,

		Gt | Lt | GtEq | LtEq | Eq | Ne => low_binary_condition(ctx, sum, it, op, lhs, rhs)?,

		And | Or | Xor => low_binary_logic(ctx, sum, it, op, lhs, rhs)?,

		BitAnd | BitOr | BitXor | Shl | Shr => low_binary_bit(ctx, sum, it, op, lhs, rhs)?,

		Overlap => low_binary_overlap(ctx, sum, it, lhs, rhs)?,

		_ => todo!("{op:#?}"),
	};

	Success(ex)
}

fn try_unify_numeric(
	ctx: &Ctx,
	lhs_ety: hir::TypeId,
	rhs_ety: hir::TypeId,
	pos: Span,
) -> Option<hir::TypeId> {
	let t1 = ctx.resolve_infer(lhs_ety);
	let t2 = ctx.resolve_infer(rhs_ety);
	let k1 = ctx.get(t1).kind;
	let k2 = ctx.get(t2).kind;

	let is_int = |k| {
		matches!(
			k,
			hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(..) | hir::TypeKind::InferInt(..)
		)
	};
	let is_flt = |k| matches!(k, hir::TypeKind::Float(..) | hir::TypeKind::InferFloat(..));

	if (is_int(k1) && is_int(k2)) || (is_flt(k1) && is_flt(k2)) {
		let mut tmp = Summary::new();
		if matches!(
			TypeMatch::matches(ctx, &mut tmp, t1, t2, pos, None),
			Status::Success(())
		) {
			return Some(ctx.resolve_infer(t1));
		}
	}
	None
}

fn low_binary_arithmetic(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	op: ast::BinaryOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<hir::ExprId> {
	let lhs_ety = ctx.cre.get(lhs).ety;
	let rhs_ety = ctx.cre.get(rhs).ety;

	if let Some(res_ety) = try_unify_numeric(ctx, lhs_ety, rhs_ety, it.pos) {
		let res_kind = ctx.get(res_ety).kind;
		if matches!(
			res_kind,
			hir::TypeKind::ArchInt(..) | hir::TypeKind::Int(..) | hir::TypeKind::InferInt(..)
		) {
			use ast::BinaryOp::*;
			let op = match op {
				Add => hir::IntArithmeticOp::Add,
				Sub => hir::IntArithmeticOp::Sub,
				Mul => hir::IntArithmeticOp::Mul,
				Div => hir::IntArithmeticOp::Div,
				Rem => hir::IntArithmeticOp::Rem,
				_ => unreachable!(),
			};
			let flg = hir::IntArithmeticFlg::Overflow;

			return hir::Expr {
				kind: hir::ExprKind::IntArithmetic { op, flg, lhs, rhs },
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: res_ety,
			}
			.push_ok(ctx.cre);
		}

		if matches!(res_kind, hir::TypeKind::Float(..) | hir::TypeKind::InferFloat(..)) {
			use ast::BinaryOp::*;
			let op = match op {
				Add => hir::FloatArithmeticOp::Add,
				Sub => hir::FloatArithmeticOp::Sub,
				Mul => hir::FloatArithmeticOp::Mul,
				Div => hir::FloatArithmeticOp::Div,
				Rem => hir::FloatArithmeticOp::Rem,
				_ => unreachable!(),
			};

			return hir::Expr {
				kind: hir::ExprKind::FloatArithmetic { op, lhs, rhs },
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: res_ety,
			}
			.push_ok(ctx.cre);
		}
	}

	use ast::BinaryOp::*;
	let (op_trt, op_sid) = match op {
		Add => (
			ctx.lang_trait(sum, LangKey::TraitAdd, it.pos)?,
			ctx.sin.sid_add(),
		),
		Sub => (
			ctx.lang_trait(sum, LangKey::TraitSub, it.pos)?,
			ctx.sin.sid_sub(),
		),
		Mul => (
			ctx.lang_trait(sum, LangKey::TraitMul, it.pos)?,
			ctx.sin.sid_mul(),
		),
		Div => (
			ctx.lang_trait(sum, LangKey::TraitDiv, it.pos)?,
			ctx.sin.sid_div(),
		),
		Rem => (
			ctx.lang_trait(sum, LangKey::TraitRem, it.pos)?,
			ctx.sin.sid_rem(),
		),
		_ => unreachable!(),
	};

	// Find Impl
	let (op_fun, op_ret) =
		Infer::lookup_method_with_trait(ctx, sum, op_trt, lhs, rhs, op_sid, it.pos).map_err(|| {
			send_err!(
				sum,
				Message::error(
					X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
						"trait",
						&format!(
							"{}<{}>",
							ctx.type_name(sum, op_trt),
							ctx.type_name(sum, ctx.cre.get(rhs).ety)
						),
						&ctx.type_name(sum, ctx.cre.get(lhs).ety),
					]),
					Label::new_pos(it.pos)
				)
			)
		})?;


	let args = ctx.cre.extra(&[lhs, rhs]);

	let it = hir::Expr {
		kind: hir::ExprKind::Call {
			callee: op_fun,
			args,
		},
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: op_ret,
	}
	.push(ctx.cre);

	Success(it)
}

fn low_binary_condition(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	op: ast::BinaryOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<hir::ExprId> {
	let lhs_ety = ctx.cre.get(lhs).ety;
	let rhs_ety = ctx.cre.get(rhs).ety;

	if let Some(res_ety) = try_unify_numeric(ctx, lhs_ety, rhs_ety, it.pos) {
		let res_kind = ctx.get(res_ety).kind;
		if matches!(
			res_kind,
			hir::TypeKind::ArchInt(..) | hir::TypeKind::Int(..) | hir::TypeKind::InferInt(..)
		) {
			use ast::BinaryOp::*;

			let op = match op {
				Gt => hir::IntConditionOp::Gt,
				Lt => hir::IntConditionOp::Lt,
				GtEq => hir::IntConditionOp::GtEq,
				LtEq => hir::IntConditionOp::LtEq,
				Eq => hir::IntConditionOp::Eq,
				Ne => hir::IntConditionOp::Ne,
				_ => panic!(),
			};

			let this = hir::Expr {
				kind: hir::ExprKind::IntCondition { op, lhs, rhs },
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: ctx.prims.ty_bool,
			};

			return Success(ctx.cre.push(this));
		}

		if matches!(res_kind, hir::TypeKind::Float(..) | hir::TypeKind::InferFloat(..)) {
			use ast::BinaryOp::*;

			let op = match op {
				Gt => hir::FloatConditionOp::Gt,
				Lt => hir::FloatConditionOp::Lt,
				GtEq => hir::FloatConditionOp::GtEq,
				LtEq => hir::FloatConditionOp::LtEq,
				Eq => hir::FloatConditionOp::Eq,
				Ne => hir::FloatConditionOp::Ne,
				_ => panic!(),
			};

			let this = hir::Expr {
				kind: hir::ExprKind::FloatCondition { op, lhs, rhs },
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: ctx.prims.ty_bool,
			};

			return Success(ctx.cre.push(this));
		}
	}

	let lhs_ty = ctx.get(lhs_ety);

	if lhs_ety == rhs_ety
		&& matches!(
			lhs_ty.kind,
			hir::TypeKind::ItemEnum { .. } | hir::TypeKind::ItemFlag { .. }
		)
		&& matches!(op, ast::BinaryOp::Eq | ast::BinaryOp::Ne)
	{
		let op = match op {
			ast::BinaryOp::Eq => hir::IntConditionOp::Eq,
			ast::BinaryOp::Ne => hir::IntConditionOp::Ne,
			_ => unreachable!(),
		};

		return hir::Expr {
			kind: hir::ExprKind::IntCondition { op, lhs, rhs },
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: ctx.prims.ty_bool,
		}
		.push_ok(ctx.cre);
	}

	if lhs_ety == rhs_ety && matches!(lhs_ty.kind, hir::TypeKind::Char) {
		use ast::BinaryOp::*;

		let op = match op {
			Gt => hir::IntConditionOp::Gt,
			Lt => hir::IntConditionOp::Lt,
			GtEq => hir::IntConditionOp::GtEq,
			LtEq => hir::IntConditionOp::LtEq,
			Eq => hir::IntConditionOp::Eq,
			Ne => hir::IntConditionOp::Ne,
			_ => panic!(),
		};

		let this = hir::Expr {
			kind: hir::ExprKind::IntCondition { op, lhs, rhs },
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: ctx.prims.ty_bool,
		};

		return Success(ctx.cre.push(this));
	}

	if lhs_ety == rhs_ety && matches!(lhs_ty.kind, hir::TypeKind::Float(..)) {
		use ast::BinaryOp::*;

		let op = match op {
			Gt => hir::FloatConditionOp::Gt,
			Lt => hir::FloatConditionOp::Lt,
			GtEq => hir::FloatConditionOp::GtEq,
			LtEq => hir::FloatConditionOp::LtEq,
			Eq => hir::FloatConditionOp::Eq,
			Ne => hir::FloatConditionOp::Ne,
			_ => panic!(),
		};

		let this = hir::Expr {
			kind: hir::ExprKind::FloatCondition { op, lhs, rhs },
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: ctx.prims.ty_bool,
		};

		return Success(ctx.cre.push(this));
	}

	if lhs_ety == rhs_ety && matches!(lhs_ty.kind, hir::TypeKind::Bool) {
		use ast::BinaryOp::*;

		let op = match op {
			Eq => hir::BoolConditionOp::Eq,
			Ne => hir::BoolConditionOp::Ne,

			Gt | Lt | GtEq | LtEq => {
				let trt = ctx.lang_trait(sum, LangKey::TraitPartialOrd, it.pos)?;
				ret_err!(
					sum,
					Message::error(
						X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
							"trait",
							&format!(
								"{}<{}>",
								ctx.type_name(sum, trt),
								ctx.type_name(sum, rhs_ety)
							),
							&ctx.type_name(sum, lhs_ety),
						]),
						Label::new_pos(it.pos)
					)
				)
			}

			_ => panic!(),
		};

		let this = hir::Expr {
			kind: hir::ExprKind::BoolCondition { op, lhs, rhs },
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: ctx.prims.ty_bool,
		};

		return Success(ctx.cre.push(this));
	}


	use ast::BinaryOp::*;
	let (op_trt, op_sid) = match op {
		Eq => (
			ctx.lang_trait(sum, LangKey::TraitPartialEq, it.pos)?,
			ctx.sin.sid_eq(),
		),
		Ne => (
			ctx.lang_trait(sum, LangKey::TraitPartialEq, it.pos)?,
			ctx.sin.sid_ne(),
		),
		Lt => (
			ctx.lang_trait(sum, LangKey::TraitPartialOrd, it.pos)?,
			ctx.sin.sid_lt(),
		),
		LtEq => (
			ctx.lang_trait(sum, LangKey::TraitPartialOrd, it.pos)?,
			ctx.sin.sid_le(),
		),
		Gt => (
			ctx.lang_trait(sum, LangKey::TraitPartialOrd, it.pos)?,
			ctx.sin.sid_gt(),
		),
		GtEq => (
			ctx.lang_trait(sum, LangKey::TraitPartialOrd, it.pos)?,
			ctx.sin.sid_ge(),
		),
		_ => panic!("unsupported condition operator: {:?}", op),
	};

	let (op_fun, op_ret) =
		Infer::lookup_method_with_trait(ctx, sum, op_trt, lhs, rhs, op_sid, it.pos).map_err(|| {
			send_err!(
				sum,
				Message::error(
					X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
						"trait",
						&format!(
							"{}<{}>",
							ctx.type_name(sum, op_trt),
							ctx.type_name(sum, rhs_ety)
						),
						&ctx.type_name(sum, lhs_ety),
					]),
					Label::new_pos(it.pos)
				)
			)
		})?;

	let op_fun_ty = ctx.cre.get(op_fun).ety;
	let (self_kind, param_ty) = if let hir::TypeKind::Fun {
		self_kind, args, ..
	} = ctx.get(op_fun_ty).kind
	{
		let param_ty = ctx.extra_get(args).next().map(|id| {
			let hir::Thing::NamedType(_, ty) = *ctx.get(id) else {
				unreachable!()
			};
			ty
		});
		(self_kind, param_ty)
	} else {
		(None, None)
	};

	let lhs_arg = match self_kind {
		Some(self_ty) if matches!(ctx.get(self_ty).kind, hir::TypeKind::Ref { ism: true, .. }) => {
			let ty = ctx.tin.ty_ref(ctx.cre, lhs_ety, true, None);
			hir::Expr {
				kind: hir::ExprKind::Ref(lhs, true),
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: ty,
			}
			.push(ctx.cre)
		}
		Some(self_ty) if matches!(ctx.get(self_ty).kind, hir::TypeKind::Ref { ism: false, .. }) => {
			let ty = ctx.tin.ty_ref(ctx.cre, lhs_ety, false, None);
			hir::Expr {
				kind: hir::ExprKind::Ref(lhs, false),
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: ty,
			}
			.push(ctx.cre)
		}
		_ => lhs,
	};

	let rhs_arg = match param_ty {
		Some(param_ty) if matches!(ctx.get(param_ty).kind, hir::TypeKind::Ref { ism: true, .. }) => {
			let ty = ctx.tin.ty_ref(ctx.cre, rhs_ety, true, None);
			hir::Expr {
				kind: hir::ExprKind::Ref(rhs, true),
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: ty,
			}
			.push(ctx.cre)
		}
		Some(param_ty)
			if matches!(
				ctx.get(param_ty).kind,
				hir::TypeKind::Ref { ism: false, .. }
			) =>
		{
			let ty = ctx.tin.ty_ref(ctx.cre, rhs_ety, false, None);
			hir::Expr {
				kind: hir::ExprKind::Ref(rhs, false),
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: ty,
			}
			.push(ctx.cre)
		}
		_ => rhs,
	};

	let args = ctx.cre.extra(&[lhs_arg, rhs_arg]);

	let this = hir::Expr {
		kind: hir::ExprKind::Call {
			callee: op_fun,
			args,
		},
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: op_ret,
	}
	.push(ctx.cre);

	Success(this)
}

fn low_binary_logic(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	op: ast::BinaryOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<hir::ExprId> {
	let lhs_ex = ctx.cre.get(lhs);
	let rhs_ex = ctx.cre.get(rhs);

	let lhs_ety = lhs_ex.ety;
	let rhs_ety = rhs_ex.ety;
	let lhs_ty = ctx.get(lhs_ety);

	if !matches!(lhs_ty.kind, hir::TypeKind::Bool) {
		let found = ctx.type_name(sum, lhs_ety);
		ret_err!(
			sum,
			Message::error(
				EXPECTED_BUT_FOUND.args(&["bool", &found]),
				Label::new_pos(it.pos)
			)
		);
	}

	if lhs_ety != rhs_ety {
		let found = ctx.type_name(sum, rhs_ety);
		ret_err!(
			sum,
			Message::error(
				MISMATCHED_TYPES.args(&["bool", &found]),
				Label::new_pos(it.pos)
			)
		);
	}

	use ast::BinaryOp::*;

	let kind = match op {
		And => hir::ExprKind::If {
			cond: lhs,
			then: rhs,
			elsb: Some(const_p::low_bool(ctx, it, false)?),
		},

		Or => hir::ExprKind::If {
			cond: lhs,
			then: const_p::low_bool(ctx, it, true)?,
			elsb: Some(rhs),
		},

		Xor => hir::ExprKind::BoolLogic {
			op: hir::BoolLogicOp::Xor,
			lhs,
			rhs,
		},

		_ => unreachable!(),
	};


	// Post
	let this = hir::Expr {
		kind,
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: ctx.prims.ty_bool,
	};

	Success(ctx.cre.push(this))
}

fn low_binary_bit(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	op: ast::BinaryOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<hir::ExprId> {
	let lhs_ety = ctx.cre.get(lhs).ety;
	let rhs_ety = ctx.cre.get(rhs).ety;

	TypeMatch::matches(ctx, sum, lhs_ety, rhs_ety, it.pos, None)?;
	let res_ety = ctx.resolve_infer(lhs_ety);
	let lhs_ty = ctx.get(res_ety);

	use ast::BinaryOp::*;

	// Primitive integer bitwise & shift
	if matches!(
		lhs_ty.kind,
		hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(..) | hir::TypeKind::InferInt(..)
	) || (matches!(lhs_ty.kind, hir::TypeKind::ItemFlag { .. })
		&& matches!(
			op,
			ast::BinaryOp::BitAnd | ast::BinaryOp::BitOr | ast::BinaryOp::BitXor
		)) {
		let op = match op {
			BitAnd => hir::IntLogicOp::And,
			BitOr => hir::IntLogicOp::Or,
			BitXor => hir::IntLogicOp::Xor,
			Shl => hir::IntLogicOp::Shl,
			Shr => hir::IntLogicOp::Shr,
			_ => unreachable!(),
		};

		return hir::Expr {
			kind: hir::ExprKind::IntLogic { op, lhs, rhs },
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: res_ety,
		}
		.push_ok(ctx.cre);
	}

	// Flags bitwise `&`, `|`, `^`
	if matches!(lhs_ty.kind, hir::TypeKind::ItemFlag { .. }) && matches!(op, BitAnd | BitOr | BitXor)
	{
		let op = match op {
			BitAnd => hir::IntLogicOp::And,
			BitOr => hir::IntLogicOp::Or,
			BitXor => hir::IntLogicOp::Xor,
			_ => unreachable!(),
		};

		return hir::Expr {
			kind: hir::ExprKind::IntLogic { op, lhs, rhs },
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: lhs_ety,
		}
		.push_ok(ctx.cre);
	}

	// Non-short-circuiting bool `&`, `|`, `^`
	if matches!(lhs_ty.kind, hir::TypeKind::Bool) && matches!(op, BitAnd | BitOr | BitXor) {
		let op = match op {
			BitAnd => hir::BoolLogicOp::And,
			BitOr => hir::BoolLogicOp::Or,
			BitXor => hir::BoolLogicOp::Xor,
			_ => unreachable!(),
		};

		return hir::Expr {
			kind: hir::ExprKind::BoolLogic { op, lhs, rhs },
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: ctx.prims.ty_bool,
		}
		.push_ok(ctx.cre);
	}

	let found = ctx.type_name(sum, lhs_ety);
	ret_err!(
		sum,
		Message::error(
			EXPECTED_BUT_FOUND.args(&["integer", &found]),
			Label::new_pos(it.pos)
		)
	)
}

fn low_binary_overlap(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<hir::ExprId> {
	let lhs_ety = ctx.cre.get(lhs).ety;
	let rhs_ety = ctx.cre.get(rhs).ety;

	if lhs_ety != rhs_ety {
		let l_name = ctx.type_name(sum, lhs_ety);
		let r_name = ctx.type_name(sum, rhs_ety);
		ret_err!(
			sum,
			Message::error(
				MISMATCHED_TYPES.args(&[&l_name, &r_name]),
				Label::new_pos(it.pos)
			)
		);
	}

	if let hir::TypeKind::ItemFlag { repr, .. } = ctx.get(lhs_ety).kind {
		let and_expr = hir::Expr {
			kind: hir::ExprKind::IntLogic {
				op: hir::IntLogicOp::And,
				lhs,
				rhs,
			},
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: lhs_ety,
		}
		.push(ctx.cre);

		let zero_const = match ctx.get(repr).kind {
			hir::TypeKind::Int(8, false) => hir::Const::U8(0),
			hir::TypeKind::Int(16, false) => hir::Const::U16(0),
			hir::TypeKind::Int(32, false) => hir::Const::U32(0),
			hir::TypeKind::Int(64, false) => hir::Const::U64(0),
			hir::TypeKind::Int(128, false) => hir::Const::U128(0),
			_ => hir::Const::U64(0),
		};

		let zero_expr = hir::Expr {
			kind: hir::ExprKind::Const(zero_const),
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: lhs_ety,
		}
		.push(ctx.cre);

		return hir::Expr {
			kind: hir::ExprKind::IntCondition {
				op: hir::IntConditionOp::Ne,
				lhs: and_expr,
				rhs: zero_expr,
			},
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: ctx.prims.ty_bool,
		}
		.push_ok(ctx.cre);
	}

	let found = ctx.type_name(sum, lhs_ety);
	ret_err!(
		sum,
		Message::error(
			EXPECTED_BUT_FOUND.args(&["flags", &found]),
			Label::new_pos(it.pos)
		)
	)
}


// Assign
pub fn low_assign(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	lhs: ast::ExprId,
	rhs: ast::ExprId,
	op_span: Span,
) -> Status<hir::ExprId> {
	if ctx
		.dialect
		.contains(qwc_target::DialectOption::DENY_MUTABLE_VARS)
	{
		ret_err!(
			sum,
			Message::error(
				MUTABLE_VARIABLES_NOT_ALLOWED_IN_DIALECT,
				Label::new_pos(op_span)
			)
		);
	}

	let lhs_hir = if let ast::ExprKind::Index { callee, args } = ctx.src.get(lhs).kind {
		let idx_ast = ctx.src.get(lhs);
		low_index(ctx, fctx, sum, idx_ast, callee, args, true)?
	} else {
		ExprLow::low(ctx, fctx, sum, lhs)?
	};
	let rhs_hir = ExprLow::low(ctx, fctx, sum, rhs)?;
	err_bypass!(ctx, it.pos, lhs_hir, rhs_hir);

	helper::verify_assignable(ctx, sum, lhs, lhs_hir, op_span)?;

	let lhs_ty = ctx.cre.get(lhs_hir).ety;
	let rhs_ty = ctx.cre.get(rhs_hir).ety;

	TypeMatch::matches(ctx, sum, lhs_ty, rhs_ty, op_span, None)?;

	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::Assign {
			lhs: lhs_hir,
			rhs: rhs_hir,
		},
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: ctx.prims.ty_unit,
	};

	Success(ctx.cre.push(this))
}


// Assign Op
#[allow(clippy::too_many_arguments)]
pub fn low_assign_op(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	op: ast::BinaryOp,
	lhs: ast::ExprId,
	rhs: ast::ExprId,
	op_span: Span,
) -> Status<hir::ExprId> {
	if ctx
		.dialect
		.contains(qwc_target::DialectOption::DENY_MUTABLE_VARS)
	{
		ret_err!(
			sum,
			Message::error(
				MUTABLE_VARIABLES_NOT_ALLOWED_IN_DIALECT,
				Label::new_pos(op_span)
			)
		);
	}

	let lhs_hir = if let ast::ExprKind::Index { callee, args } = ctx.src.get(lhs).kind {
		let idx_ast = ctx.src.get(lhs);
		low_index(ctx, fctx, sum, idx_ast, callee, args, true)?
	} else {
		ExprLow::low(ctx, fctx, sum, lhs)?
	};
	let rhs_hir = ExprLow::low(ctx, fctx, sum, rhs)?;
	err_bypass!(ctx, it.pos, lhs_hir, rhs_hir);

	helper::verify_assignable(ctx, sum, lhs, lhs_hir, op_span)?;

	// Op
	use ast::BinaryOp::*;

	let ex = match op {
		// Arithmetic
		Add | Sub | Mul | Div | Rem => low_assign_arithmetic(ctx, sum, it, op, lhs_hir, rhs_hir)?,

		// Bitwise & Shift
		BitAnd | BitOr | BitXor | Shl | Shr => low_assign_bit(ctx, sum, it, op, lhs_hir, rhs_hir)?,

		_ => todo!("{op:#?}"),
	};

	Success(ex)
}

fn low_assign_bit(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	op: ast::BinaryOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<hir::ExprId> {
	let lhs_ety = ctx.cre.get(lhs).ety;
	let rhs_ety = ctx.cre.get(rhs).ety;

	TypeMatch::matches(ctx, sum, lhs_ety, rhs_ety, it.pos, None)?;
	let res_ety = ctx.resolve_infer(lhs_ety);
	let lhs_ty = ctx.get(res_ety);

	if matches!(
		lhs_ty.kind,
		hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(..) | hir::TypeKind::InferInt(..)
	) || (matches!(lhs_ty.kind, hir::TypeKind::ItemFlag { .. })
		&& matches!(
			op,
			ast::BinaryOp::BitAnd | ast::BinaryOp::BitOr | ast::BinaryOp::BitXor
		)) {
		use ast::BinaryOp::*;
		let op = match op {
			BitAnd => hir::IntLogicOp::And,
			BitOr => hir::IntLogicOp::Or,
			BitXor => hir::IntLogicOp::Xor,
			Shl => hir::IntLogicOp::Shl,
			Shr => hir::IntLogicOp::Shr,
			_ => unreachable!(),
		};

		return hir::Expr {
			kind: hir::ExprKind::AssignIntLogic { op, lhs, rhs },
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: ctx.prims.ty_unit,
		}
		.push_ok(ctx.cre);
	}

	let found = ctx.type_name(sum, lhs_ety);
	ret_err!(
		sum,
		Message::error(
			EXPECTED_BUT_FOUND.args(&["integer", &found]),
			Label::new_pos(it.pos)
		)
	)
}

fn low_assign_arithmetic(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	op: ast::BinaryOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<hir::ExprId> {
	let lhs_ety = ctx.cre.get(lhs).ety;
	let rhs_ety = ctx.cre.get(rhs).ety;

	if let Some(res_ety) = try_unify_numeric(ctx, lhs_ety, rhs_ety, it.pos) {
		let res_kind = ctx.get(res_ety).kind;
		if matches!(
			res_kind,
			hir::TypeKind::ArchInt(..) | hir::TypeKind::Int(..) | hir::TypeKind::InferInt(..)
		) {
			use ast::BinaryOp::*;
			let op = match op {
				Add => hir::IntArithmeticOp::Add,
				Sub => hir::IntArithmeticOp::Sub,
				Mul => hir::IntArithmeticOp::Mul,
				Div => hir::IntArithmeticOp::Div,
				Rem => hir::IntArithmeticOp::Rem,
				_ => unreachable!(),
			};
			let flg = hir::IntArithmeticFlg::Overflow;

			return hir::Expr {
				kind: hir::ExprKind::AssignIntArithmetic { op, flg, lhs, rhs },
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: ctx.prims.ty_unit,
			}
			.push_ok(ctx.cre);
		}

		if matches!(res_kind, hir::TypeKind::Float(..) | hir::TypeKind::InferFloat(..)) {
			use ast::BinaryOp::*;
			let op = match op {
				Add => hir::FloatArithmeticOp::Add,
				Sub => hir::FloatArithmeticOp::Sub,
				Mul => hir::FloatArithmeticOp::Mul,
				Div => hir::FloatArithmeticOp::Div,
				Rem => hir::FloatArithmeticOp::Rem,
				_ => unreachable!(),
			};

			return hir::Expr {
				kind: hir::ExprKind::AssignFloatArithmetic { op, lhs, rhs },
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: ctx.prims.ty_unit,
			}
			.push_ok(ctx.cre);
		}
	}

	use ast::BinaryOp::*;
	let (op_trt, op_sid) = match op {
		Add => (
			ctx.lang_trait(sum, LangKey::TraitAddAssign, it.pos)?,
			ctx.sin.sid_add_assign(),
		),
		Sub => (
			ctx.lang_trait(sum, LangKey::TraitSubAssign, it.pos)?,
			ctx.sin.sid_sub_assign(),
		),
		Mul => (
			ctx.lang_trait(sum, LangKey::TraitMulAssign, it.pos)?,
			ctx.sin.sid_mul_assign(),
		),
		Div => (
			ctx.lang_trait(sum, LangKey::TraitDivAssign, it.pos)?,
			ctx.sin.sid_div_assign(),
		),
		Rem => (
			ctx.lang_trait(sum, LangKey::TraitRemAssign, it.pos)?,
			ctx.sin.sid_rem_assign(),
		),
		_ => unreachable!(),
	};

	// Find Impl
	let (op_fun, op_ret) =
		Infer::lookup_method_with_trait(ctx, sum, op_trt, lhs, rhs, op_sid, it.pos).map_err(|| {
			send_err!(
				sum,
				Message::error(
					X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
						"trait",
						&format!(
							"{}<{}>",
							ctx.type_name(sum, op_trt),
							ctx.type_name(sum, ctx.cre.get(rhs).ety)
						),
						&ctx.type_name(sum, ctx.cre.get(lhs).ety),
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

	let lhs_arg = match self_kind {
		Some(self_ty) if matches!(ctx.get(self_ty).kind, hir::TypeKind::Ref { ism: true, .. }) => {
			let ty = ctx.tin.ty_ref(ctx.cre, lhs_ety, true, None);
			hir::Expr {
				kind: hir::ExprKind::Ref(lhs, true),
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: ty,
			}
			.push(ctx.cre)
		}

		_ => lhs,
	};

	let args = ctx.cre.extra(&[lhs_arg, rhs]);

	let it = hir::Expr {
		kind: hir::ExprKind::Call {
			callee: op_fun,
			args,
		},
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: op_ret,
	}
	.push(ctx.cre);

	Success(it)
}


// Call & Index
pub fn low_index(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	callee: ast::ExprId,
	args: ast::ExprRng,
	want_mut: bool,
) -> Status<hir::ExprId> {
	let target = ExprLow::low(ctx, fctx, sum, callee)?;
	err_bypass!(ctx, it.pos, target);

	let mut arg_ids = Vec::with_capacity(args.count() as usize);
	for id in ctx.src.extra_get(args) {
		let lowered = ExprLow::low(ctx, fctx, sum, id)?;
		err_bypass!(ctx, it.pos, lowered);
		arg_ids.push(lowered);
	}

	if arg_ids.is_empty() {
		ret_err!(
			sum,
			Message::error(
				FUNCTION_TAKES_X_ARGUMENTS_BUT_X_WERE_SUPPLIED.args(&["1", "0"]),
				Label::new_pos(it.pos)
			)
		);
	}

	let target_ety = ctx.resolve_infer(ctx.cre.get(target).ety);
	let target_cat = ctx.cre.get(target).category;

	// Built-in Index<usize> / IndexMut<usize> fast-path for `[T; N]`, `&[T; N]`, `&mut [T; N]`, `&[T]`, `&mut [T]`
	if arg_ids.len() == 1 {
		let builtin = match ctx.get(target_ety).kind {
			hir::TypeKind::Array(elem_ty, _) => Some((elem_ty, target_cat)),
			hir::TypeKind::Ref { kind: inner, ism, .. } => match ctx.get(inner).kind {
				hir::TypeKind::Array(elem_ty, _) | hir::TypeKind::Slice(elem_ty) => Some((
					elem_ty,
					if ism {
						ExprCategory::LValueMut
					} else {
						ExprCategory::LValueImm
					},
				)),
				_ => None,
			},
			_ => None,
		};

		if let Some((elem_ty, cat)) = builtin {
			let idx_expr = arg_ids[0];
			TypeMatch::matches(
				ctx,
				sum,
				ctx.prims.ty_usize,
				ctx.cre.get(idx_expr).ety,
				ctx.cre.get(idx_expr).pos,
				None,
			)?;

			return hir::Expr {
				kind: hir::ExprKind::Index {
					target,
					index: idx_expr,
				},
				category: cat,
				pos: it.pos,
				ety: elem_ty,
			}
			.push_ok(ctx.cre);
		}
	}

	// User-defined `core::ops::Index<Idx>` / `core::ops::IndexMut<Idx>`
	let idx_expr = if arg_ids.len() == 1 {
		arg_ids[0]
	} else {
		let arg_tys: Vec<hir::TypeId> = arg_ids.iter().map(|&id| ctx.cre.get(id).ety).collect();
		let tuple_ty = hir::Type {
			kind: hir::TypeKind::Tuple(ctx.cre.extra(&arg_tys)),
			attr: hir::TypeAttr::empty(),
			layout: hir::Layout::STATIC,
		}
		.push(ctx.cre);
		hir::Expr {
			kind: hir::ExprKind::CombinatedInit {
				kind: tuple_ty,
				fields: ctx.cre.extra(&arg_ids),
			},
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: tuple_ty,
		}
		.push(ctx.cre)
	};

	let (lookup_target, self_arg) = match ctx.get(target_ety).kind {
		hir::TypeKind::Ref {
			kind: inner, ism, ..
		} => {
			if want_mut && !ism {
				ret_err!(
					sum,
					Message::error(CANNOT_ASSIGN_IMMUTABLE, Label::new_pos(it.pos))
				);
			}
			let deref_target = hir::Expr {
				kind: hir::ExprKind::Deref(target),
				category: if ism {
					ExprCategory::LValueMut
				} else {
					ExprCategory::LValueImm
				},
				pos: ctx.cre.get(target).pos,
				ety: inner,
			}
			.push(ctx.cre);
			(deref_target, target)
		}
		_ => {
			if want_mut {
				match target_cat {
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
			let self_ref_ty = ctx.tin.ty_ref(ctx.cre, target_ety, want_mut, None);
			let self_ref = hir::Expr {
				kind: hir::ExprKind::Ref(target, want_mut),
				category: ExprCategory::RValue,
				pos: ctx.cre.get(target).pos,
				ety: self_ref_ty,
			}
			.push(ctx.cre);
			(target, self_ref)
		}
	};

	let (op_trt, op_sid) = if want_mut {
		(
			ctx.lang_trait(sum, LangKey::TraitIndexMut, it.pos)?,
			ctx.sin.sid_index_mut(),
		)
	} else {
		(
			ctx.lang_trait(sum, LangKey::TraitIndex, it.pos)?,
			ctx.sin.sid_index(),
		)
	};

	let (op_fun, op_ret) =
		Infer::lookup_method_with_trait(ctx, sum, op_trt, lookup_target, idx_expr, op_sid, it.pos)
			.map_err(|| {
				send_err!(
					sum,
					Message::error(
						X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
							"trait",
							&format!(
								"{}<{}>",
								ctx.type_name(sum, op_trt),
								ctx.type_name(sum, ctx.cre.get(idx_expr).ety)
							),
							&ctx.type_name(sum, ctx.cre.get(lookup_target).ety),
						]),
						Label::new_pos(it.pos)
					)
				)
			})?;

	let call_args = ctx.cre.extra(&[self_arg, idx_expr]);
	let call_expr = hir::Expr {
		kind: hir::ExprKind::Call {
			callee: op_fun,
			args: call_args,
		},
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: op_ret,
	}
	.push(ctx.cre);

	// Unwrap `&Output` / `&mut Output` returned by `index` / `index_mut`
	let (out_ty, out_cat) = match ctx.get(op_ret).kind {
		hir::TypeKind::Ref { kind, ism, .. } => (
			kind,
			if ism {
				ExprCategory::LValueMut
			} else {
				ExprCategory::LValueImm
			},
		),
		_ => (op_ret, ExprCategory::RValue),
	};

	if matches!(ctx.get(op_ret).kind, hir::TypeKind::Ref { .. }) {
		hir::Expr {
			kind: hir::ExprKind::Deref(call_expr),
			category: out_cat,
			pos: it.pos,
			ety: out_ty,
		}
		.push_ok(ctx.cre)
	} else {
		Success(call_expr)
	}
}

pub fn low_call(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	callee: ast::ExprId,
	args: ast::ExprRng,
) -> Status<hir::ExprId> {
	let mut callee = ExprLow::low(ctx, fctx, sum, callee)?;

	// Built-in methods on `&[T]` / `&mut [T]`, `&str`, and numeric primitives
	if let hir::ExprKind::BoundBuiltinMethod {
		this,
		method,
		ret_ty,
	} = ctx.cre.get(callee).kind
	{
		err_bypass!(ctx, it.pos, this);

		let expected_argc: usize = match method {
			hir::BuiltinMethod::FatLen
			| hir::BuiltinMethod::FatPtr
			| hir::BuiltinMethod::FatMutPtr
			| hir::BuiltinMethod::StrAsBytes
			| hir::BuiltinMethod::FloatAbs
			| hir::BuiltinMethod::FloatSqrt
			| hir::BuiltinMethod::IntAbs => 0,

			hir::BuiltinMethod::FloatMin
			| hir::BuiltinMethod::FloatMax
			| hir::BuiltinMethod::IntMin
			| hir::BuiltinMethod::IntMax => 1,

			hir::BuiltinMethod::FloatClamp | hir::BuiltinMethod::IntClamp => 2,
		};

		let mut user_args = Vec::with_capacity(args.count() as usize);
		for id in ctx.src.extra_get(args) {
			let id = ExprLow::low(ctx, fctx, sum, id)?;
			err_bypass!(ctx, it.pos, id);
			user_args.push(id);
		}

		if user_args.len() != expected_argc {
			ret_err!(
				sum,
				Message::error(
					FUNCTION_TAKES_X_ARGUMENTS_BUT_X_WERE_SUPPLIED
						.args(&[&expected_argc.to_string(), &user_args.len().to_string()]),
					Label::new_pos(it.pos)
				)
			);
		}

		if matches!(
			method,
			hir::BuiltinMethod::FatPtr | hir::BuiltinMethod::FatMutPtr
		) && ctx.cmap.unsafe_level == 0
		{
			ret_err!(
				sum,
				Message::error(REQUIRES_UNSAFE_BLOCK, Label::new_pos(it.pos))
			);
		}

		for &arg in &user_args {
			TypeMatch::matches(
				ctx,
				sum,
				ret_ty,
				ctx.cre.get(arg).ety,
				ctx.cre.get(arg).pos,
				None,
			)?;
		}

		let kind = match method {
			hir::BuiltinMethod::FatLen => hir::ExprKind::FatPtrLen(this),
			hir::BuiltinMethod::FatPtr | hir::BuiltinMethod::FatMutPtr => hir::ExprKind::FatPtrData(this),
			hir::BuiltinMethod::StrAsBytes => hir::ExprKind::StrAsBytes(this),
			hir::BuiltinMethod::FloatAbs => hir::ExprKind::FloatAbs(this),
			hir::BuiltinMethod::FloatSqrt => hir::ExprKind::FloatSqrt(this),
			hir::BuiltinMethod::FloatMin => hir::ExprKind::FloatMin(this, user_args[0]),
			hir::BuiltinMethod::FloatMax => hir::ExprKind::FloatMax(this, user_args[0]),
			hir::BuiltinMethod::FloatClamp => {
				let clamped_lo = hir::Expr {
					kind: hir::ExprKind::FloatMax(this, user_args[0]),
					category: ExprCategory::RValue,
					pos: it.pos,
					ety: ret_ty,
				}
				.push(ctx.cre);
				hir::ExprKind::FloatMin(clamped_lo, user_args[1])
			}
			hir::BuiltinMethod::IntAbs => hir::ExprKind::IntAbs(this),
			hir::BuiltinMethod::IntMin => hir::ExprKind::IntMin(this, user_args[0]),
			hir::BuiltinMethod::IntMax => hir::ExprKind::IntMax(this, user_args[0]),
			hir::BuiltinMethod::IntClamp => {
				let clamped_lo = hir::Expr {
					kind: hir::ExprKind::IntMax(this, user_args[0]),
					category: ExprCategory::RValue,
					pos: it.pos,
					ety: ret_ty,
				}
				.push(ctx.cre);
				hir::ExprKind::IntMin(clamped_lo, user_args[1])
			}
		};

		return hir::Expr {
			kind,
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: ret_ty,
		}
		.push_ok(ctx.cre);
	}

	// Built-in static method: `unsafe { &[T]::from_raw(ptr, len) }`
	if let hir::ExprKind::BoundBuiltinStatic {
		ret_ty,
		elem_ty,
		ism,
	} = ctx.cre.get(callee).kind
	{
		if ctx.cmap.unsafe_level == 0 {
			ret_err!(
				sum,
				Message::error(REQUIRES_UNSAFE_BLOCK, Label::new_pos(it.pos))
			);
		}

		let mut user_args = Vec::with_capacity(args.count() as usize);
		for id in ctx.src.extra_get(args) {
			let id = ExprLow::low(ctx, fctx, sum, id)?;
			err_bypass!(ctx, it.pos, id);
			user_args.push(id);
		}

		if user_args.len() != 2 {
			ret_err!(
				sum,
				Message::error(
					FUNCTION_TAKES_X_ARGUMENTS_BUT_X_WERE_SUPPLIED.args(&["2", &user_args.len().to_string()]),
					Label::new_pos(it.pos)
				)
			);
		}

		let expected_ptr_ty = ctx.tin.ty_ptr(ctx.cre, elem_ty, ism, None);
		let ptr_arg = user_args[0];
		let len_arg = user_args[1];
		TypeMatch::matches(
			ctx,
			sum,
			expected_ptr_ty,
			ctx.cre.get(ptr_arg).ety,
			ctx.cre.get(ptr_arg).pos,
			None,
		)?;
		TypeMatch::matches(
			ctx,
			sum,
			ctx.prims.ty_usize,
			ctx.cre.get(len_arg).ety,
			ctx.cre.get(len_arg).pos,
			None,
		)?;

		return hir::Expr {
			kind: hir::ExprKind::SliceFromRaw {
				ptr: ptr_arg,
				len: len_arg,
			},
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: ret_ty,
		}
		.push_ok(ctx.cre);
	}

	// Dynamic dispatch on `&Iface` / `&mut Iface`
	if let hir::ExprKind::BoundIfaceMethod {
		this,
		iface_ty,
		method_idx,
		fn_ty,
	} = ctx.cre.get(callee).kind
	{
		err_bypass!(ctx, it.pos, this);

		let mut user_args = Vec::with_capacity(args.count() as usize);
		for id in ctx.src.extra_get(args) {
			let id = ExprLow::low(ctx, fctx, sum, id)?;
			err_bypass!(ctx, it.pos, id);
			user_args.push(id);
		}

		let hir::TypeKind::Fun {
			self_kind,
			args: param_rng,
			ret: ret_ty,
		} = ctx.get(fn_ty).kind
		else {
			unreachable!()
		};

		// Check `&mut self` mutability requirement
		if let Some(sk) = self_kind
			&& let hir::TypeKind::Ref { ism: need_mut, .. } = ctx.get(sk).kind
			&& let hir::TypeKind::Ref { ism: have_mut, .. } = ctx.get(ctx.cre.get(this).ety).kind
			&& need_mut
			&& !have_mut
		{
			ret_err!(
				sum,
				Message::error(
					MISMATCHED_TYPES.args(&[
						&format!("&mut {}", ctx.type_name(sum, iface_ty)),
						&ctx.type_name(sum, ctx.cre.get(this).ety),
					]),
					Label::new_pos(ctx.cre.get(this).pos)
				)
			);
		}

		let expected_params: Vec<hir::TypeId> = {
			let krate = ctx.get_krate(fn_ty.cid());
			krate
				.extra_get(param_rng)
				.map(|pid| {
					let hir::Thing::NamedType(_, pty) = *krate.get(pid) else {
						unreachable!()
					};
					pty
				})
				.collect()
		};

		if user_args.len() != expected_params.len() {
			ret_err!(
				sum,
				Message::error(
					FUNCTION_TAKES_X_ARGUMENTS_BUT_X_WERE_SUPPLIED.args(&[
						&expected_params.len().to_string(),
						&user_args.len().to_string(),
					]),
					Label::new_pos(it.pos)
				)
			);
		}

		for (&arg_id, &param_ty) in user_args.iter().zip(expected_params.iter()) {
			let arg_ty = ctx.cre.get(arg_id).ety;
			let arg_pos = ctx.cre.get(arg_id).pos;
			TypeMatch::matches(ctx, sum, param_ty, arg_ty, arg_pos, None)?;
		}

		let args_rng = ctx.cre.extra(&user_args);
		return hir::Expr {
			kind: hir::ExprKind::IfaceCall {
				this,
				iface_ty,
				method_idx,
				fn_ty,
				args: args_rng,
			},
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: ret_ty,
		}
		.push_ok(ctx.cre);
	}

	let mut this = if let hir::ExprKind::BoundSelfMethod {
		callee: my_callee,
		this,
	} = ctx.cre.get(callee).kind
	{
		callee = my_callee;
		Some(this)
	} else {
		None
	};

	err_bypass!(ctx, it.pos, callee);

	if let Some(this) = this {
		err_bypass!(ctx, it.pos, this);
	}

	let mut user_args = Vec::with_capacity(args.count() as usize);
	for id in ctx.src.extra_get(args) {
		let id = ExprLow::low(ctx, fctx, sum, id)?;
		err_bypass!(ctx, it.pos, id);
		user_args.push(id);
	}

	// Target Function Selection via Infer
	if let Some(this) = this {
		callee = Infer::resolve_method(ctx, sum, this, callee, &user_args, it.pos)?;
	} else {
		callee = Infer::resolve_static_method(ctx, sum, callee, &user_args, it.pos)?;
	}

	let callee_ety = ctx.cre.get(callee).ety;

	let hir::TypeKind::Fun {
		self_kind,
		args: trait_args,
		ret: trait_ret,
	} = ctx.get(callee_ety).kind
	else {
		ret_err!(
			sum,
			Message::error(
				X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
					"trait",
					"core::ops::Call",
					&ctx.type_name(sum, callee_ety)
				]),
				Label::new_pos(it.pos)
			)
		)
	};


	// Self Check
	let explicit_self = match (self_kind, this) {
		(None, None) => false,

		// Member Called
		(Some(kind), Some(mut this_expr)) => {
			let this_ty = ctx.cre.get(this_expr).ety;
			let this_pos = ctx.cre.get(this_expr).pos;

			if let hir::TypeKind::Ref {
				kind: expected_inner,
				ism: need_mut,
				..
			} = ctx.get(kind).kind
			{
				match ctx.get(this_ty).kind {
					hir::TypeKind::Ref {
						kind: have_inner,
						ism: have_mut,
						..
					} => {
						if need_mut && !have_mut {
							ret_err!(
								sum,
								Message::error(
									MISMATCHED_TYPES
										.args(&[&ctx.type_name(sum, kind), &ctx.type_name(sum, this_ty),]),
									Label::new_pos(this_pos)
								)
							);
						}
						TypeMatch::matches(ctx, sum, expected_inner, have_inner, this_pos, None)?;
					}
					_ => {
						TypeMatch::matches(ctx, sum, expected_inner, this_ty, this_pos, None)?;
						if need_mut && ctx.cre.get(this_expr).category != ExprCategory::LValueMut {
							ret_err!(
								sum,
								Message::error(CANNOT_ASSIGN_IMMUTABLE, Label::new_pos(this_pos))
							);
						}
						this_expr = hir::Expr {
							kind: hir::ExprKind::Ref(this_expr, need_mut),
							category: ExprCategory::RValue,
							pos: this_pos,
							ety: kind,
						}
						.push(ctx.cre);
					}
				}
			} else {
				TypeMatch::matches(ctx, sum, kind, this_ty, this_pos, None)?;
			}
			this = Some(this_expr);
			false
		}

		// Non Member
		(None, Some(..)) => {
			let fn_name = if let hir::ExprKind::GlobalRef(item) = ctx.cre.get(callee).kind {
				ctx.poit(item).to_string()
			} else {
				panic!()
			};
			ret_err!(
				sum,
				Message::error(
					USE_ASSOCIATED_FUNCTION_SYNTAX_INSTEAD.args(&[&fn_name]),
					Label::new_pos(it.pos)
				)
			);
		}

		(Some(..), None) => true,
	};

	let args_hir = {
		let mut vec = vec![];

		if let Some(this) = this {
			vec.push(this);
		}

		vec.extend(&user_args);

		ctx.cre.extra(&vec)
	};


	let args_ct = user_args.len() as u32;

	let trait_ct = if explicit_self {
		trait_args.count() + 1
	} else {
		trait_args.count()
	};


	if args_ct != trait_ct {
		let extra1 = if trait_ct > args_ct {
			Some(X_ARGUMENTS_ARE_MISSING.args(&[&(trait_ct - args_ct).to_string()]))
		} else {
			None
		};

		ret_err!(
			sum,
			Message::error(
				FUNCTION_TAKES_X_ARGUMENTS_BUT_X_WERE_SUPPLIED
					.args(&[&trait_ct.to_string(), &args_ct.to_string(),]),
				Label::new_pos(it.pos)
			) + extra1
		)
	}

	if explicit_self {
		let self_arg = user_args[0];
		let self_ty = ctx.cre.get(self_arg).ety;
		TypeMatch::matches(
			ctx,
			sum,
			self_kind.unwrap(),
			self_ty,
			ctx.cre.get(self_arg).pos,
			None,
		)?;

		for (&supp_hir, trt) in izip!(&user_args[1..], ctx.extra_get(trait_args)) {
			let hir::Thing::NamedType(_, trt_ty) = *ctx.get(trt) else {
				unreachable!()
			};

			let supp_ty = ctx.cre.get(supp_hir).ety;

			TypeMatch::matches(ctx, sum, trt_ty, supp_ty, ctx.cre.get(supp_hir).pos, None)?;
		}
	} else {
		for (&supp_hir, trt) in izip!(&user_args, ctx.extra_get(trait_args)) {
			let hir::Thing::NamedType(_, trt_ty) = *ctx.get(trt) else {
				unreachable!()
			};

			let supp_ty = ctx.cre.get(supp_hir).ety;

			TypeMatch::matches(ctx, sum, trt_ty, supp_ty, ctx.cre.get(supp_hir).pos, None)?;
		}
	}


	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::Call {
			callee,
			args: args_hir,
		},
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: trait_ret,
	};

	Success(ctx.cre.push(this))
}


// Field Create
pub fn low_field_create(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	lhs: ast::ExprId,
	fields: ast::ThingRng,
	brace_span: Span,
) -> Status<hir::ExprId> {
	let lhs = ExprLow::low(ctx, fctx, sum, lhs)?;

	let hir::ExprKind::TypeOf { kind } = ctx.cre.get(lhs).kind else {
		ret_err!(
			sum,
			Message::error(
				ONLY_TYPES_CAN_BE_INITIALIZED_IN_THIS_WAY,
				Label::new_pos(brace_span)
			)
		)
	};

	if matches!(ctx.get(kind).kind, hir::TypeKind::GenericRaw { .. }) {
		ret_err!(
			sum,
			Message::error(
				CANNOT_USE_GENERIC_WITHOUT_SPECIALIZATION,
				Label::new_pos(brace_span)
			)
		);
	}


	// Get Keys
	let (keys, sort) = {
		let fields = match ctx.get(kind).kind {
			hir::TypeKind::Struct(fields) | hir::TypeKind::ItemStruct { fields, .. } => fields,
			_ => ret_err!(
				sum,
				Message::error(
					ONLY_TYPES_CAN_BE_INITIALIZED_IN_THIS_WAY,
					Label::new_pos(brace_span)
				)
			),
		};
		let krate = ctx.get_krate(kind.cid());

		let mut keys = FxHashMap::default();
		let mut sort = vec![];

		for id in krate.extra_get(fields) {
			let hir::Thing::NamedType(name, kind) = *krate.get(id) else {
				unreachable!()
			};

			keys.insert(name, kind);
			sort.push(name);
		}

		(keys, sort)
	};


	// Gived Keys
	let gived_keys = {
		let mut gived_keys = FxHashMap::default();

		for id in ctx.src.extra_get(fields) {
			let ast::ThingKind::NamedExpr(name, expr) = ctx.src.get(id).kind else {
				unreachable!()
			};

			let expr = ExprLow::low(ctx, fctx, sum, expr)?;
			let expr_ty = ctx.cre.get(expr).ety;

			if let Some(&kind) = keys.get(&name.sid()) {
				if kind != expr_ty {
					TypeMatch::matches(ctx, sum, kind, expr_ty, ctx.cre.get(expr).pos, None)?;
				}
			} else {
				ret_err!(
					sum,
					Message::error(
						HAS_NO_FIELD_NAMED_X.args(&[name.str(ctx.far)]),
						Label::new_pos(name)
					)
				)
			}


			use std::collections::hash_map::Entry::*;
			match gived_keys.entry(name.sid()) {
				Vacant(entry) => {
					entry.insert((<Ident as Into<Span>>::into(name), expr));
				}

				Occupied(entry) => {
					ret_err!(
						sum,
						Message::error(
							FIELD_X_SPECIFIED_MORE_THAN_ONCE.args(&[name.str(ctx.far)]),
							Label::new_pos(name)
						) + Label::new(entry.get().0, FIRST_DEFINITION_HERE)
					)
				}
			}
		}

		gived_keys
	};


	// Missing Keys
	{
		let missing_keys: Vec<Sid> = keys
			.keys()
			.filter(|&k| !gived_keys.contains_key(k))
			.copied()
			.collect();

		if !missing_keys.is_empty() {
			let mut emsg = String::new();

			for sid in missing_keys {
				emsg += &format!("`{}` ", ctx.sin.str(sid));
			}
			emsg.pop();

			ret_err!(
				sum,
				Message::error(
					MISSING_FIELDS_X_ININITIALIZER.args(&[&emsg]),
					Label::new_pos(brace_span)
				)
			)
		}
	};


	// Resort
	let sorted: Vec<hir::ExprId> = sort
		.iter()
		.map(|sid| gived_keys.get(sid).unwrap().1)
		.collect();

	let fields = ctx.cre.extra(&sorted);


	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::CombinatedInit { kind, fields },
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: kind,
	};

	Success(ctx.cre.push(this))
}


// Member
pub fn low_member(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	rng: ast::ExprRng,
) -> Status<hir::ExprId> {
	let ids = ctx.src.extra_get(rng).collect_vec();
	let mut current_id = ExprLow::low(ctx, fctx, sum, ids[0])?;

	for &id in &ids[1..] {
		err_bypass!(ctx, it.pos, current_id);

		let ast::ExprKind::Nick(ident) = ctx.src.get(id).kind else {
			ret_err!(
				sum,
				Message::error(EXPECTED_IDENTIFIER, Label::new_pos(ctx.src.get(id).pos))
			);
		};


		// Basic Search (fields auto-deref)
		let mut field_base = current_id;
		while let hir::TypeKind::Ref { kind, ism, .. } = ctx.get(ctx.cre.get(field_base).ety).kind {
			field_base = hir::Expr {
				kind: hir::ExprKind::Deref(field_base),
				category: ExprCategory::lvalue(ism),
				pos: ctx.cre.get(field_base).pos,
				ety: kind,
			}
			.push(ctx.cre);
		}

		let bsearch = match ctx.get(ctx.cre.get(field_base).ety).kind {
			hir::TypeKind::Struct(fields) | hir::TypeKind::ItemStruct { fields, .. } => {
				Some(low_member_struct(ctx, it, field_base, ident, fields)?)
			}

			_ => None,
		}
		.flatten();

		if let Some(chain) = bsearch {
			current_id = chain;
			continue;
		}


		// Impl Search
		let isearch = Infer::lookup_method(ctx, sum, current_id, ident.sid());

		if let Success(chain) = isearch {
			current_id = chain;
			continue;
		}


		ret_err!(
			sum,
			Message::error(
				HAS_NO_FIELD_NAMED_X.args(&[ident.str(ctx.far)]),
				Label::new_pos(ident)
			)
		);
	}

	Success(current_id)
}

pub fn low_member_struct(
	ctx: &mut Ctx,
	it: &ast::Expr,
	chain: hir::ExprId,
	ident: Ident,
	fields: hir::ThingRng,
) -> Status<Option<hir::ExprId>> {
	let krate = ctx.get_krate(ctx.cre.get(chain).ety.cid());

	let mut found = None;

	for (idx, id) in krate.extra_get(fields).enumerate() {
		let hir::Thing::NamedType(name, fty) = *krate.get(id) else {
			unreachable!()
		};
		if name == ident.sid() {
			found = Some((idx as u32, fty));
			break;
		}
	}

	let Some(found) = found else {
		return Success(None);
	};

	let current = ctx.cre.get(chain);


	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::Field {
			target: chain,
			idx: found.0,
		},
		category: current.category,
		pos: it.pos,
		ety: found.1,
	};

	Success(Some(ctx.cre.push(this)))
}
