// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{
	Status::{self, Success},
	Summary,
};
use qwc_hir as hir;
use qwc_lir::{self as lir, Value};

use crate::{Ctx, ExprLow, FunBuilder, TypeLow, ExprEmit};


pub fn low_int_arithmetic(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	op: hir::IntArithmeticOp,
	flg: hir::IntArithmeticFlg,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<Value> {
	let kind = TypeLow::low(ctx, sum, (ctx.src.get(lhs) as &hir::Expr).ety)?;
	let lhs = ExprLow::low(ctx, sum, bbld, lhs)?.unwrap();
	let rhs = ExprLow::low(ctx, sum, bbld, rhs)?.unwrap();
	let kind_ty = match ctx.cre.get(kind).kind {
		lir::TypeKind::Vector(elem, _) => ctx.cre.get(elem),
		_ => ctx.cre.get(kind),
	};


	let op = match op {
		hir::IntArithmeticOp::Add => lir::IntArithmeticOp::Add,
		hir::IntArithmeticOp::Sub => lir::IntArithmeticOp::Sub,
		hir::IntArithmeticOp::Mul => lir::IntArithmeticOp::Mul,
		hir::IntArithmeticOp::Div => lir::IntArithmeticOp::Div,
		hir::IntArithmeticOp::Rem => lir::IntArithmeticOp::Rem,
	};

	let flg = match flg {
		hir::IntArithmeticFlg::Overflow => lir::IntArithmeticFlg::Overflow,
		hir::IntArithmeticFlg::Checked => lir::IntArithmeticFlg::Checked,
		hir::IntArithmeticFlg::Saturating => lir::IntArithmeticFlg::Saturating,
	};

	let flg2 = match kind_ty.kind {
		lir::TypeKind::Int(_, true) => lir::IntArithmeticFlg2::Signed,
		lir::TypeKind::Int(_, false) => lir::IntArithmeticFlg2::Unsigned,

		_ => unreachable!(),
	};


	// Post
	let this = lir::Expr::IntArithmetic {
		op,
		flg,
		flg2,
		kind,
		lhs,
		rhs,
	}
	.emit(bbld)
	.unwrap();

	Success(this.into())
}

pub fn low_int_arithmetic_op(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	op: hir::IntArithmeticOp,
	flg: hir::IntArithmeticFlg,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<()> {
	let volatile = ExprLow::is_volatile(ctx, lhs);
	let target = ExprLow::low_lval(ctx, sum, bbld, lhs)?;
	let kind = TypeLow::low(ctx, sum, (ctx.src.get(lhs) as &hir::Expr).ety)?;
	let rhs = ExprLow::low(ctx, sum, bbld, rhs)?.unwrap();
	let kind_ty: &lir::Type = ctx.cre.get(kind);

	let op = match op {
		hir::IntArithmeticOp::Add => lir::IntArithmeticOp::Add,
		hir::IntArithmeticOp::Sub => lir::IntArithmeticOp::Sub,
		hir::IntArithmeticOp::Mul => lir::IntArithmeticOp::Mul,
		hir::IntArithmeticOp::Div => lir::IntArithmeticOp::Div,
		hir::IntArithmeticOp::Rem => lir::IntArithmeticOp::Rem,
	};

	assert_eq!(flg, hir::IntArithmeticFlg::Overflow);
	let flg = lir::IntArithmeticFlg::Overflow;

	let flg2 = match kind_ty.kind {
		lir::TypeKind::Int(_, true) => lir::IntArithmeticFlg2::Signed,
		lir::TypeKind::Int(_, false) => lir::IntArithmeticFlg2::Unsigned,

		_ => unreachable!(),
	};


	// Post
	let lhs = bbld.build_load_as(target, kind, volatile);

	let value = lir::Expr::IntArithmetic {
		op,
		flg,
		flg2,
		kind,
		lhs,
		rhs,
	}
	.emit(bbld)
	.unwrap()
	.into();

	bbld.build_store_as(target, kind, value, volatile);

	Success(())
}


pub fn low_int_condition(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	op: hir::IntConditionOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<Value> {
	let kind = TypeLow::low(ctx, sum, (ctx.src.get(lhs) as &hir::Expr).ety)?;
	let lhs = ExprLow::low(ctx, sum, bbld, lhs)?.unwrap();
	let rhs = ExprLow::low(ctx, sum, bbld, rhs)?.unwrap();
	let kind_ty: &lir::Type = ctx.cre.get(kind);

	let op = match op {
		hir::IntConditionOp::GtEq => lir::IntConditionOp::GtEq,
		hir::IntConditionOp::LtEq => lir::IntConditionOp::LtEq,
		hir::IntConditionOp::Gt => lir::IntConditionOp::Gt,
		hir::IntConditionOp::Lt => lir::IntConditionOp::Lt,
		hir::IntConditionOp::Eq => lir::IntConditionOp::Eq,
		hir::IntConditionOp::Ne => lir::IntConditionOp::Ne,
	};

	let flg2 = match kind_ty.kind {
		lir::TypeKind::Int(_, true) => lir::IntConditionFlg2::Signed,
		lir::TypeKind::Int(_, false) | lir::TypeKind::Ptr { .. } => lir::IntConditionFlg2::Unsigned,

		_ => unreachable!(),
	};


	// Post
	let this = lir::Expr::IntCondition {
		op,
		flg2,
		kind,
		lhs,
		rhs,
	}
	.emit(bbld)
	.unwrap();

	Success(this.into())
}


pub fn low_int_neg(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	val: hir::ExprId,
) -> Status<Value> {
	let kind = TypeLow::low(ctx, sum, (ctx.src.get(val) as &hir::Expr).ety)?;
	let val = ExprLow::low(ctx, sum, bbld, val)?.unwrap();

	if let Value::Const(c) = val {
		let folded = c
			.as_int()
			.map(|(bits, v)| lir::Const::int(bits, v.wrapping_neg()));
		if let Some(fc) = folded {
			return Success(fc.into());
		}
	}

	let this = lir::Expr::IntUnary {
		op: lir::IntUnaryOp::Neg,
		kind,
		val,
	}
	.emit(bbld)
	.unwrap();

	Success(this.into())
}

pub fn low_int_not(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	val: hir::ExprId,
) -> Status<Value> {
	let kind = TypeLow::low(ctx, sum, (ctx.src.get(val) as &hir::Expr).ety)?;
	let val = ExprLow::low(ctx, sum, bbld, val)?.unwrap();

	let this = lir::Expr::IntUnary {
		op: lir::IntUnaryOp::Not,
		kind,
		val,
	}
	.emit(bbld)
	.unwrap();

	Success(this.into())
}

pub fn low_int_swap_bytes(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	val: hir::ExprId,
) -> Status<Value> {
	let kind = TypeLow::low(ctx, sum, (ctx.src.get(val) as &hir::Expr).ety)?;
	let val = ExprLow::low(ctx, sum, bbld, val)?.unwrap();

	let this = lir::Expr::IntUnary {
		op: lir::IntUnaryOp::SwapBytes,
		kind,
		val,
	}
	.emit(bbld)
	.unwrap();

	Success(this.into())
}

pub fn low_int_logic(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	op: hir::IntLogicOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<Value> {
	let kind = TypeLow::low(ctx, sum, (ctx.src.get(lhs) as &hir::Expr).ety)?;
	let lhs = ExprLow::low(ctx, sum, bbld, lhs)?.unwrap();
	let rhs = ExprLow::low(ctx, sum, bbld, rhs)?.unwrap();

	let op = match op {
		hir::IntLogicOp::And => lir::IntLogicOp::And,
		hir::IntLogicOp::Or => lir::IntLogicOp::Or,
		hir::IntLogicOp::Xor => lir::IntLogicOp::Xor,
		hir::IntLogicOp::Shl => lir::IntLogicOp::Shl,
		hir::IntLogicOp::Shr => lir::IntLogicOp::Shr,
	};

	let this = lir::Expr::IntLogic { op, kind, lhs, rhs }
		.emit(bbld)
		.unwrap();

	Success(this.into())
}

pub fn low_assign_int_logic(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	op: hir::IntLogicOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<()> {
	let kind = TypeLow::low(ctx, sum, (ctx.src.get(lhs) as &hir::Expr).ety)?;
	let volatile = ExprLow::is_volatile(ctx, lhs);
	let target = ExprLow::low_lval(ctx, sum, bbld, lhs)?;
	let lhs_val = bbld.build_load_as(target, kind, volatile);
	let rhs_val = ExprLow::low(ctx, sum, bbld, rhs)?.unwrap();

	let op = match op {
		hir::IntLogicOp::And => lir::IntLogicOp::And,
		hir::IntLogicOp::Or => lir::IntLogicOp::Or,
		hir::IntLogicOp::Xor => lir::IntLogicOp::Xor,
		hir::IntLogicOp::Shl => lir::IntLogicOp::Shl,
		hir::IntLogicOp::Shr => lir::IntLogicOp::Shr,
	};

	let res = lir::Expr::IntLogic {
		op,
		kind,
		lhs: lhs_val,
		rhs: rhs_val,
	}
	.emit(bbld)
	.unwrap();

	bbld.build_store_as(target, kind, res.into(), volatile);
	Success(())
}

pub fn low_int_abs(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	val: hir::ExprId,
) -> Status<Value> {
	let hir_ty = (ctx.src.get(val) as &hir::Expr).ety;
	let kind = TypeLow::low(ctx, sum, hir_ty)?;
	let val = ExprLow::low(ctx, sum, bbld, val)?.unwrap();

	let zero = match ctx.cre.get(kind).kind {
		lir::TypeKind::Int(bits, _) => Value::Const(lir::Const::int(bits.get() as u16, 0)),
		_ => Value::Const(lir::Const::int(32, 0)),
	};

	let is_neg = lir::Expr::IntCondition {
		op: lir::IntConditionOp::Lt,
		flg2: lir::IntConditionFlg2::Signed,
		kind,
		lhs: val,
		rhs: zero,
	}
	.emit(bbld)
	.unwrap()
	.into();

	let neg = lir::Expr::IntUnary {
		op: lir::IntUnaryOp::Neg,
		kind,
		val,
	}
	.emit(bbld)
	.unwrap()
	.into();

	let res = lir::Expr::Select {
		cond: is_neg,
		then_val: neg,
		else_val: val,
		kind,
	}
	.emit(bbld)
	.unwrap();

	Success(res.into())
}

pub fn low_int_minmax(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	is_min: bool,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<Value> {
	let hir_ty = (ctx.src.get(lhs) as &hir::Expr).ety;
	let kind = TypeLow::low(ctx, sum, hir_ty)?;
	let lhs_val = ExprLow::low(ctx, sum, bbld, lhs)?.unwrap();
	let rhs_val = ExprLow::low(ctx, sum, bbld, rhs)?.unwrap();

	let flg2 = match ctx.cre.get(kind).kind {
		lir::TypeKind::Int(_, true) => lir::IntConditionFlg2::Signed,
		_ => lir::IntConditionFlg2::Unsigned,
	};

	let cond = lir::Expr::IntCondition {
		op: if is_min {
			lir::IntConditionOp::Lt
		} else {
			lir::IntConditionOp::Gt
		},
		flg2,
		kind,
		lhs: lhs_val,
		rhs: rhs_val,
	}
	.emit(bbld)
	.unwrap()
	.into();

	let res = lir::Expr::Select {
		cond,
		then_val: lhs_val,
		else_val: rhs_val,
		kind,
	}
	.emit(bbld)
	.unwrap();

	Success(res.into())
}
