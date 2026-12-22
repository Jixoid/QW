// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use inkwell::{
	AtomicOrdering, AtomicRMWBinOp,
	types::BasicTypeEnum,
	values::{BasicValue, BasicValueEnum, IntValue, PointerValue},
};
use qwc_lir as mir;

use crate::{
	FunCtx, TypeLow, ValueLow,
	cgen::{CtxI, CtxM},
};


/// An atomic operation on the memory `ptr`. LLVM wants whole bytes, so a `bool` is held as an `i8`.
pub struct AtomicLow<'a, 'ctx, 'b> {
	ictx: &'a CtxI<'ctx, 'b>,
	ty: BasicTypeEnum<'ctx>,
	memory_ty: BasicTypeEnum<'ctx>,
	align: u32,
	signed: bool,
	ptr: PointerValue<'ctx>,
	args: Vec<BasicValueEnum<'ctx>>,
}

impl<'a, 'ctx, 'b> AtomicLow<'a, 'ctx, 'b> {
	pub fn new(
		uctx: &mut CtxM<'ctx>,
		ictx: &'a CtxI<'ctx, 'b>,
		fctx: &FunCtx<'ctx>,
		kind: mir::TypeId,
		ptr: mir::Value,
		args: mir::ValueRng,
	) -> Self {
		let ty = TypeLow::low_basic_cached(uctx, ictx, kind);
		let it: &mir::Type = ictx.cre.get(kind);
		let memory_ty = match it.kind {
			mir::TypeKind::Bool => ictx.ctx.i8_type().into(),
			_ => ty,
		};
		let args = ictx
			.cre
			.extra_get(args)
			.map(|id| ValueLow::low(uctx, ictx, fctx, ictx.cre.get(id)))
			.map(|val| match val {
				BasicValueEnum::IntValue(val) if memory_ty != ty => ictx
					.builder
					.build_int_z_extend(val, memory_ty.into_int_type(), "")
					.unwrap()
					.into(),
				val => val,
			})
			.collect();

		Self {
			ictx,
			ty,
			memory_ty,
			align: it.layout.align().unwrap(),
			signed: matches!(it.kind, mir::TypeKind::Int(_, true)),
			ptr: ValueLow::low(uctx, ictx, fctx, &ptr).into_pointer_value(),
			args,
		}
	}

	pub fn ordering(order: mir::AtomicOrdering) -> AtomicOrdering {
		match order {
			mir::AtomicOrdering::Relaxed => AtomicOrdering::Monotonic,
			mir::AtomicOrdering::Acquire => AtomicOrdering::Acquire,
			mir::AtomicOrdering::Release => AtomicOrdering::Release,
			mir::AtomicOrdering::AcqRel => AtomicOrdering::AcquireRelease,
			mir::AtomicOrdering::SeqCst => AtomicOrdering::SequentiallyConsistent,
		}
	}

	pub fn store(&self, order: mir::AtomicOrdering) {
		let inst = self
			.ictx
			.builder
			.build_store(self.ptr, self.args[0])
			.unwrap();
		inst.set_alignment(self.align).unwrap();
		inst.set_atomic_ordering(Self::ordering(order)).unwrap();
	}

	/// The value the operation found in memory.
	pub fn result(
		&self,
		op: mir::AtomicOp,
		order: mir::AtomicOrdering,
		fail_order: mir::AtomicOrdering,
	) -> BasicValueEnum<'ctx> {
		use mir::AtomicOp as A;

		let bld = &self.ictx.builder;
		let order = Self::ordering(order);
		let found = match op {
			A::Load => {
				let found = bld.build_load(self.memory_ty, self.ptr, "").unwrap();
				let inst = found.as_instruction_value().unwrap();
				inst.set_alignment(self.align).unwrap();
				inst.set_atomic_ordering(order).unwrap();
				found
			}
			A::Store => unreachable!("a store has no result"),
			A::CompareExchange => {
				let fail = Self::ordering(fail_order);
				let pair = match (self.args[0], self.args[1]) {
					(BasicValueEnum::PointerValue(cmp), BasicValueEnum::PointerValue(new)) => {
						bld.build_cmpxchg(self.ptr, cmp, new, order, fail)
					}
					(cmp, new) => bld.build_cmpxchg(
						self.ptr,
						cmp.into_int_value(),
						new.into_int_value(),
						order,
						fail,
					),
				};
				bld.build_extract_value(pair.unwrap(), 0, "").unwrap()
			}
			A::Exchange if self.memory_ty.is_pointer_type() => {
				let word = self
					.ictx
					.ctx
					.custom_width_int_type(self.word_bits())
					.unwrap();
				let val = bld
					.build_ptr_to_int(self.args[0].into_pointer_value(), word, "")
					.unwrap();
				let found = self.rmw(AtomicRMWBinOp::Xchg, val, order);
				bld
					.build_int_to_ptr(found, self.memory_ty.into_pointer_type(), "")
					.unwrap()
					.into()
			}
			_ => {
				let op = match (op, self.signed) {
					(A::Add, _) => AtomicRMWBinOp::Add,
					(A::Sub, _) => AtomicRMWBinOp::Sub,
					(A::And, _) => AtomicRMWBinOp::And,
					(A::Or, _) => AtomicRMWBinOp::Or,
					(A::Xor, _) => AtomicRMWBinOp::Xor,
					(A::Min, true) => AtomicRMWBinOp::Min,
					(A::Min, false) => AtomicRMWBinOp::UMin,
					(A::Max, true) => AtomicRMWBinOp::Max,
					(A::Max, false) => AtomicRMWBinOp::UMax,
					_ => AtomicRMWBinOp::Xchg,
				};
				self.rmw(op, self.args[0].into_int_value(), order).into()
			}
		};

		match found {
			BasicValueEnum::IntValue(val) if self.memory_ty != self.ty => bld
				.build_int_truncate(val, self.ty.into_int_type(), "")
				.unwrap()
				.into(),
			found => found,
		}
	}

	fn rmw(&self, op: AtomicRMWBinOp, val: IntValue<'ctx>, order: AtomicOrdering) -> IntValue<'ctx> {
		self
			.ictx
			.builder
			.build_atomicrmw(op, self.ptr, val, order)
			.unwrap()
	}

	/// The width of a pointer, which is aligned to its size.
	fn word_bits(&self) -> std::num::NonZeroU32 {
		std::num::NonZeroU32::new(self.align * 8).unwrap()
	}
}
