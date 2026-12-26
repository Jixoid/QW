// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir as lir;

use crate::{
	adapter::{low_type, low_val},
	cgen::Ctx,
};


pub struct InstLow;

impl InstLow {
	pub fn low(ctx: &mut Ctx, id: lir::InstId) -> Result<(), String> {
		let it = ctx.src.get(id);

		use lir::Expr::*;
		match it.kind {
			StackAlloca { .. } | HeapStore { .. } | HeapLoad { .. } => {
				return Err(
					"memory operations (stack/heap alloca/load/store) are not supported in CIRCT".to_string(),
				);
			}

			IntArithmetic {
				op,
				flg: _,
				flg2,
				kind,
				lhs,
				rhs,
			} => {
				let dest = it
					.dest
					.ok_or_else(|| "arithmetic instruction without destination".to_string())?;
				let ty_str = low_type(ctx.src, kind)?;
				let lhs_str = low_val(ctx.adap, &lhs, &ty_str)?;
				let rhs_str = low_val(ctx.adap, &rhs, &ty_str)?;

				let op_str = match op {
					lir::IntArithmeticOp::Add => "comb.add",
					lir::IntArithmeticOp::Sub => "comb.sub",
					lir::IntArithmeticOp::Mul => "comb.mul",
					lir::IntArithmeticOp::Div => match flg2 {
						lir::IntArithmeticFlg2::Signed => "comb.divs",
						lir::IntArithmeticFlg2::Unsigned => "comb.divu",
					},
					lir::IntArithmeticOp::Rem => match flg2 {
						lir::IntArithmeticFlg2::Signed => "comb.mods",
						lir::IntArithmeticFlg2::Unsigned => "comb.modu",
					},
				};

				writeln!(
					ctx.adap.stream(),
					"  %{} = {} {}, {} : {}",
					dest.get(),
					op_str,
					lhs_str,
					rhs_str,
					ty_str
				)
				.unwrap();
			}

			IntCondition {
				op,
				flg2,
				kind,
				lhs,
				rhs,
			} => {
				let dest = it
					.dest
					.ok_or_else(|| "condition instruction without destination".to_string())?;
				let ty_str = low_type(ctx.src, kind)?;
				let lhs_str = low_val(ctx.adap, &lhs, &ty_str)?;
				let rhs_str = low_val(ctx.adap, &rhs, &ty_str)?;

				let pred = match op {
					lir::IntConditionOp::Eq => "eq",
					lir::IntConditionOp::Ne => "ne",
					lir::IntConditionOp::Gt => match flg2 {
						lir::IntConditionFlg2::Signed => "sgt",
						lir::IntConditionFlg2::Unsigned => "ugt",
					},
					lir::IntConditionOp::GtEq => match flg2 {
						lir::IntConditionFlg2::Signed => "sge",
						lir::IntConditionFlg2::Unsigned => "uge",
					},
					lir::IntConditionOp::Lt => match flg2 {
						lir::IntConditionFlg2::Signed => "slt",
						lir::IntConditionFlg2::Unsigned => "ult",
					},
					lir::IntConditionOp::LtEq => match flg2 {
						lir::IntConditionFlg2::Signed => "sle",
						lir::IntConditionFlg2::Unsigned => "ule",
					},
				};

				writeln!(
					ctx.adap.stream(),
					"  %{} = comb.icmp {} {}, {} : {}",
					dest.get(),
					pred,
					lhs_str,
					rhs_str,
					ty_str
				)
				.unwrap();
			}

			IntLogic { op, kind, lhs, rhs } => {
				let dest = it
					.dest
					.ok_or_else(|| "logic instruction without destination".to_string())?;
				let ty_str = low_type(ctx.src, kind)?;
				let lhs_str = low_val(ctx.adap, &lhs, &ty_str)?;
				let rhs_str = low_val(ctx.adap, &rhs, &ty_str)?;

				let is_signed = matches!(ctx.src.get(kind).kind, lir::TypeKind::Int(_, true));
				let op_str = match op {
					lir::IntLogicOp::And => "comb.and",
					lir::IntLogicOp::Or => "comb.or",
					lir::IntLogicOp::Xor => "comb.xor",
					lir::IntLogicOp::Shl => "comb.shl",
					lir::IntLogicOp::Shr => {
						if is_signed {
							"comb.shrs"
						} else {
							"comb.shru"
						}
					}
				};

				writeln!(
					ctx.adap.stream(),
					"  %{} = {} {}, {} : {}",
					dest.get(),
					op_str,
					lhs_str,
					rhs_str,
					ty_str
				)
				.unwrap();
			}

			Select {
				cond,
				then_val,
				else_val,
				kind,
			} => {
				let dest = it
					.dest
					.ok_or_else(|| "select instruction without destination".to_string())?;
				let ty_str = low_type(ctx.src, kind)?;
				let cond_str = low_val(ctx.adap, &cond, "i1")?;
				let then_str = low_val(ctx.adap, &then_val, &ty_str)?;
				let else_str = low_val(ctx.adap, &else_val, &ty_str)?;

				writeln!(
					ctx.adap.stream(),
					"  %{} = comb.mux {}, {}, {} : {}",
					dest.get(),
					cond_str,
					then_str,
					else_str,
					ty_str
				)
				.unwrap();
			}

			IntUnary { op, kind, val } => {
				let dest = it
					.dest
					.ok_or_else(|| "unary instruction without destination".to_string())?;
				let ty_str = low_type(ctx.src, kind)?;
				let val_str = low_val(ctx.adap, &val, &ty_str)?;

				match op {
					lir::IntUnaryOp::Not => {
						let is_bool = matches!(ctx.src.get(kind).kind, lir::TypeKind::Bool);
						if is_bool {
							writeln!(
								ctx.adap.stream(),
								"  %c_true_{} = hw.constant true",
								dest.get()
							)
							.unwrap();
							writeln!(
								ctx.adap.stream(),
								"  %{} = comb.xor {}, %c_true_{} : i1",
								dest.get(),
								val_str,
								dest.get()
							)
							.unwrap();
						} else {
							writeln!(
								ctx.adap.stream(),
								"  %c_allones_{} = hw.constant -1 : {}",
								dest.get(),
								ty_str
							)
							.unwrap();
							writeln!(
								ctx.adap.stream(),
								"  %{} = comb.xor {}, %c_allones_{} : {}",
								dest.get(),
								val_str,
								dest.get(),
								ty_str
							)
							.unwrap();
						}
					}
					lir::IntUnaryOp::SwapBytes => {
						return Err("byte swaps are not supported in CIRCT".to_string());
					}
					lir::IntUnaryOp::Neg => {
						writeln!(
							ctx.adap.stream(),
							"  %c_zero_{} = hw.constant 0 : {}",
							dest.get(),
							ty_str
						)
						.unwrap();
						writeln!(
							ctx.adap.stream(),
							"  %{} = comb.sub %c_zero_{}, {} : {}",
							dest.get(),
							dest.get(),
							val_str,
							ty_str
						)
						.unwrap();
					}
				}
			}

			c => return Err(format!("unsupported expression in CIRCT: {:?}", c)),
		}

		Ok(())
	}
}
