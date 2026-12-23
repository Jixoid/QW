// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use inkwell::{
	FloatPredicate, IntPredicate,
	types::{BasicTypeEnum, VectorType},
	values::{BasicMetadataValueEnum, BasicValue, BasicValueEnum, IntValue, VectorValue},
};
use qwc_lir as mir;

use crate::{
	FunCtx, TypeLow, ValueLow,
	cgen::{CtxI, CtxM},
};


/// LLVM lowering for `mir::Expr::Simd`.
pub struct SimdLow;

impl SimdLow {
	fn call_intrinsic<'ctx>(
		ictx: &CtxI<'ctx, '_>,
		name: &str,
		param_tys: &[BasicTypeEnum<'ctx>],
		args: &[BasicMetadataValueEnum<'ctx>],
	) -> Option<BasicValueEnum<'ctx>> {
		let fun = inkwell::intrinsics::Intrinsic::find(name)
			.and_then(|intr| intr.get_declaration(ictx.mol, param_tys))
			.unwrap_or_else(|| panic!("cannot declare LLVM SIMD intrinsic: {name}"));
		let call = ictx.builder.build_call(fun, args, "").unwrap();
		match call.try_as_basic_value() {
			inkwell::values::ValueKind::Basic(v) => Some(v),
			inkwell::values::ValueKind::Instruction(_) => None,
		}
	}

	fn splat<'ctx>(
		ictx: &CtxI<'ctx, '_>,
		vec_ty: VectorType<'ctx>,
		scalar: BasicValueEnum<'ctx>,
	) -> VectorValue<'ctx> {
		let bld = &ictx.builder;
		let n = vec_ty.get_size();
		let i32_ty = ictx.ctx.i32_type();
		let zero_idx = i32_ty.const_zero();
		let inserted = bld
			.build_insert_element(vec_ty.get_poison(), scalar, zero_idx, "")
			.unwrap();
		let mask_elems: Vec<IntValue<'ctx>> = (0..n).map(|_| zero_idx).collect();
		let mask = VectorType::const_vector(&mask_elems);
		bld
			.build_shuffle_vector(inserted, vec_ty.get_poison(), mask, "")
			.unwrap()
	}

	#[allow(clippy::too_many_arguments)]
	pub fn low<'ctx>(
		uctx: &mut CtxM<'ctx>,
		ictx: &CtxI<'ctx, '_>,
		fctx: &FunCtx<'ctx>,
		op: mir::SimdOp,
		vec_ty_id: mir::TypeId,
		ret_ty_id: mir::TypeId,
		args_rng: mir::ValueRng,
	) -> Option<BasicValueEnum<'ctx>> {
		use mir::SimdOp as S;

		let bld = &ictx.builder;
		let args: Vec<BasicValueEnum<'ctx>> = ictx
			.cre
			.extra_get(args_rng)
			.map(|vid| ValueLow::low(uctx, ictx, fctx, ictx.cre.get(vid)))
			.collect();

		let mir::TypeKind::Vector(elem_ty_id, lanes) = ictx.cre.get(vec_ty_id).kind else {
			unreachable!("Simd vec_ty must be Vector")
		};
		let elem_kind = ictx.cre.get(elem_ty_id).kind;
		let is_float = matches!(elem_kind, mir::TypeKind::Float(_));
		let is_signed = matches!(elem_kind, mir::TypeKind::Int(_, true));

		let vec_basic = TypeLow::low_basic_cached(uctx, ictx, vec_ty_id);
		let vec_llvm = vec_basic.into_vector_type();
		let ret_basic = if ictx.cre.get(ret_ty_id).kind != mir::TypeKind::Unit {
			Some(TypeLow::low_basic_cached(uctx, ictx, ret_ty_id))
		} else {
			None
		};

		match op {
			S::Splat => Some(Self::splat(ictx, vec_llvm, args[0]).into()),

			S::Zero => Some(vec_llvm.const_zero().into()),

			S::Lanes => {
				let usize_ty = ret_basic.unwrap().into_int_type();
				Some(usize_ty.const_int(lanes as u64, false).into())
			}

			S::FromArray => {
				let arr = args[0].into_array_value();
				let i32_ty = ictx.ctx.i32_type();
				let mut v = vec_llvm.get_poison();
				for i in 0..lanes {
					let mut elem = bld.build_extract_value(arr, i, "").unwrap();
					if let (BasicValueEnum::IntValue(byte), BasicTypeEnum::IntType(lane)) =
						(elem, vec_llvm.get_element_type())
						&& byte.get_type() != lane
					{
						elem = bld.build_int_truncate(byte, lane, "").unwrap().into();
					}
					v = bld
						.build_insert_element(v, elem, i32_ty.const_int(i as u64, false), "")
						.unwrap();
				}
				Some(v.into())
			}

			S::ToArray => {
				let v = args[0].into_vector_value();
				let arr_ty = ret_basic.unwrap().into_array_type();
				let i32_ty = ictx.ctx.i32_type();
				let mut arr = arr_ty.get_undef();
				for i in 0..lanes {
					let mut elem = bld
						.build_extract_element(v, i32_ty.const_int(i as u64, false), "")
						.unwrap();
					if let (BasicValueEnum::IntValue(lane), BasicTypeEnum::IntType(byte)) =
						(elem, arr_ty.get_element_type())
						&& lane.get_type() != byte
					{
						elem = bld.build_int_z_extend(lane, byte, "").unwrap().into();
					}
					arr = bld
						.build_insert_value(arr, elem, i, "")
						.unwrap()
						.into_array_value();
				}
				Some(arr.into())
			}

			S::Load => {
				let ptr = args[0].into_pointer_value();
				let val = bld.build_load(vec_basic, ptr, "").unwrap();
				val
					.as_instruction_value()
					.unwrap()
					.set_alignment(1)
					.unwrap();
				Some(val)
			}

			S::Store => {
				let val = args[0];
				let ptr = args[1].into_pointer_value();
				let st = bld.build_store(ptr, val).unwrap();
				st.set_alignment(1).unwrap();
				None
			}

			S::LoadMasked => {
				let ptr = args[0];
				let mask = args[1];
				let fallback = args[2];
				let ptr_ty = ptr.get_type();
				Self::call_intrinsic(
					ictx,
					"llvm.masked.load",
					&[vec_basic, ptr_ty],
					&[ptr.into(), mask.into(), fallback.into()],
				)
			}

			S::StoreMasked => {
				let val = args[0];
				let ptr = args[1];
				let mask = args[2];
				let ptr_ty = ptr.get_type();
				Self::call_intrinsic(
					ictx,
					"llvm.masked.store",
					&[vec_basic, ptr_ty],
					&[val.into(), ptr.into(), mask.into()],
				);
				None
			}

			S::WhileLt => {
				let i_val = args[0].into_int_value();
				let len_val = args[1].into_int_value();
				let idx_int_ty = i_val.get_type();
				let idx_vec_ty = idx_int_ty.vec_type(lanes);
				let i_vec = Self::splat(ictx, idx_vec_ty, i_val.into());
				let len_vec = Self::splat(ictx, idx_vec_ty, len_val.into());
				let step_elems: Vec<IntValue<'ctx>> = (0..lanes)
					.map(|k| idx_int_ty.const_int(k as u64, false))
					.collect();
				let step_vec = VectorType::const_vector(&step_elems);
				let lane_idx = bld.build_int_add(i_vec, step_vec, "").unwrap();
				let cmp = bld
					.build_int_compare(IntPredicate::ULT, lane_idx, len_vec, "")
					.unwrap();
				Some(cmp.into())
			}

			S::Eq | S::Ne | S::Lt | S::Le | S::Gt | S::Ge => {
				let a = args[0];
				let b = args[1];
				if is_float {
					let pred = match op {
						S::Eq => FloatPredicate::OEQ,
						S::Ne => FloatPredicate::UNE,
						S::Lt => FloatPredicate::OLT,
						S::Le => FloatPredicate::OLE,
						S::Gt => FloatPredicate::OGT,
						S::Ge => FloatPredicate::OGE,
						_ => unreachable!(),
					};
					let cmp = bld
						.build_float_compare(pred, a.into_vector_value(), b.into_vector_value(), "")
						.unwrap();
					Some(cmp.into())
				} else {
					let pred = match (op, is_signed) {
						(S::Eq, _) => IntPredicate::EQ,
						(S::Ne, _) => IntPredicate::NE,
						(S::Lt, true) => IntPredicate::SLT,
						(S::Lt, false) => IntPredicate::ULT,
						(S::Le, true) => IntPredicate::SLE,
						(S::Le, false) => IntPredicate::ULE,
						(S::Gt, true) => IntPredicate::SGT,
						(S::Gt, false) => IntPredicate::UGT,
						(S::Ge, true) => IntPredicate::SGE,
						(S::Ge, false) => IntPredicate::UGE,
						_ => unreachable!(),
					};
					let cmp = bld
						.build_int_compare(pred, a.into_vector_value(), b.into_vector_value(), "")
						.unwrap();
					Some(cmp.into())
				}
			}

			S::Select => {
				let mask = args[0].into_vector_value();
				let t = args[1];
				let f = args[2];
				Some(bld.build_select(mask, t, f, "").unwrap())
			}

			S::Any => Self::call_intrinsic(
				ictx,
				"llvm.vector.reduce.or",
				&[vec_basic],
				&[args[0].into()],
			),

			S::All => Self::call_intrinsic(
				ictx,
				"llvm.vector.reduce.and",
				&[vec_basic],
				&[args[0].into()],
			),

			S::ToBitmask => {
				let mask = args[0];
				let bits_ty = ictx
					.ctx
					.custom_width_int_type(std::num::NonZeroU32::new(lanes).unwrap())
					.unwrap();
				let raw = bld
					.build_bit_cast(mask, bits_ty, "")
					.unwrap()
					.into_int_value();
				let u64_ty = ictx.ctx.i64_type();
				let ext = if lanes < 64 {
					bld.build_int_z_extend(raw, u64_ty, "").unwrap()
				} else if lanes == 64 {
					raw
				} else {
					bld.build_int_truncate(raw, u64_ty, "").unwrap()
				};
				Some(ext.into())
			}

			S::Fma => {
				let (a, b, c) = (args[0], args[1], args[2]);
				if is_float {
					Self::call_intrinsic(
						ictx,
						"llvm.fmuladd",
						&[vec_basic],
						&[a.into(), b.into(), c.into()],
					)
				} else {
					let prod = bld
						.build_int_mul(a.into_vector_value(), b.into_vector_value(), "")
						.unwrap();
					let sum = bld.build_int_add(prod, c.into_vector_value(), "").unwrap();
					Some(sum.into())
				}
			}

			S::Abs => {
				let a = args[0];
				if is_float {
					Self::call_intrinsic(ictx, "llvm.fabs", &[vec_basic], &[a.into()])
				} else if is_signed {
					let poison_false = ictx.ctx.bool_type().const_zero();
					Self::call_intrinsic(
						ictx,
						"llvm.abs",
						&[vec_basic],
						&[a.into(), poison_false.into()],
					)
				} else {
					Some(a)
				}
			}

			S::Sqrt => Self::call_intrinsic(ictx, "llvm.sqrt", &[vec_basic], &[args[0].into()]),

			S::Min => Self::emit_minmax(ictx, vec_basic, is_float, is_signed, true, args[0], args[1]),

			S::Max => Self::emit_minmax(
				ictx, vec_basic, is_float, is_signed, false, args[0], args[1],
			),

			S::ReduceSum => {
				if is_float {
					let elem_flt = ret_basic.unwrap().into_float_type();
					let neg_zero = elem_flt.const_float(-0.0);
					Self::call_intrinsic(
						ictx,
						"llvm.vector.reduce.fadd",
						&[vec_basic],
						&[neg_zero.into(), args[0].into()],
					)
				} else {
					Self::call_intrinsic(
						ictx,
						"llvm.vector.reduce.add",
						&[vec_basic],
						&[args[0].into()],
					)
				}
			}

			S::ReduceMin => {
				let name = if is_float {
					"llvm.vector.reduce.fmin"
				} else if is_signed {
					"llvm.vector.reduce.smin"
				} else {
					"llvm.vector.reduce.umin"
				};
				Self::call_intrinsic(ictx, name, &[vec_basic], &[args[0].into()])
			}

			S::ReduceMax => {
				let name = if is_float {
					"llvm.vector.reduce.fmax"
				} else if is_signed {
					"llvm.vector.reduce.smax"
				} else {
					"llvm.vector.reduce.umax"
				};
				Self::call_intrinsic(ictx, name, &[vec_basic], &[args[0].into()])
			}

			S::ReduceAnd => Self::call_intrinsic(
				ictx,
				"llvm.vector.reduce.and",
				&[vec_basic],
				&[args[0].into()],
			),

			S::ReduceOr => Self::call_intrinsic(
				ictx,
				"llvm.vector.reduce.or",
				&[vec_basic],
				&[args[0].into()],
			),

			S::ReduceXor => Self::call_intrinsic(
				ictx,
				"llvm.vector.reduce.xor",
				&[vec_basic],
				&[args[0].into()],
			),

			S::Extract => {
				let v = args[0].into_vector_value();
				let idx = bld
					.build_int_truncate_or_bit_cast(args[1].into_int_value(), ictx.ctx.i32_type(), "")
					.unwrap();
				Some(bld.build_extract_element(v, idx, "").unwrap())
			}

			S::Insert => {
				let v = args[0].into_vector_value();
				let idx = bld
					.build_int_truncate_or_bit_cast(args[1].into_int_value(), ictx.ctx.i32_type(), "")
					.unwrap();
				let elem = args[2];
				Some(bld.build_insert_element(v, elem, idx, "").unwrap().into())
			}
		}
	}

	fn emit_minmax<'ctx>(
		ictx: &CtxI<'ctx, '_>,
		vec_basic: BasicTypeEnum<'ctx>,
		is_float: bool,
		is_signed: bool,
		is_min: bool,
		a: BasicValueEnum<'ctx>,
		b: BasicValueEnum<'ctx>,
	) -> Option<BasicValueEnum<'ctx>> {
		let name = match (is_float, is_signed, is_min) {
			(true, _, true) => "llvm.minnum",
			(true, _, false) => "llvm.maxnum",
			(false, true, true) => "llvm.smin",
			(false, true, false) => "llvm.smax",
			(false, false, true) => "llvm.umin",
			(false, false, false) => "llvm.umax",
		};
		Self::call_intrinsic(ictx, name, &[vec_basic], &[a.into(), b.into()])
	}
}
