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
use qwc_lir::{self as lir, Value};
use qwc_hir as hir;

use crate::{Ctx, ExprLow, FunBuilder, TypeLow, ExprEmit};


pub fn low_float_arithmetic(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	op: hir::FloatArithmeticOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<Value> {
	let kind = TypeLow::low(ctx, sum, (ctx.src.get(lhs) as &hir::Expr).ety)?;
	let lhs = ExprLow::low(ctx, sum, bbld, lhs)?.unwrap();
	let rhs = ExprLow::low(ctx, sum, bbld, rhs)?.unwrap();

	let op = match op {
		hir::FloatArithmeticOp::Add => lir::FloatArithmeticOp::Add,
		hir::FloatArithmeticOp::Sub => lir::FloatArithmeticOp::Sub,
		hir::FloatArithmeticOp::Mul => lir::FloatArithmeticOp::Mul,
		hir::FloatArithmeticOp::Div => lir::FloatArithmeticOp::Div,
		hir::FloatArithmeticOp::Rem => lir::FloatArithmeticOp::Rem,
	};


	// Post
	let this = lir::Expr::FloatArithmetic { op, kind, lhs, rhs }
		.emit(bbld)
		.unwrap();

	Success(this.into())
}

pub fn low_float_arithmetic_op(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	op: hir::FloatArithmeticOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<()> {
	let volatile = ExprLow::is_volatile(ctx, lhs);
	let target = ExprLow::low_lval(ctx, sum, bbld, lhs)?;
	let kind = TypeLow::low(ctx, sum, (ctx.src.get(lhs) as &hir::Expr).ety)?;
	let rhs = ExprLow::low(ctx, sum, bbld, rhs)?.unwrap();

	let op = match op {
		hir::FloatArithmeticOp::Add => lir::FloatArithmeticOp::Add,
		hir::FloatArithmeticOp::Sub => lir::FloatArithmeticOp::Sub,
		hir::FloatArithmeticOp::Mul => lir::FloatArithmeticOp::Mul,
		hir::FloatArithmeticOp::Div => lir::FloatArithmeticOp::Div,
		hir::FloatArithmeticOp::Rem => lir::FloatArithmeticOp::Rem,
	};


	// Post
	let lhs = bbld.build_load_as(target, kind, volatile);

	let value = lir::Expr::FloatArithmetic { op, kind, lhs, rhs }
		.emit(bbld)
		.unwrap()
		.into();

	bbld.build_store_as(target, kind, value, volatile);

	Success(())
}


pub fn low_float_condition(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	op: hir::FloatConditionOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<Value> {
	let kind = TypeLow::low(ctx, sum, (ctx.src.get(lhs) as &hir::Expr).ety)?;
	let lhs = ExprLow::low(ctx, sum, bbld, lhs)?.unwrap();
	let rhs = ExprLow::low(ctx, sum, bbld, rhs)?.unwrap();
	//let kind_ty: &lir::Type = ctx.cre.get(kind);

	let (op, flg) = match op {
		hir::FloatConditionOp::GtEq => (lir::FloatConditionOp::GtEq, lir::FloatConditionFlg::Ordered),
		hir::FloatConditionOp::LtEq => (lir::FloatConditionOp::LtEq, lir::FloatConditionFlg::Ordered),
		hir::FloatConditionOp::Gt => (lir::FloatConditionOp::Gt, lir::FloatConditionFlg::Ordered),
		hir::FloatConditionOp::Lt => (lir::FloatConditionOp::Lt, lir::FloatConditionFlg::Ordered),
		hir::FloatConditionOp::Eq => (lir::FloatConditionOp::Eq, lir::FloatConditionFlg::Ordered),
		hir::FloatConditionOp::Ne => (lir::FloatConditionOp::Ne, lir::FloatConditionFlg::Unordered),
	};


	// Post
	let this = lir::Expr::FloatCondition {
		op,
		flg,
		kind,
		lhs,
		rhs,
	}
	.emit(bbld)
	.unwrap();

	Success(this.into())
}


pub fn low_float_unary(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	op: lir::FloatUnaryOp,
	val: hir::ExprId,
) -> Status<Value> {
	let kind = TypeLow::low(ctx, sum, (ctx.src.get(val) as &hir::Expr).ety)?;
	let val = ExprLow::low(ctx, sum, bbld, val)?.unwrap();

	let this = lir::Expr::FloatUnary { op, kind, val }.emit(bbld).unwrap();

	Success(this.into())
}

pub fn low_float_neg(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	val: hir::ExprId,
) -> Status<Value> {
	let kind = TypeLow::low(ctx, sum, (ctx.src.get(val) as &hir::Expr).ety)?;
	let val = ExprLow::low(ctx, sum, bbld, val)?.unwrap();

	if let Value::Const(c) = val {
		let folded = match c {
			lir::Const::F16(v) => Some(lir::Const::F16(-v)),
			lir::Const::F32(v) => Some(lir::Const::F32(-v)),
			lir::Const::F64(v) => Some(lir::Const::F64(-v)),
			lir::Const::F128(v) => Some(lir::Const::F128(-v)),
			_ => None,
		};
		if let Some(fc) = folded {
			return Success(fc.into());
		}
	}

	let this = lir::Expr::FloatUnary {
		op: lir::FloatUnaryOp::Neg,
		kind,
		val,
	}
	.emit(bbld)
	.unwrap();

	Success(this.into())
}

pub fn low_float_minmax(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	op: lir::FloatArithmeticOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<Value> {
	let kind = TypeLow::low(ctx, sum, (ctx.src.get(lhs) as &hir::Expr).ety)?;
	let lhs = ExprLow::low(ctx, sum, bbld, lhs)?.unwrap();
	let rhs = ExprLow::low(ctx, sum, bbld, rhs)?.unwrap();

	let this = lir::Expr::FloatArithmetic { op, kind, lhs, rhs }
		.emit(bbld)
		.unwrap();

	Success(this.into())
}
