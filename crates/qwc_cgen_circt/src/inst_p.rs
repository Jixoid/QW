// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir as mir;

use crate::{
	adapter::{low_type, low_val},
	cgen::Ctx,
};


pub struct InstLow;

impl InstLow {
	pub fn low(ctx: &mut Ctx, id: mir::InstId) -> Result<(), String> {
		let it = ctx.src.get(id);

		use mir::Expr::*;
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
					mir::IntArithmeticOp::Add => "comb.add",
					mir::IntArithmeticOp::Sub => "comb.sub",
					mir::IntArithmeticOp::Mul => "comb.mul",
					mir::IntArithmeticOp::Div => match flg2 {
						mir::IntArithmeticFlg2::Signed => "comb.divs",
						mir::IntArithmeticFlg2::Unsigned => "comb.divu",
					},
					mir::IntArithmeticOp::Rem => match flg2 {
						mir::IntArithmeticFlg2::Signed => "comb.mods",
						mir::IntArithmeticFlg2::Unsigned => "comb.modu",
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
					mir::IntConditionOp::Eq => "eq",
					mir::IntConditionOp::Ne => "ne",
					mir::IntConditionOp::Gt => match flg2 {
						mir::IntConditionFlg2::Signed => "sgt",
						mir::IntConditionFlg2::Unsigned => "ugt",
					},
					mir::IntConditionOp::GtEq => match flg2 {
						mir::IntConditionFlg2::Signed => "sge",
						mir::IntConditionFlg2::Unsigned => "uge",
					},
					mir::IntConditionOp::Lt => match flg2 {
						mir::IntConditionFlg2::Signed => "slt",
						mir::IntConditionFlg2::Unsigned => "ult",
					},
					mir::IntConditionOp::LtEq => match flg2 {
						mir::IntConditionFlg2::Signed => "sle",
						mir::IntConditionFlg2::Unsigned => "ule",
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

				let is_signed = matches!(ctx.src.get(kind).kind, mir::TypeKind::Int(_, true));
				let op_str = match op {
					mir::IntLogicOp::And => "comb.and",
					mir::IntLogicOp::Or => "comb.or",
					mir::IntLogicOp::Xor => "comb.xor",
					mir::IntLogicOp::Shl => "comb.shl",
					mir::IntLogicOp::Shr => {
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
					mir::IntUnaryOp::Not => {
						let is_bool = matches!(ctx.src.get(kind).kind, mir::TypeKind::Bool);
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
					mir::IntUnaryOp::SwapBytes => {
						return Err("byte swaps are not supported in CIRCT".to_string());
					}
					mir::IntUnaryOp::Neg => {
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
