// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


//! The operations and names that MIR and LIR share.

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

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Barrier {
	Workgroup,
	Storage,
}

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


#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum SymbolStat {
	Private,  // Private, only in module
	Internal, // Inter-Modules
	Export,
	/// An exported instance of a generic. Other crates may have the same one.
	Shared,
	Import,
	/// Held by another crate; this one knows what it is, so that a call can be replaced with it.
	Copy,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum ShaderStage {
	Vertex,
	Fragment,
	Compute,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum Builtin {
	Position,
	PointSize,
	VertexIndex,
	InstanceIndex,
	FragCoord,
	FrontFacing,
	FragDepth,
	SampleIndex,
	GlobalInvocationId,
	LocalInvocationId,
	LocalInvocationIndex,
	WorkgroupId,
	NumWorkgroups,
	SubgroupSize,
	SubgroupInvocationId,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum IoKind {
	Location(u32),
	Builtin(Builtin),
	PushConstant,
	/// A buffer bound to a descriptor; `writable` unless taken by a shared reference.
	Resource {
		group: u32,
		binding: u32,
		writable: bool,
	},
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum Interpolation {
	Smooth,
	Flat,
	NoPerspective,
}

/// Where an entry point takes or puts a pipeline value.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum IoSlot {
	Param(u32),
	Ret,
	/// A field of the struct the entry point returns.
	RetField(u32),
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct IoValue<Ty> {
	pub slot: IoSlot,
	pub ty: Ty,
	pub kind: IoKind,
	pub interp: Interpolation,
	pub invariant: bool,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum SimdTier {
	Sse2,
	Avx2,
	Avx512,
}
