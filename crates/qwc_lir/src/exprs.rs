// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_string_interner::Sid;
use rustc_apfloat::ieee;

use crate::{SymbId, TypeId, ValueRng};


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


mod int_s {
	#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
	pub enum IntArithmeticOp {
		Add,
		Sub,
		Mul,
		Div,
		Rem,
	}

	#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
	pub enum IntArithmeticFlg {
		Overflow,
		Checked,
		Saturating,
	}

	#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
	pub enum IntArithmeticFlg2 {
		Signed,
		Unsigned,
	}


	#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
	pub enum IntConditionOp {
		GtEq,
		LtEq,
		Gt,
		Lt,
		Eq,
		Ne,
	}

	#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
	pub enum IntConditionFlg2 {
		Signed,
		Unsigned,
	}


	#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
	pub enum IntLogicOp {
		And,
		Or,
		Xor,
		Shl,
		Shr,
	}


	#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
	pub enum IntUnaryOp {
		Not,
		Neg,
		SwapBytes,
	}
}
pub use int_s::*;


mod float_s {
	#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
	pub enum FloatArithmeticOp {
		Add,
		Sub,
		Mul,
		Div,
		Rem,
		Min,
		Max,
	}


	#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
	pub enum FloatConditionOp {
		GtEq,
		LtEq,
		Gt,
		Lt,
		Eq,
		Ne,
	}

	#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
	pub enum FloatConditionFlg {
		Ordered,
		Unordered,
	}


	#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
	pub enum FloatUnaryOp {
		Neg,
		Abs,
		Sqrt,
		Floor,
		Ceil,
		Sin,
		Cos,
		Exp,
		Exp2,
		Log,
		Log2,
		Fwidth,
		Dpdx,
		Dpdy,
	}
}
pub use float_s::*;


/// Elementwise ops take scalars or vectors of floats; the rest follow GLSL
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum MathOp {
	Abs,
	Sqrt,
	Floor,
	Ceil,
	Round,
	Fract,
	Sign,
	Exp,
	Exp2,
	Log,
	Log2,
	Sin,
	Cos,
	Atan,
	Acos,
	Min,
	Max,
	Pow,
	Atan2,
	Step,
	Clamp,
	Mix,
	Smoothstep,
	Fma,

	Length,
	Normalize,
	Dot,
	Cross,
	Reflect,
	Distance,

	MatTimesVec,
	VecTimesMat,
	MatTimesMat,
	Transpose,

	Bitcast,
}


/// See `hir::AtomicOp`.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum AtomicOp {
	Load,
	Store,
	Add,
	Sub,
	Min,
	Max,
	And,
	Or,
	Xor,
	Exchange,
	CompareExchange,
}

/// See `hir::AtomicOrdering`.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum AtomicOrdering {
	Relaxed,
	Acquire,
	Release,
	AcqRel,
	SeqCst,
}

/// Portable SIMD operation on `[T * N]` or `[T *]`.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum SimdOp {
	Splat,
	Zero,
	Lanes,
	FromArray,
	ToArray,
	Load,
	Store,
	LoadMasked,
	StoreMasked,
	WhileLt,
	Eq,
	Ne,
	Lt,
	Le,
	Gt,
	Ge,
	Select,
	Any,
	All,
	ToBitmask,
	Fma,
	Abs,
	Sqrt,
	Min,
	Max,
	ReduceSum,
	ReduceMin,
	ReduceMax,
	ReduceAnd,
	ReduceOr,
	ReduceXor,
	Extract,
	Insert,
}

/// See `hir::SubgroupOp`.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum SubgroupOp {
	Add,
	Min,
	Max,
	All,
	Any,
	BroadcastFirst,
	Shuffle,
	Elect,
}

/// See `hir::Barrier`.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Barrier {
	Workgroup,
	Storage,
}

/// See `hir::TexOp`.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum TexOp {
	Sample,
	SampleLod,
	SampleLodOffset,
	SampleGrad,
	SampleCmp,
	Gather,
	Fetch,
	Size,
	Load,
	Store,
}


#[derive(Debug, Copy, Clone, PartialEq)]
pub enum Expr {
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
			Expr::Texture { args, .. }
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

	pub fn have_result(&self) -> bool {
		match self {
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
