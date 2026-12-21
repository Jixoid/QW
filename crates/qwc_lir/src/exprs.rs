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

	I8(u8),
	I16(u16),
	I32(u32),
	I64(u64),
	I128(u128),

	F16(ieee::Half),
	F32(ieee::Single),
	F64(ieee::Double),
	F128(ieee::Quad),

	Array { kind: TypeId, rng: ValueRng },
	Struct { kind: TypeId, rng: ValueRng },

	Str(Sid),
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
	},
	HeapLoad {
		target: Value,
		kind: TypeId,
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
		kind: TypeId,
		ptr: Value,
		args: ValueRng,
	},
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
}

impl Expr {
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
		}
	}
}


#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Inst {
	pub kind: Expr,
	pub dest: Option<SSA>,
}
