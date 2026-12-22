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
use qwc_lir::{self as mir, Value};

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
		mir::TypeKind::Vector(elem, _) => ctx.cre.get(elem),
		_ => ctx.cre.get(kind),
	};


	let op = match op {
		hir::IntArithmeticOp::Add => mir::IntArithmeticOp::Add,
		hir::IntArithmeticOp::Sub => mir::IntArithmeticOp::Sub,
		hir::IntArithmeticOp::Mul => mir::IntArithmeticOp::Mul,
		hir::IntArithmeticOp::Div => mir::IntArithmeticOp::Div,
		hir::IntArithmeticOp::Rem => mir::IntArithmeticOp::Rem,
	};

	let flg = match flg {
		hir::IntArithmeticFlg::Overflow => mir::IntArithmeticFlg::Overflow,
		hir::IntArithmeticFlg::Checked => mir::IntArithmeticFlg::Checked,
		hir::IntArithmeticFlg::Saturating => mir::IntArithmeticFlg::Saturating,
	};

	let flg2 = match kind_ty.kind {
		mir::TypeKind::Int(_, true) => mir::IntArithmeticFlg2::Signed,
		mir::TypeKind::Int(_, false) => mir::IntArithmeticFlg2::Unsigned,

		_ => unreachable!(),
	};


	// Post
	let this = mir::Expr::IntArithmetic {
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
	let kind_ty: &mir::Type = ctx.cre.get(kind);

	let op = match op {
		hir::IntArithmeticOp::Add => mir::IntArithmeticOp::Add,
		hir::IntArithmeticOp::Sub => mir::IntArithmeticOp::Sub,
		hir::IntArithmeticOp::Mul => mir::IntArithmeticOp::Mul,
		hir::IntArithmeticOp::Div => mir::IntArithmeticOp::Div,
		hir::IntArithmeticOp::Rem => mir::IntArithmeticOp::Rem,
	};

	assert_eq!(flg, hir::IntArithmeticFlg::Overflow);
	let flg = mir::IntArithmeticFlg::Overflow;

	let flg2 = match kind_ty.kind {
		mir::TypeKind::Int(_, true) => mir::IntArithmeticFlg2::Signed,
		mir::TypeKind::Int(_, false) => mir::IntArithmeticFlg2::Unsigned,

		_ => unreachable!(),
	};


	// Post
	let lhs = bbld.build_load_as(target, kind, volatile);

	let value = mir::Expr::IntArithmetic {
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
	let kind_ty: &mir::Type = ctx.cre.get(kind);

	let op = match op {
		hir::IntConditionOp::GtEq => mir::IntConditionOp::GtEq,
		hir::IntConditionOp::LtEq => mir::IntConditionOp::LtEq,
		hir::IntConditionOp::Gt => mir::IntConditionOp::Gt,
		hir::IntConditionOp::Lt => mir::IntConditionOp::Lt,
		hir::IntConditionOp::Eq => mir::IntConditionOp::Eq,
		hir::IntConditionOp::Ne => mir::IntConditionOp::Ne,
	};

	let flg2 = match kind_ty.kind {
		mir::TypeKind::Int(_, true) => mir::IntConditionFlg2::Signed,
		mir::TypeKind::Int(_, false) | mir::TypeKind::Ptr { .. } => mir::IntConditionFlg2::Unsigned,

		_ => unreachable!(),
	};


	// Post
	let this = mir::Expr::IntCondition {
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
			.map(|(bits, v)| mir::Const::int(bits, v.wrapping_neg()));
		if let Some(fc) = folded {
			return Success(fc.into());
		}
	}

	let this = mir::Expr::IntUnary {
		op: mir::IntUnaryOp::Neg,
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

	let this = mir::Expr::IntUnary {
		op: mir::IntUnaryOp::Not,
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

	let this = mir::Expr::IntUnary {
		op: mir::IntUnaryOp::SwapBytes,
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
		hir::IntLogicOp::And => mir::IntLogicOp::And,
		hir::IntLogicOp::Or => mir::IntLogicOp::Or,
		hir::IntLogicOp::Xor => mir::IntLogicOp::Xor,
		hir::IntLogicOp::Shl => mir::IntLogicOp::Shl,
		hir::IntLogicOp::Shr => mir::IntLogicOp::Shr,
	};

	let this = mir::Expr::IntLogic { op, kind, lhs, rhs }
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
		hir::IntLogicOp::And => mir::IntLogicOp::And,
		hir::IntLogicOp::Or => mir::IntLogicOp::Or,
		hir::IntLogicOp::Xor => mir::IntLogicOp::Xor,
		hir::IntLogicOp::Shl => mir::IntLogicOp::Shl,
		hir::IntLogicOp::Shr => mir::IntLogicOp::Shr,
	};

	let res = mir::Expr::IntLogic {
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
		mir::TypeKind::Int(bits, _) => Value::Const(mir::Const::int(bits.get() as u16, 0)),
		_ => Value::Const(mir::Const::int(32, 0)),
	};

	let is_neg = mir::Expr::IntCondition {
		op: mir::IntConditionOp::Lt,
		flg2: mir::IntConditionFlg2::Signed,
		kind,
		lhs: val,
		rhs: zero,
	}
	.emit(bbld)
	.unwrap()
	.into();

	let neg = mir::Expr::IntUnary {
		op: mir::IntUnaryOp::Neg,
		kind,
		val,
	}
	.emit(bbld)
	.unwrap()
	.into();

	let res = mir::Expr::Select {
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
		mir::TypeKind::Int(_, true) => mir::IntConditionFlg2::Signed,
		_ => mir::IntConditionFlg2::Unsigned,
	};

	let cond = mir::Expr::IntCondition {
		op: if is_min {
			mir::IntConditionOp::Lt
		} else {
			mir::IntConditionOp::Gt
		},
		flg2,
		kind,
		lhs: lhs_val,
		rhs: rhs_val,
	}
	.emit(bbld)
	.unwrap()
	.into();

	let res = mir::Expr::Select {
		cond,
		then_val: lhs_val,
		else_val: rhs_val,
		kind,
	}
	.emit(bbld)
	.unwrap();

	Success(res.into())
}
