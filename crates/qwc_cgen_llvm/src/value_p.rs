// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::num::NonZeroU32;

use inkwell::{
	llvm_sys::core::LLVMConstBitCast,
	types::{AsTypeRef, VectorType},
	values::{
		AnyValue, AnyValueEnum, ArrayValue, AsValueRef, BasicValue, BasicValueEnum, FloatValue,
	},
};
use itertools::Itertools;
use qwc_lir::{Const, SymbId, Value};
use rustc_apfloat::Float;

use crate::{
	FunCtx,
	cgen::{CtxI, CtxM, SymbolVal},
	type_p::{TypeLow, any_type_to_basic},
};


pub struct ValueLow;

impl ValueLow {
	pub fn low<'ctx>(
		uctx: &mut CtxM<'ctx>,
		ictx: &CtxI<'ctx, '_>,
		fctx: &FunCtx<'ctx>,
		it: &Value,
	) -> BasicValueEnum<'ctx> {
		match it {
			Value::SSA(ssa) => *fctx
				.ssa_map
				.get(ssa)
				.unwrap_or_else(|| panic!("SSA register {:?} used before definition", ssa)),

			Value::Const(cons) => Self::low_const(uctx, ictx, cons),

			Value::GlobalRef(symb) => Self::low_global_ref(uctx, *symb),

			Value::Param(idx) => fctx.params[*idx as usize],
		}
	}

	/// The constant `id` inside a struct or array, see `TypeLow::low_part`.
	fn low_const_part<'ctx>(
		uctx: &mut CtxM<'ctx>,
		ictx: &CtxI<'ctx, '_>,
		id: qwc_lir::ValueId,
	) -> BasicValueEnum<'ctx> {
		match ictx.cre.get(id) {
			Value::Const(Const::Bool(b)) => ictx.ctx.i8_type().const_int(*b as u64, false).into(),
			Value::Const(cons) => Self::low_const_in_memory(uctx, ictx, cons),
			_ => Self::low_const_item(uctx, ictx, id),
		}
	}

	/// `cons` as a variable starts with it, see `TypeLow::low_part`.
	pub fn low_const_in_memory<'ctx>(
		uctx: &mut CtxM<'ctx>,
		ictx: &CtxI<'ctx, '_>,
		cons: &Const,
	) -> BasicValueEnum<'ctx> {
		match *cons {
			Const::Zero(kind) => TypeLow::low_part(ictx, kind).const_zero(),
			Const::Struct { kind, rng } if TypeLow::is_bools(ictx, kind) => {
				let vals = (ictx.cre.extra_get(rng))
					.map(|id| Self::low_const_part(uctx, ictx, id))
					.collect_vec();
				VectorType::const_vector(&vals).as_basic_value_enum()
			}
			_ => Self::low_const(uctx, ictx, cons),
		}
	}

	fn low_const_item<'ctx>(
		uctx: &mut CtxM<'ctx>,
		ictx: &CtxI<'ctx, '_>,
		id: qwc_lir::ValueId,
	) -> BasicValueEnum<'ctx> {
		match ictx.cre.get(id) {
			Value::Const(cons) => Self::low_const(uctx, ictx, cons),
			Value::GlobalRef(symb) => Self::low_global_ref(uctx, *symb),
			_ => unreachable!(),
		}
	}

	pub fn low_const<'ctx>(
		uctx: &mut CtxM<'ctx>,
		ictx: &CtxI<'ctx, '_>,
		cons: &Const,
	) -> BasicValueEnum<'ctx> {
		match *cons {
			Const::Unit => ictx.ctx.const_struct(&[], false).into(),
			Const::Bool(b) => ictx
				.ctx
				.bool_type()
				.const_int(if b { 1 } else { 0 }, false)
				.into(),

			Const::Str(s) => ictx
				.ctx
				.const_string(ictx.sin.str(s).as_bytes(), true)
				.into(),

			Const::Int { bits, val } => ictx
				.ctx
				.custom_width_int_type(NonZeroU32::new(bits as u32).unwrap())
				.unwrap()
				.const_int_arbitrary_precision(&[val as u64, (val >> 64) as u64])
				.into(),

			Const::F16(fp) => unsafe {
				let val_ref = LLVMConstBitCast(
					ictx
						.ctx
						.i16_type()
						.const_int(fp.to_bits() as u16 as u64, false)
						.as_value_ref(),
					ictx.ctx.f16_type().as_type_ref(),
				);

				FloatValue::new(val_ref)
			}
			.as_basic_value_enum(),

			Const::F32(fp) => unsafe {
				let val_ref = LLVMConstBitCast(
					ictx
						.ctx
						.i32_type()
						.const_int(fp.to_bits() as u32 as u64, false)
						.as_value_ref(),
					ictx.ctx.f32_type().as_type_ref(),
				);

				FloatValue::new(val_ref)
			}
			.as_basic_value_enum(),

			Const::F64(fp) => unsafe {
				let val_ref = LLVMConstBitCast(
					ictx
						.ctx
						.i64_type()
						.const_int(fp.to_bits() as u64, false)
						.as_value_ref(),
					ictx.ctx.f64_type().as_type_ref(),
				);

				FloatValue::new(val_ref)
			}
			.as_basic_value_enum(),

			Const::F128(fp) => {
				let bits = fp.to_bits();
				let (l, h) = (bits as u64, (bits >> 64) as u64);

				unsafe {
					let val_ref = LLVMConstBitCast(
						ictx
							.ctx
							.i128_type()
							.const_int_arbitrary_precision(&[l, h])
							.as_value_ref(),
						ictx.ctx.f128_type().as_type_ref(),
					);

					FloatValue::new(val_ref)
				}
				.as_basic_value_enum()
			}

			Const::Zero(kind) => any_type_to_basic(TypeLow::low(ictx, ictx.cre.get(kind))).const_zero(),

			Const::Array { kind, rng } => {
				let elem_ty = TypeLow::low_part(ictx, kind);

				let rng = ictx
					.cre
					.extra_get(rng)
					.map(|id| Self::low_const_part(uctx, ictx, id))
					.collect_vec();

				assert!(
					rng.iter().all(|v| v.get_type() == elem_ty),
					"Const::Array element type mismatch"
				);

				let arr_val = unsafe { ArrayValue::new_const_array(&elem_ty, &rng) };

				arr_val.as_basic_value_enum()
			}

			Const::Struct { kind, rng } => {
				let is_struct = matches!(ictx.cre.get(kind).kind, qwc_lir::TypeKind::Struct(..));
				let vals = ictx
					.cre
					.extra_get(rng)
					.map(|id| match is_struct {
						true => Self::low_const_part(uctx, ictx, id),
						false => Self::low_const_item(uctx, ictx, id),
					})
					.collect_vec();

				match ictx.cre.get(kind).kind {
					qwc_lir::TypeKind::Vector(..) => VectorType::const_vector(&vals).as_basic_value_enum(),
					qwc_lir::TypeKind::Matrix { col, .. } => {
						let col_ty = any_type_to_basic(TypeLow::low(ictx, ictx.cre.get(col)));
						unsafe { ArrayValue::new_const_array(&col_ty, &vals) }.as_basic_value_enum()
					}
					_ => ictx.ctx.const_struct(&vals, false).as_basic_value_enum(),
				}
			}
		}
	}

	pub fn low_global_ref<'ctx>(uctx: &mut CtxM<'ctx>, symb: SymbId) -> BasicValueEnum<'ctx> {
		match uctx
			.symbols
			.get(&symb)
			.unwrap_or_else(|| panic!("Global symbol {:?} not found in symbol table", symb))
		{
			SymbolVal::Global(gv) => gv.as_pointer_value().as_basic_value_enum(),
			SymbolVal::Function(fv) => fv
				.as_global_value()
				.as_pointer_value()
				.as_basic_value_enum(),
		}
	}

	pub fn low_fun<'ctx>(
		uctx: &mut CtxM<'ctx>,
		_ictx: &CtxI<'ctx, '_>,
		_fctx: &FunCtx<'ctx>,
		it: &Value,
	) -> AnyValueEnum<'ctx> {
		match it {
			Value::GlobalRef(symb) => match uctx
				.symbols
				.get(symb)
				.unwrap_or_else(|| panic!("Global symbol {:?} not found in symbol table", symb))
			{
				SymbolVal::Global(gv) => gv.as_any_value_enum(),
				SymbolVal::Function(fv) => fv.as_any_value_enum(),
			},

			_ => unreachable!(),
		}
	}
}
