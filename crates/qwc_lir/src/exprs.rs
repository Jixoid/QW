// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_string_interner::Sid;
use qwc_ops::*;
use rustc_apfloat::ieee;

use crate::{BlokRng, PushOkApi, SymbId, TypeId, ValueId, ValueRng};


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct SSA(pub(crate) u32);

impl SSA {
	pub fn new(val: u32) -> Self {
		Self(val)
	}

	pub fn get(&self) -> u32 {
		self.0
	}
}


#[derive(Debug, Copy, Clone, PartialEq)]
pub enum Value {
	SSA(SSA),
	Const(Const),
	GlobalRef(SymbId),
	Param(u32),
}

impl From<SSA> for Value {
	fn from(val: SSA) -> Self {
		Value::SSA(val)
	}
}

impl From<Const> for Value {
	fn from(val: Const) -> Self {
		Value::Const(val)
	}
}


#[derive(Debug, Copy, Clone, PartialEq)]
pub enum Const {
	Unit,

	Bool(bool),

	Int {
		bits: u16,
		val: u128,
	},

	F16(ieee::Half),
	F32(ieee::Single),
	F64(ieee::Double),
	F128(ieee::Quad),

	Array { kind: TypeId, rng: ValueRng },
	Struct { kind: TypeId, rng: ValueRng },

	/// The value of the type `kind` whose bytes are all zero.
	Zero(TypeId),

	Str(Sid),
}

impl Const {
	/// The low `bits` bits of `val`.
	pub fn int(bits: u16, val: u128) -> Self {
		let masked = if bits >= 128 {
			val
		} else {
			val & (u128::MAX >> (128 - bits as u32))
		};
		Const::Int { bits, val: masked }
	}

	/// The width and bits of an integer.
	pub fn as_int(self) -> Option<(u16, u128)> {
		match self {
			Const::Int { bits, val } => Some((bits, val)),
			_ => None,
		}
	}
}


#[derive(Debug, Copy, Clone, PartialEq)]
pub enum Expr {
	/// The one of `args` that belongs to the block of `from` the program came from. Stands before
	/// the other instructions of its block, and has an argument for each block that leads there.
	Phi {
		kind: TypeId,
		from: BlokRng,
		args: ValueRng,
	},

	StackAlloca {
		kind: TypeId,
	},
	HeapStore {
		target: Value,
		kind: TypeId,
		value: Value,
		volatile: bool,
	},
	HeapLoad {
		target: Value,
		kind: TypeId,
		volatile: bool,
	},

	Call {
		callee: Value,
		args: ValueRng,
	},
	CallIndirect {
		callee: Value,
		fn_ty: TypeId,
		args: ValueRng,
	},

	Syscall {
		nr: Value,
		args: ValueRng,
		ret: TypeId,
	},

	/// The value of a built-in input of the shader stage.
	ReadBuiltin {
		builtin: crate::Builtin,
		kind: TypeId,
	},
	/// Ends a fragment invocation without writing its outputs (`OpDemoteToHelperInvocation`).
	Demote,
	/// An operation on the texture or storage image `args[0]`, with the arguments of `op`.
	Texture {
		op: TexOp,
		kind: TypeId,
		args: ValueRng,
	},
	/// Waits for the invocations of the workgroup.
	Barrier(Barrier),
	/// An atomic operation on the `kind` that `ptr` points to, with the arguments of `op`.
	Atomic {
		op: AtomicOp,
		order: AtomicOrdering,
		fail_order: AtomicOrdering,
		kind: TypeId,
		ptr: Value,
		args: ValueRng,
	},
	AtomicFence(AtomicOrdering),
	/// An operation across the invocations of a subgroup, with the arguments of `op`.
	Subgroup {
		op: SubgroupOp,
		kind: TypeId,
		args: ValueRng,
	},
	/// `val`, which may differ between invocations; marks what it indexes `NonUniform`.
	NonUniform {
		kind: TypeId,
		val: Value,
	},
	/// The number of elements of the runtime array `target` points to.
	ArrayLength {
		target: Value,
		kind: TypeId,
	},

	Gep {
		target: Value,
		kind: TypeId,
		idx: u32,
	},
	GepDyn {
		target: Value,
		kind: TypeId,
		idx: Value,
	},

	Select {
		cond: Value,
		then_val: Value,
		else_val: Value,
		kind: TypeId,
	},

	/// The result is a `kind`; with `Checked`, a struct of it and whether it overflowed.
	IntArithmetic {
		op: IntArithmeticOp,
		flg: IntArithmeticFlg,
		flg2: IntArithmeticFlg2,
		kind: TypeId,
		lhs: Value,
		rhs: Value,
	},
	IntCondition {
		op: IntConditionOp,
		flg2: IntConditionFlg2,
		kind: TypeId,
		lhs: Value,
		rhs: Value,
	},
	IntLogic {
		op: IntLogicOp,
		kind: TypeId,
		lhs: Value,
		rhs: Value,
	},
	IntUnary {
		op: IntUnaryOp,
		kind: TypeId,
		val: Value,
	},
	IntCast {
		kind: TypeId,
		val: Value,
		signed: bool,
	},
	IntToPtr {
		kind: TypeId,
		val: Value,
	},

	FloatArithmetic {
		op: FloatArithmeticOp,
		kind: TypeId,
		lhs: Value,
		rhs: Value,
	},
	FloatCondition {
		op: FloatConditionOp,
		flg: FloatConditionFlg,
		kind: TypeId,
		lhs: Value,
		rhs: Value,
	},
	FloatUnary {
		op: FloatUnaryOp,
		kind: TypeId,
		val: Value,
	},
	FloatCast {
		kind: TypeId,
		val: Value,
	},

	IntToFloatCast {
		kind: TypeId,
		val: Value,
		signed: bool,
	},
	FloatToIntCast {
		kind: TypeId,
		val: Value,
		signed: bool,
	},

	/// A vector from its scalar components, or a matrix from its columns
	Construct {
		kind: TypeId,
		args: ValueRng,
	},
	Extract {
		kind: TypeId,
		val: Value,
		idx: u32,
	},
	/// `mask` indexes the concatenation of `lhs` and `rhs`, which have the same type
	Shuffle {
		kind: TypeId,
		lhs: Value,
		rhs: Value,
		mask: [u8; 4],
		len: u8,
	},
	Math {
		op: MathOp,
		kind: TypeId,
		args: ValueRng,
	},
	/// Portable SIMD operation on `[T * N]` or `[T *]`.
	Simd {
		op: SimdOp,
		vec_ty: TypeId,
		ret_ty: TypeId,
		args: ValueRng,
	},
}

impl Expr {
	/// The values the instruction takes.
	pub fn for_each_value(&self, cre: &crate::Krate, mut f: impl FnMut(Value)) {
		let all = |rng: ValueRng, f: &mut dyn FnMut(Value)| {
			cre.extra_get(rng).for_each(|id| f(*cre.get(id)));
		};
		match *self {
			Expr::StackAlloca { .. }
			| Expr::ReadBuiltin { .. }
			| Expr::Demote
			| Expr::Barrier(_)
			| Expr::AtomicFence(_) => {}
			Expr::HeapStore { target, value, .. } => [target, value].into_iter().for_each(f),
			Expr::HeapLoad { target, .. }
			| Expr::Gep { target, .. }
			| Expr::ArrayLength { target, .. } => f(target),
			Expr::GepDyn { target, idx, .. } => [target, idx].into_iter().for_each(f),
			Expr::Call { callee, args }
			| Expr::CallIndirect { callee, args, .. }
			| Expr::Syscall {
				nr: callee, args, ..
			}
			| Expr::Atomic {
				ptr: callee, args, ..
			} => {
				f(callee);
				all(args, &mut f);
			}
			Expr::Phi { args, .. }
			| Expr::Texture { args, .. }
			| Expr::Subgroup { args, .. }
			| Expr::Construct { args, .. }
			| Expr::Math { args, .. }
			| Expr::Simd { args, .. } => all(args, &mut f),
			Expr::Select {
				cond,
				then_val,
				else_val,
				..
			} => [cond, then_val, else_val].into_iter().for_each(f),
			Expr::IntArithmetic { lhs, rhs, .. }
			| Expr::IntCondition { lhs, rhs, .. }
			| Expr::IntLogic { lhs, rhs, .. }
			| Expr::FloatArithmetic { lhs, rhs, .. }
			| Expr::FloatCondition { lhs, rhs, .. }
			| Expr::Shuffle { lhs, rhs, .. } => [lhs, rhs].into_iter().for_each(f),
			Expr::NonUniform { val, .. }
			| Expr::IntUnary { val, .. }
			| Expr::IntCast { val, .. }
			| Expr::IntToPtr { val, .. }
			| Expr::FloatUnary { val, .. }
			| Expr::FloatCast { val, .. }
			| Expr::IntToFloatCast { val, .. }
			| Expr::FloatToIntCast { val, .. }
			| Expr::Extract { val, .. } => f(val),
		}
	}

	/// Replaces the values the instruction takes.
	pub fn map_values(&mut self, cre: &mut crate::Krate, mut f: impl FnMut(Value) -> Value) {
		let mut all = |rng: &mut ValueRng, f: &mut dyn FnMut(Value) -> Value| {
			let old: Vec<Value> = cre.extra_get(*rng).map(|id| *cre.get(id)).collect();
			let new: Vec<Value> = old.iter().map(|&val| f(val)).collect();
			if new != old {
				let ids: Vec<ValueId> = new.into_iter().map(|val| val.push(cre)).collect();
				*rng = cre.extra(&ids);
			}
		};
		match self {
			Expr::StackAlloca { .. }
			| Expr::ReadBuiltin { .. }
			| Expr::Demote
			| Expr::Barrier(_)
			| Expr::AtomicFence(_) => {}
			Expr::HeapStore {
				target: a, value: b, ..
			}
			| Expr::GepDyn {
				target: a, idx: b, ..
			}
			| Expr::IntArithmetic { lhs: a, rhs: b, .. }
			| Expr::IntCondition { lhs: a, rhs: b, .. }
			| Expr::IntLogic { lhs: a, rhs: b, .. }
			| Expr::FloatArithmetic { lhs: a, rhs: b, .. }
			| Expr::FloatCondition { lhs: a, rhs: b, .. }
			| Expr::Shuffle { lhs: a, rhs: b, .. } => {
				*a = f(*a);
				*b = f(*b);
			}
			Expr::Call { callee: val, args }
			| Expr::CallIndirect {
				callee: val, args, ..
			}
			| Expr::Syscall { nr: val, args, .. }
			| Expr::Atomic { ptr: val, args, .. } => {
				*val = f(*val);
				all(args, &mut f);
			}
			Expr::Phi { args, .. }
			| Expr::Texture { args, .. }
			| Expr::Subgroup { args, .. }
			| Expr::Construct { args, .. }
			| Expr::Math { args, .. }
			| Expr::Simd { args, .. } => all(args, &mut f),
			Expr::Select {
				cond,
				then_val,
				else_val,
				..
			} => [cond, then_val, else_val].into_iter().for_each(|val| *val = f(*val)),
			Expr::HeapLoad { target: val, .. }
			| Expr::Gep { target: val, .. }
			| Expr::ArrayLength { target: val, .. }
			| Expr::NonUniform { val, .. }
			| Expr::IntUnary { val, .. }
			| Expr::IntCast { val, .. }
			| Expr::IntToPtr { val, .. }
			| Expr::FloatUnary { val, .. }
			| Expr::FloatCast { val, .. }
			| Expr::IntToFloatCast { val, .. }
			| Expr::FloatToIntCast { val, .. }
			| Expr::Extract { val, .. } => *val = f(*val),
		}
	}

	pub fn have_result(&self) -> bool {
		match self {
			Expr::Phi { .. } => true,
			Expr::StackAlloca { .. } => true,
			Expr::HeapLoad { .. } => true,
			Expr::HeapStore { .. } => false,

			Expr::Call { .. } => true,
			Expr::CallIndirect { .. } => true,
			Expr::Syscall { .. } => true,
			Expr::ReadBuiltin { .. } => true,
			Expr::Demote => false,
			Expr::NonUniform { .. } => true,
			Expr::Barrier(_) => false,
			Expr::AtomicFence(_) => false,
			Expr::Atomic { op, .. } => *op != AtomicOp::Store,
			Expr::Subgroup { .. } => true,
			Expr::Texture { op, .. } => *op != TexOp::Store,
			Expr::ArrayLength { .. } => true,

			Expr::Gep { .. } | Expr::GepDyn { .. } => true,
			Expr::Select { .. } => true,

			Expr::IntArithmetic { .. } => true,
			Expr::IntCondition { .. } => true,
			Expr::IntLogic { .. } => true,
			Expr::IntUnary { .. } => true,
			Expr::IntCast { .. } => true,
			Expr::IntToPtr { .. } => true,

			Expr::FloatArithmetic { .. } => true,
			Expr::FloatCondition { .. } => true,
			Expr::FloatUnary { .. } => true,
			Expr::FloatCast { .. } => true,

			Expr::IntToFloatCast { .. } => true,
			Expr::FloatToIntCast { .. } => true,

			Expr::Construct { .. } | Expr::Extract { .. } | Expr::Shuffle { .. } | Expr::Math { .. } => {
				true
			}
			Expr::Simd { op, .. } => !matches!(op, SimdOp::Store | SimdOp::StoreMasked),
		}
	}
}


#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Inst {
	pub kind: Expr,
	pub dest: Option<SSA>,
}
