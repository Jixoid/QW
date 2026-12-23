// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use inkwell::{
	types::BasicTypeEnum,
	values::{BasicMetadataValueEnum, BasicValueEnum, ValueKind},
};
use qwc_lir as mir;

use crate::cgen::CtxI;


/// Calls of LLVM intrinsics that give a value.
pub struct Intrinsic;

impl Intrinsic {
	/// The intrinsic `name`, overloaded on `ty`.
	pub fn call<'ctx>(
		ictx: &CtxI<'ctx, '_>,
		name: &str,
		ty: BasicTypeEnum<'ctx>,
		args: &[BasicMetadataValueEnum<'ctx>],
	) -> BasicValueEnum<'ctx> {
		let fun = inkwell::intrinsics::Intrinsic::find(name)
			.and_then(|intrinsic| intrinsic.get_declaration(ictx.mol, &[ty]))
			.unwrap_or_else(|| panic!("cannot declare LLVM intrinsic: {name}"));
		let call = ictx.builder.build_call(fun, args, "").unwrap();
		let ValueKind::Basic(res) = call.try_as_basic_value() else {
			unreachable!("{name} gives a value")
		};
		res
	}
}


/// Integer arithmetic that saturates or reports overflow.
pub struct OverflowLow<'a, 'ctx, 'b> {
	pub ictx: &'a CtxI<'ctx, 'b>,
}

impl<'ctx> OverflowLow<'_, 'ctx, '_> {
	/// `Checked` gives a struct of the wrapped result and whether it overflowed.
	pub fn low(
		&self,
		op: mir::IntArithmeticOp,
		flg: mir::IntArithmeticFlg,
		signed: bool,
		lhs: BasicValueEnum<'ctx>,
		rhs: BasicValueEnum<'ctx>,
	) -> BasicValueEnum<'ctx> {
		let sign = if signed { 's' } else { 'u' };
		let op_name = match op {
			mir::IntArithmeticOp::Add => "add",
			mir::IntArithmeticOp::Sub => "sub",
			mir::IntArithmeticOp::Mul => "mul",
			mir::IntArithmeticOp::Div | mir::IntArithmeticOp::Rem => {
				unreachable!("division has no overflow form")
			}
		};
		let ty = lhs.get_type();
		let args = [lhs.into(), rhs.into()];
		let with_overflow = format!("llvm.{sign}{op_name}.with.overflow");

		if flg == mir::IntArithmeticFlg::Checked {
			return Intrinsic::call(self.ictx, &with_overflow, ty, &args);
		}
		if op != mir::IntArithmeticOp::Mul {
			let name = format!("llvm.{sign}{op_name}.sat");
			return Intrinsic::call(self.ictx, &name, ty, &args);
		}

		// LLVM has no saturating multiplication of integers
		let bld = &self.ictx.builder;
		let pair = Intrinsic::call(self.ictx, &with_overflow, ty, &args).into_struct_value();
		let val = bld.build_extract_value(pair, 0, "").unwrap();
		let overflowed = bld.build_extract_value(pair, 1, "").unwrap();
		let (elem_int_ty, vec_lanes) = match ty {
			BasicTypeEnum::VectorType(vt) => (
				vt.get_element_type().into_int_type(),
				Some(vt.get_size()),
			),
			_ => (ty.into_int_type(), None),
		};
		let splat_const = |c: inkwell::values::IntValue<'ctx>| -> BasicValueEnum<'ctx> {
			if let Some(n) = vec_lanes {
				inkwell::types::VectorType::const_vector(&vec![c; n as usize]).into()
			} else {
				c.into()
			}
		};
		let ones = splat_const(elem_int_ty.const_all_ones());
		let limit: BasicValueEnum<'ctx> = if signed {
			let bits = elem_int_ty.get_bit_width();
			let max = u128::MAX.checked_shr(129 - bits).unwrap_or(0);
			let max_s = elem_int_ty.const_int_arbitrary_precision(&[max as u64, (max >> 64) as u64]);
			let min_s = max_s.const_not();
			let max_v = splat_const(max_s);
			let min_v = splat_const(min_s);
			let zero_v = splat_const(elem_int_ty.const_zero());
			let signs = bld
				.build_binop(inkwell::values::InstructionOpcode::Xor, lhs, rhs, "")
				.unwrap();
			let differ: BasicValueEnum<'ctx> = if vec_lanes.is_some() {
				bld
					.build_int_compare(
						inkwell::IntPredicate::SLT,
						signs.into_vector_value(),
						zero_v.into_vector_value(),
						"",
					)
					.unwrap()
					.into()
			} else {
				bld
					.build_int_compare(
						inkwell::IntPredicate::SLT,
						signs.into_int_value(),
						zero_v.into_int_value(),
						"",
					)
					.unwrap()
					.into()
			};
			if vec_lanes.is_some() {
				bld
					.build_select(differ.into_vector_value(), min_v, max_v, "")
					.unwrap()
			} else {
				bld
					.build_select(differ.into_int_value(), min_v, max_v, "")
					.unwrap()
			}
		} else {
			ones
		};
		if vec_lanes.is_some() {
			bld
				.build_select(overflowed.into_vector_value(), limit, val, "")
				.unwrap()
		} else {
			bld
				.build_select(overflowed.into_int_value(), limit, val, "")
				.unwrap()
		}
	}
}
