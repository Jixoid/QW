// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use inkwell::values::BasicValue;
use qwc_lir::{self as mir, Expr, SSA};

use crate::{
	FunCtx, TypeLow, ValueLow,
	cgen::{CtxI, CtxM},
	math_p::MathLow,
	atomic_p::AtomicLow,
	overflow_p::{Intrinsic, OverflowLow},
};


pub struct InstLow;

impl InstLow {
	pub fn low_result<'ctx>(
		uctx: &mut CtxM<'ctx>,
		ictx: &CtxI<'ctx, '_>,
		fctx: &mut FunCtx<'ctx>,
		inst_kind: &Expr,
		dest: SSA,
	) {
		match *inst_kind {
			// Alloca
			Expr::StackAlloca { kind } => {
				let kind = TypeLow::low_basic_cached(uctx, ictx, kind);

				let a = ictx.builder.build_alloca(kind, "").unwrap();

				fctx.ssa_map.insert(dest, a.into());
			}

			// Memory
			Expr::HeapStore { .. } => panic!(),

			Expr::HeapLoad {
				target,
				kind,
				volatile,
			} => {
				let target = ValueLow::low(uctx, ictx, fctx, &target).into_pointer_value();
				let kind = TypeLow::low_basic_cached(uctx, ictx, kind);

				let loaded = ictx.builder.build_load(kind, target, "").unwrap();
				if volatile && let Some(inst) = loaded.as_instruction_value() {
					inst.set_volatile(true).unwrap();
				}

				fctx.ssa_map.insert(dest, loaded);
			}

			// Call
			Expr::Call { callee, args } => {
				let callee = ValueLow::low_fun(uctx, ictx, fctx, &callee).into_function_value();

				let args: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> = {
					let mut vec = vec![];

					for id in ictx.cre.extra_get(args) {
						let it = ictx.cre.get(id);
						let it = ValueLow::low(uctx, ictx, fctx, it);

						vec.push(it.into());
					}

					vec
				};

				let call_res = ictx.builder.build_direct_call(callee, &args, "").unwrap();
				call_res.set_call_convention(0);
				let val = match call_res.try_as_basic_value() {
					inkwell::values::ValueKind::Basic(v) => v,
					inkwell::values::ValueKind::Instruction(_) => ictx.ctx.const_struct(&[], false).into(),
				};
				fctx.ssa_map.insert(dest, val);
			}

			Expr::Syscall { nr, args, ret } => {
				let val = emit_llvm_syscall(uctx, ictx, fctx, nr, args, ret);
				fctx.ssa_map.insert(dest, val);
			}

			// `core` declares them for SPIR-V only
			Expr::ReadBuiltin { .. }
			| Expr::Demote
			| Expr::NonUniform { .. }
			| Expr::Barrier(_)
			| Expr::AtomicFence(_)
			| Expr::Subgroup { .. }
			| Expr::Texture { .. }
			| Expr::ArrayLength { .. } => {
				unreachable!("shader-only expression")
			}

			Expr::CallIndirect {
				callee,
				fn_ty,
				args,
			} => {
				let fn_ptr = ValueLow::low(uctx, ictx, fctx, &callee).into_pointer_value();
				let llvm_fn_ty = TypeLow::low(ictx, ictx.cre.get(fn_ty)).into_function_type();
				let mut call_args: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> = Vec::new();
				for id in ictx.cre.extra_get(args) {
					let it = ictx.cre.get(id);
					call_args.push(ValueLow::low(uctx, ictx, fctx, it).into());
				}
				let call_res = ictx
					.builder
					.build_indirect_call(llvm_fn_ty, fn_ptr, &call_args, "")
					.unwrap();
				call_res.set_call_convention(0);
				let val = match call_res.try_as_basic_value() {
					inkwell::values::ValueKind::Basic(v) => v,
					inkwell::values::ValueKind::Instruction(_) => ictx.ctx.const_struct(&[], false).into(),
				};
				fctx.ssa_map.insert(dest, val);
			}

			Expr::Gep { target, kind, idx } => {
				let target_ptr = ValueLow::low(uctx, ictx, fctx, &target).into_pointer_value();
				let base_ty = TypeLow::low_basic_cached(uctx, ictx, kind);
				let field_ptr = match base_ty {
					inkwell::types::BasicTypeEnum::StructType(struct_ty) => ictx
						.builder
						.build_struct_gep(struct_ty, target_ptr, idx, "")
						.unwrap(),
					inkwell::types::BasicTypeEnum::ArrayType(arr_ty) => {
						let zero = ictx.ctx.i32_type().const_int(0, false);
						let idx_v = ictx.ctx.i32_type().const_int(idx as u64, false);
						unsafe {
							ictx
								.builder
								.build_gep(arr_ty, target_ptr, &[zero, idx_v], "")
								.unwrap()
						}
					}
					inkwell::types::BasicTypeEnum::VectorType(vec_ty) => {
						let idx_v = ictx.ctx.i32_type().const_int(idx as u64, false);
						unsafe {
							ictx
								.builder
								.build_gep(vec_ty.get_element_type(), target_ptr, &[idx_v], "")
								.unwrap()
						}
					}
					other => panic!("Gep requires struct, array or vector type, got {other:?}"),
				};
				fctx.ssa_map.insert(dest, field_ptr.into());
			}

			Expr::GepDyn { target, kind, idx } => {
				let target_ptr = ValueLow::low(uctx, ictx, fctx, &target).into_pointer_value();
				let idx_val = ValueLow::low(uctx, ictx, fctx, &idx).into_int_value();
				let elem_ty = TypeLow::low_basic_cached(uctx, ictx, kind);
				let elem_ptr = unsafe {
					ictx
						.builder
						.build_gep(elem_ty, target_ptr, &[idx_val], "")
						.unwrap()
				};
				fctx.ssa_map.insert(dest, elem_ptr.into());
			}

			Expr::Select {
				cond,
				then_val,
				else_val,
				kind: _,
			} => {
				let cond = ValueLow::low(uctx, ictx, fctx, &cond).into_int_value();
				let then_val = ValueLow::low(uctx, ictx, fctx, &then_val);
				let else_val = ValueLow::low(uctx, ictx, fctx, &else_val);
				let res = ictx
					.builder
					.build_select(cond, then_val, else_val, "")
					.unwrap();
				fctx.ssa_map.insert(dest, res);
			}

			Expr::Atomic {
				op,
				order,
				fail_order,
				kind,
				ptr,
				args,
			} => {
				let atomic = AtomicLow::new(uctx, ictx, fctx, kind, ptr, args);
				let res = atomic.result(op, order, fail_order);
				fctx.ssa_map.insert(dest, res);
			}

			// Binary
			Expr::IntArithmetic {
				op,
				flg,
				flg2,
				kind: _,
				lhs,
				rhs,
			} => {
				let lhs = ValueLow::low(uctx, ictx, fctx, &lhs);
				let rhs = ValueLow::low(uctx, ictx, fctx, &rhs);

				use inkwell::values::InstructionOpcode as Op;
				use mir::IntArithmeticFlg2::*;

				if flg != mir::IntArithmeticFlg::Overflow {
					let res = OverflowLow { ictx }.low(op, flg, flg2 == Signed, lhs, rhs);
					fctx.ssa_map.insert(dest, res);
					return;
				}

				let op = match (op, flg2) {
					(mir::IntArithmeticOp::Add, _) => Op::Add,
					(mir::IntArithmeticOp::Sub, _) => Op::Sub,
					(mir::IntArithmeticOp::Mul, _) => Op::Mul,
					(mir::IntArithmeticOp::Div, Signed) => Op::SDiv,
					(mir::IntArithmeticOp::Div, Unsigned) => Op::UDiv,
					(mir::IntArithmeticOp::Rem, Signed) => Op::SRem,
					(mir::IntArithmeticOp::Rem, Unsigned) => Op::URem,
				};
				let res = ictx.builder.build_binop(op, lhs, rhs, "").unwrap();
				fctx.ssa_map.insert(dest, res);
			}

			Expr::IntCondition {
				op,
				flg2,
				kind: _,
				lhs,
				rhs,
			} => {
				let lhs = ValueLow::low(uctx, ictx, fctx, &lhs);
				let rhs = ValueLow::low(uctx, ictx, fctx, &rhs);

				use mir::IntConditionFlg2::*;

				let op = match op {
					mir::IntConditionOp::GtEq => match flg2 {
						Signed => inkwell::IntPredicate::SGE,
						Unsigned => inkwell::IntPredicate::UGE,
					},
					mir::IntConditionOp::LtEq => match flg2 {
						Signed => inkwell::IntPredicate::SLE,
						Unsigned => inkwell::IntPredicate::ULE,
					},

					mir::IntConditionOp::Gt => match flg2 {
						Signed => inkwell::IntPredicate::SGT,
						Unsigned => inkwell::IntPredicate::UGT,
					},
					mir::IntConditionOp::Lt => match flg2 {
						Signed => inkwell::IntPredicate::SLT,
						Unsigned => inkwell::IntPredicate::ULT,
					},

					mir::IntConditionOp::Eq => inkwell::IntPredicate::EQ,
					mir::IntConditionOp::Ne => inkwell::IntPredicate::NE,
				};

				let cmp = if lhs.is_pointer_value() {
					ictx
						.builder
						.build_int_compare(op, lhs.into_pointer_value(), rhs.into_pointer_value(), "")
				} else {
					ictx
						.builder
						.build_int_compare(op, lhs.into_int_value(), rhs.into_int_value(), "")
				};
				fctx.ssa_map.insert(dest, cmp.unwrap().into());
			}

			Expr::IntLogic { op, kind, lhs, rhs } => {
				let lhs = ValueLow::low(uctx, ictx, fctx, &lhs);
				let rhs = ValueLow::low(uctx, ictx, fctx, &rhs);
				let is_signed = matches!(ictx.cre.get(kind).kind, mir::TypeKind::Int(_, true));

				if let (
					inkwell::values::BasicValueEnum::VectorValue(lhs),
					inkwell::values::BasicValueEnum::VectorValue(rhs),
				) = (lhs, rhs)
				{
					let res = match op {
						mir::IntLogicOp::And => ictx.builder.build_and(lhs, rhs, "").unwrap(),
						mir::IntLogicOp::Xor => ictx.builder.build_xor(lhs, rhs, "").unwrap(),
						mir::IntLogicOp::Or => ictx.builder.build_or(lhs, rhs, "").unwrap(),
						mir::IntLogicOp::Shl => ictx.builder.build_left_shift(lhs, rhs, "").unwrap(),
						mir::IntLogicOp::Shr => ictx
							.builder
							.build_right_shift(lhs, rhs, is_signed, "")
							.unwrap(),
					};
					fctx.ssa_map.insert(dest, res.into());
					return;
				}
				let lhs = lhs.into_int_value();
				let rhs = rhs.into_int_value();

				match op {
					mir::IntLogicOp::And => {
						fctx
							.ssa_map
							.insert(dest, ictx.builder.build_and(lhs, rhs, "").unwrap().into());
					}

					mir::IntLogicOp::Xor => {
						fctx
							.ssa_map
							.insert(dest, ictx.builder.build_xor(lhs, rhs, "").unwrap().into());
					}

					mir::IntLogicOp::Or => {
						fctx
							.ssa_map
							.insert(dest, ictx.builder.build_or(lhs, rhs, "").unwrap().into());
					}

					mir::IntLogicOp::Shl => {
						fctx.ssa_map.insert(
							dest,
							ictx.builder.build_left_shift(lhs, rhs, "").unwrap().into(),
						);
					}

					mir::IntLogicOp::Shr => {
						fctx.ssa_map.insert(
							dest,
							ictx
								.builder
								.build_right_shift(lhs, rhs, is_signed, "")
								.unwrap()
								.into(),
						);
					}
				};
			}

			Expr::IntUnary { op, kind, val } => {
				let val = ValueLow::low(uctx, ictx, fctx, &val);
				if let inkwell::values::BasicValueEnum::VectorValue(v) = val {
					let res = match op {
						mir::IntUnaryOp::Neg => ictx.builder.build_int_neg(v, "").unwrap(),
						mir::IntUnaryOp::Not => ictx.builder.build_not(v, "").unwrap(),
						mir::IntUnaryOp::SwapBytes => unreachable!("an operation on scalars"),
					};
					fctx.ssa_map.insert(dest, res.into());
					return;
				}
				let val = val.into_int_value();
				let is_bool = matches!(ictx.cre.get(kind).kind, mir::TypeKind::Bool);

				match op {
					mir::IntUnaryOp::SwapBytes => {
						let ty = val.get_type().into();
						let res = Intrinsic::call(ictx, "llvm.bswap", &[ty], &[val.into()]);
						fctx.ssa_map.insert(dest, res);
					}
					mir::IntUnaryOp::Not => {
						let res = if is_bool {
							let i8_ty = ictx.ctx.i8_type();
							let val_i8 = ictx.builder.build_int_z_extend(val, i8_ty, "").unwrap();
							let one = i8_ty.const_int(1, false);
							let xor_i8 = ictx.builder.build_xor(val_i8, one, "").unwrap();
							ictx
								.builder
								.build_int_truncate(xor_i8, ictx.ctx.bool_type(), "")
								.unwrap()
								.into()
						} else {
							ictx.builder.build_not(val, "").unwrap().into()
						};
						fctx.ssa_map.insert(dest, res);
					}
					mir::IntUnaryOp::Neg => {
						fctx
							.ssa_map
							.insert(dest, ictx.builder.build_int_neg(val, "").unwrap().into());
					}
				};
			}

			Expr::IntCast { kind, val, signed } => {
				let raw = ValueLow::low(uctx, ictx, fctx, &val);
				let dest_ty = TypeLow::low_basic_cached(uctx, ictx, kind).into_int_type();
				let casted = match raw {
					inkwell::values::BasicValueEnum::PointerValue(ptr) => {
						ictx.builder.build_ptr_to_int(ptr, dest_ty, "").unwrap()
					}
					inkwell::values::BasicValueEnum::IntValue(iv) => ictx
						.builder
						.build_int_cast_sign_flag(iv, dest_ty, signed, "")
						.unwrap(),
					_ => panic!("IntCast expects int or pointer value"),
				};
				fctx.ssa_map.insert(dest, casted.into());
			}

			Expr::IntToPtr { kind, val } => {
				let iv = ValueLow::low(uctx, ictx, fctx, &val).into_int_value();
				let dest_ty = TypeLow::low_basic_cached(uctx, ictx, kind).into_pointer_type();
				let ptr = ictx.builder.build_int_to_ptr(iv, dest_ty, "").unwrap();
				fctx.ssa_map.insert(dest, ptr.into());
			}

			Expr::FloatArithmetic {
				op,
				kind: _,
				lhs,
				rhs,
			} => {
				let lhs = ValueLow::low(uctx, ictx, fctx, &lhs);
				let rhs = ValueLow::low(uctx, ictx, fctx, &rhs);

				use inkwell::values::InstructionOpcode as Op;
				let binop = |op| Some(ictx.builder.build_binop(op, lhs, rhs, "").unwrap());
				let res = match op {
					mir::FloatArithmeticOp::Add => binop(Op::FAdd),
					mir::FloatArithmeticOp::Sub => binop(Op::FSub),
					mir::FloatArithmeticOp::Mul => binop(Op::FMul),
					mir::FloatArithmeticOp::Div => binop(Op::FDiv),
					mir::FloatArithmeticOp::Rem => binop(Op::FRem),
					_ => None,
				};
				if let Some(res) = res {
					fctx.ssa_map.insert(dest, res);
					return;
				}
				let lhs = lhs.into_float_value();
				let rhs = rhs.into_float_value();

				match op {
					mir::FloatArithmeticOp::Add
					| mir::FloatArithmeticOp::Sub
					| mir::FloatArithmeticOp::Mul
					| mir::FloatArithmeticOp::Div
					| mir::FloatArithmeticOp::Rem => unreachable!(),
					mir::FloatArithmeticOp::Min => {
						let cond = ictx
							.builder
							.build_float_compare(inkwell::FloatPredicate::OLT, lhs, rhs, "")
							.unwrap();
						let sel = ictx.builder.build_select(cond, lhs, rhs, "").unwrap();
						fctx.ssa_map.insert(dest, sel)
					}
					mir::FloatArithmeticOp::Max => {
						let cond = ictx
							.builder
							.build_float_compare(inkwell::FloatPredicate::OGT, lhs, rhs, "")
							.unwrap();
						let sel = ictx.builder.build_select(cond, lhs, rhs, "").unwrap();
						fctx.ssa_map.insert(dest, sel)
					}
				};
			}

			Expr::FloatCondition {
				op,
				flg,
				kind: _,
				lhs,
				rhs,
			} => {
				let lhs = ValueLow::low(uctx, ictx, fctx, &lhs).into_float_value();
				let rhs = ValueLow::low(uctx, ictx, fctx, &rhs).into_float_value();

				use mir::FloatConditionFlg::*;

				let op = match op {
					mir::FloatConditionOp::GtEq => match flg {
						Ordered => inkwell::FloatPredicate::OGE,
						Unordered => inkwell::FloatPredicate::UGE,
					},
					mir::FloatConditionOp::LtEq => match flg {
						Ordered => inkwell::FloatPredicate::OLE,
						Unordered => inkwell::FloatPredicate::ULE,
					},

					mir::FloatConditionOp::Gt => match flg {
						Ordered => inkwell::FloatPredicate::OGT,
						Unordered => inkwell::FloatPredicate::UGT,
					},
					mir::FloatConditionOp::Lt => match flg {
						Ordered => inkwell::FloatPredicate::OLT,
						Unordered => inkwell::FloatPredicate::ULT,
					},

					mir::FloatConditionOp::Eq => match flg {
						Ordered => inkwell::FloatPredicate::OEQ,
						Unordered => inkwell::FloatPredicate::UEQ,
					},
					mir::FloatConditionOp::Ne => match flg {
						Ordered => inkwell::FloatPredicate::ONE,
						Unordered => inkwell::FloatPredicate::UNE,
					},
				};

				fctx.ssa_map.insert(
					dest,
					ictx
						.builder
						.build_float_compare(op, lhs, rhs, "")
						.unwrap()
						.into(),
				);
			}

			Expr::FloatUnary { op, kind: _, val } => {
				let val = ValueLow::low(uctx, ictx, fctx, &val);
				let math = match op {
					mir::FloatUnaryOp::Neg => None,
					mir::FloatUnaryOp::Abs => Some((mir::MathOp::Abs, "llvm.fabs")),
					mir::FloatUnaryOp::Sqrt => Some((mir::MathOp::Sqrt, "llvm.sqrt")),
					mir::FloatUnaryOp::Floor => Some((mir::MathOp::Floor, "llvm.floor")),
					mir::FloatUnaryOp::Ceil => Some((mir::MathOp::Ceil, "llvm.ceil")),
					mir::FloatUnaryOp::Sin => Some((mir::MathOp::Sin, "llvm.sin")),
					mir::FloatUnaryOp::Cos => Some((mir::MathOp::Cos, "llvm.cos")),
					mir::FloatUnaryOp::Exp => Some((mir::MathOp::Exp, "llvm.exp")),
					mir::FloatUnaryOp::Exp2 => Some((mir::MathOp::Exp2, "llvm.exp2")),
					mir::FloatUnaryOp::Log => Some((mir::MathOp::Log, "llvm.log")),
					mir::FloatUnaryOp::Log2 => Some((mir::MathOp::Log2, "llvm.log2")),
					mir::FloatUnaryOp::Fwidth | mir::FloatUnaryOp::Dpdx | mir::FloatUnaryOp::Dpdy => {
						unreachable!("shader-only operation")
					}
				};
				let res = match (val, math) {
					(inkwell::values::BasicValueEnum::VectorValue(v), None) => {
						ictx.builder.build_float_neg(v, "").unwrap().into()
					}
					(inkwell::values::BasicValueEnum::VectorValue(v), Some((math, _))) => {
						MathLow { ictx }.math(math, v.get_type().into(), &[val])
					}
					(val, None) => ictx
						.builder
						.build_float_neg(val.into_float_value(), "")
						.unwrap()
						.into(),
					(val, Some((_, name))) => call_llvm_float_intrinsic(ictx, name, val.into_float_value()),
				};
				fctx.ssa_map.insert(dest, res);
			}

			Expr::FloatCast { kind, val } => {
				let val = ValueLow::low(uctx, ictx, fctx, &val).into_float_value();
				let dest_ty = TypeLow::low_basic_cached(uctx, ictx, kind).into_float_type();
				let casted = ictx.builder.build_float_cast(val, dest_ty, "").unwrap();
				fctx.ssa_map.insert(dest, casted.into());
			}

			Expr::IntToFloatCast { kind, val, signed } => {
				let val = ValueLow::low(uctx, ictx, fctx, &val).into_int_value();
				let dest_ty = TypeLow::low_basic_cached(uctx, ictx, kind).into_float_type();
				let casted = match signed {
					true => ictx
						.builder
						.build_signed_int_to_float(val, dest_ty, "")
						.unwrap(),
					false => ictx
						.builder
						.build_unsigned_int_to_float(val, dest_ty, "")
						.unwrap(),
				};
				fctx.ssa_map.insert(dest, casted.into());
			}

			Expr::Construct { kind, args } => {
				let ty = TypeLow::low_basic_cached(uctx, ictx, kind);
				let args = ictx
					.cre
					.extra_get(args)
					.map(|id| ValueLow::low(uctx, ictx, fctx, ictx.cre.get(id)))
					.collect::<Vec<_>>();
				fctx
					.ssa_map
					.insert(dest, MathLow { ictx }.construct(ty, &args));
			}

			Expr::Extract { kind: _, val, idx } => {
				let val = ValueLow::low(uctx, ictx, fctx, &val);
				fctx
					.ssa_map
					.insert(dest, MathLow { ictx }.extract(val, idx));
			}

			Expr::Shuffle {
				kind: _,
				lhs,
				rhs,
				mask,
				len,
			} => {
				let lhs = ValueLow::low(uctx, ictx, fctx, &lhs);
				let rhs = ValueLow::low(uctx, ictx, fctx, &rhs);
				let res = MathLow { ictx }.shuffle(lhs, rhs, &mask[..len as usize]);
				fctx.ssa_map.insert(dest, res);
			}

			Expr::Math { op, kind, args } => {
				let ty = TypeLow::low_basic_cached(uctx, ictx, kind);
				let args = ictx
					.cre
					.extra_get(args)
					.map(|id| ValueLow::low(uctx, ictx, fctx, ictx.cre.get(id)))
					.collect::<Vec<_>>();
				fctx
					.ssa_map
					.insert(dest, MathLow { ictx }.math(op, ty, &args));
			}

			Expr::Simd {
				op,
				vec_ty,
				ret_ty,
				args,
			} => {
				if let Some(res) = crate::simd_p::SimdLow::low(uctx, ictx, fctx, op, vec_ty, ret_ty, args) {
					fctx.ssa_map.insert(dest, res);
				}
			}

			Expr::FloatToIntCast { kind, val, signed } => {
				let val = ValueLow::low(uctx, ictx, fctx, &val).into_float_value();
				let dest_ty = TypeLow::low_basic_cached(uctx, ictx, kind).into_int_type();
				// A value past the end of the type gives that end, and NaN gives 0.
				let name = match signed {
					true => "llvm.fptosi.sat",
					false => "llvm.fptoui.sat",
				};
				let tys = [dest_ty.into(), val.get_type().into()];
				let casted = Intrinsic::call(ictx, name, &tys, &[val.into()]);
				fctx.ssa_map.insert(dest, casted);
			}
		}
	}


	pub fn low_sideff<'ctx>(
		uctx: &mut CtxM<'ctx>,
		ictx: &CtxI<'ctx, '_>,
		fctx: &mut FunCtx<'ctx>,
		inst_kind: &Expr,
	) {
		match *inst_kind {
			// Alloca
			Expr::StackAlloca { .. } => panic!(),

			// Memory
			Expr::HeapStore {
				target,
				kind: _,
				value,
				volatile,
			} => {
				let target = ValueLow::low(uctx, ictx, fctx, &target).into_pointer_value();
				let value = ValueLow::low(uctx, ictx, fctx, &value);

				let inst = ictx.builder.build_store(target, value).unwrap();
				inst.set_volatile(volatile).unwrap();
			}

			Expr::HeapLoad { .. } => panic!(),

			// Call
			Expr::Call { callee, args } => {
				let callee = ValueLow::low_fun(uctx, ictx, fctx, &callee).into_function_value();

				let args: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> = {
					let mut vec = vec![];

					for id in ictx.cre.extra_get(args) {
						let it = ictx.cre.get(id);
						let it = ValueLow::low(uctx, ictx, fctx, it);

						vec.push(it.into());
					}

					vec
				};

				let call_res = ictx.builder.build_direct_call(callee, &args, "").unwrap();
				call_res.set_call_convention(0);
			}

			Expr::Syscall { nr, args, ret } => {
				let _ = emit_llvm_syscall(uctx, ictx, fctx, nr, args, ret);
			}

			Expr::ReadBuiltin { .. }
			| Expr::Demote
			| Expr::NonUniform { .. }
			| Expr::Barrier(_)
			| Expr::Subgroup { .. }
			| Expr::Texture { .. }
			| Expr::ArrayLength { .. } => {
				unreachable!("shader-only expression")
			}

			Expr::Atomic {
				op,
				order,
				fail_order,
				kind,
				ptr,
				args,
			} => {
				let atomic = AtomicLow::new(uctx, ictx, fctx, kind, ptr, args);
				if op == mir::AtomicOp::Store {
					atomic.store(order);
				} else {
					atomic.result(op, order, fail_order);
				}
			}
			Expr::AtomicFence(order) => {
				ictx
					.builder
					.build_fence(AtomicLow::ordering(order), false, "")
					.unwrap();
			}
			Expr::Simd {
				op,
				vec_ty,
				ret_ty,
				args,
			} => {
				let _ = crate::simd_p::SimdLow::low(uctx, ictx, fctx, op, vec_ty, ret_ty, args);
			}

			Expr::CallIndirect {
				callee,
				fn_ty,
				args,
			} => {
				let fn_ptr = ValueLow::low(uctx, ictx, fctx, &callee).into_pointer_value();
				let llvm_fn_ty = TypeLow::low(ictx, ictx.cre.get(fn_ty)).into_function_type();
				let mut call_args: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> = Vec::new();
				for id in ictx.cre.extra_get(args) {
					let it = ictx.cre.get(id);
					call_args.push(ValueLow::low(uctx, ictx, fctx, it).into());
				}
				let call_res = ictx
					.builder
					.build_indirect_call(llvm_fn_ty, fn_ptr, &call_args, "")
					.unwrap();
				call_res.set_call_convention(0);
			}

			// Field
			Expr::Gep { .. } | Expr::GepDyn { .. } | Expr::Select { .. } => panic!(),

			// Binary
			Expr::IntArithmetic { .. }
			| Expr::IntCondition { .. }
			| Expr::IntLogic { .. }
			| Expr::IntUnary { .. }
			| Expr::IntCast { .. }
			| Expr::IntToPtr { .. } => panic!(),

			Expr::FloatArithmetic { .. }
			| Expr::FloatCondition { .. }
			| Expr::FloatUnary { .. }
			| Expr::FloatCast { .. } => panic!(),

			Expr::IntToFloatCast { .. } | Expr::FloatToIntCast { .. } => panic!(),

			Expr::Construct { .. } | Expr::Extract { .. } | Expr::Shuffle { .. } | Expr::Math { .. } => {
				panic!()
			}
		}
	}
}

fn emit_llvm_syscall<'ctx>(
	uctx: &mut CtxM<'ctx>,
	ictx: &CtxI<'ctx, '_>,
	fctx: &mut FunCtx<'ctx>,
	nr: mir::Value,
	args: mir::ValueRng,
	ret: mir::TypeId,
) -> inkwell::values::BasicValueEnum<'ctx> {
	let ret_ty = TypeLow::low_basic_cached(uctx, ictx, ret).into_int_type();

	let mut call_args: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> = Vec::new();
	call_args.push(ValueLow::low(uctx, ictx, fctx, &nr).into());
	for id in ictx.cre.extra_get(args) {
		let v = ictx.cre.get(id);
		call_args.push(ValueLow::low(uctx, ictx, fctx, v).into());
	}

	let param_tys: Vec<inkwell::types::BasicMetadataTypeEnum<'ctx>> =
		vec![ret_ty.into(); call_args.len()];
	let fn_ty = ret_ty.fn_type(&param_tys, false);

	let triple = ictx.mol.get_triple();
	let triple_str = triple.as_str().to_string_lossy();
	let is_aarch64 = triple_str.starts_with("aarch64") || triple_str.starts_with("arm64");

	let (asm_str, constraints) = if is_aarch64 {
		let c = match call_args.len() - 1 {
			0 => "={x0},{x8},~{memory}",
			1 => "={x0},{x8},{x0},~{memory}",
			2 => "={x0},{x8},{x0},{x1},~{memory}",
			3 => "={x0},{x8},{x0},{x1},{x2},~{memory}",
			4 => "={x0},{x8},{x0},{x1},{x2},{x3},~{memory}",
			5 => "={x0},{x8},{x0},{x1},{x2},{x3},{x4},~{memory}",
			6 => "={x0},{x8},{x0},{x1},{x2},{x3},{x4},{x5},~{memory}",
			n => panic!("unsupported syscall arity: {n}"),
		};
		("svc #0", c)
	} else {
		let c = match call_args.len() - 1 {
			0 => "={rax},{rax},~{rcx},~{r11},~{memory}",
			1 => "={rax},{rax},{rdi},~{rcx},~{r11},~{memory}",
			2 => "={rax},{rax},{rdi},{rsi},~{rcx},~{r11},~{memory}",
			3 => "={rax},{rax},{rdi},{rsi},{rdx},~{rcx},~{r11},~{memory}",
			4 => "={rax},{rax},{rdi},{rsi},{rdx},{r10},~{rcx},~{r11},~{memory}",
			5 => "={rax},{rax},{rdi},{rsi},{rdx},{r10},{r8},~{rcx},~{r11},~{memory}",
			6 => "={rax},{rax},{rdi},{rsi},{rdx},{r10},{r8},{r9},~{rcx},~{r11},~{memory}",
			n => panic!("unsupported syscall arity: {n}"),
		};
		("syscall", c)
	};

	let asm_ptr = ictx.ctx.create_inline_asm(
		fn_ty,
		asm_str.to_string(),
		constraints.to_string(),
		true,
		false,
		None,
		false,
	);

	let call_res = ictx
		.builder
		.build_indirect_call(fn_ty, asm_ptr, &call_args, "")
		.unwrap();
	match call_res.try_as_basic_value() {
		inkwell::values::ValueKind::Basic(v) => v,
		inkwell::values::ValueKind::Instruction(_) => ret_ty.const_zero().into(),
	}
}

fn call_llvm_float_intrinsic<'ctx>(
	ictx: &CtxI<'ctx, '_>,
	name: &str,
	val: inkwell::values::FloatValue<'ctx>,
) -> inkwell::values::BasicValueEnum<'ctx> {
	let intrinsic = inkwell::intrinsics::Intrinsic::find(name)
		.unwrap_or_else(|| panic!("LLVM intrinsic not found: {name}"));
	let fn_val = intrinsic
		.get_declaration(ictx.mol, &[val.get_type().into()])
		.unwrap_or_else(|| panic!("cannot declare LLVM intrinsic: {name}"));
	let call_res = ictx.builder.build_call(fn_val, &[val.into()], "").unwrap();
	match call_res.try_as_basic_value() {
		inkwell::values::ValueKind::Basic(v) => v,
		inkwell::values::ValueKind::Instruction(_) => val.into(),
	}
}
