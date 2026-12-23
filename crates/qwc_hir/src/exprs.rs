// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::Span;
use qwc_serial_macro::{Decode, Encode};
use qwc_string_interner::Sid;
use rustc_apfloat::ieee;

use crate::{ExprId, ExprRng, ItemId, Krate, TypeId};


#[derive(Debug, Copy, Clone, PartialEq, Encode, Decode)]
pub enum Const {
	// ZST
	Unit,

	// Primitive
	Bool(bool),
	Str(Sid),
	Char(char),

	// Integer
	U8(u8),
	U16(u16),
	U32(u32),
	U64(u64),
	U128(u128),

	I8(i8),
	I16(i16),
	I32(i32),
	I64(i64),
	I128(i128),

	/// An integer of any other width, as its two's complement bits.
	Int {
		bits: u16,
		signed: bool,
		val: u128,
	},

	// Float
	F16(ieee::Half),
	F32(ieee::Single),
	F64(ieee::Double),
	F128(ieee::Quad),

	// Array
	Array(TypeId, ExprRng /* must be const */),
}

impl Const {
	/// The unsigned integer `val` of `bits` bits, if it fits.
	pub fn uint(bits: u16, val: u128) -> Option<Self> {
		if bits < 128 && val >> bits != 0 {
			return None;
		}
		Some(match bits {
			8 => Const::U8(val as u8),
			16 => Const::U16(val as u16),
			32 => Const::U32(val as u32),
			64 => Const::U64(val as u64),
			128 => Const::U128(val),
			_ => Const::Int {
				bits,
				signed: false,
				val,
			},
		})
	}

	/// The integer `val` of `bits` bits, if it fits.
	pub fn int(bits: u16, signed: bool, val: i128) -> Option<Self> {
		if !signed {
			return Self::uint(bits, u128::try_from(val).ok()?);
		}
		let unused = 128 - bits as u32;
		if (val << unused) >> unused != val {
			return None;
		}
		Some(match bits {
			8 => Const::I8(val as i8),
			16 => Const::I16(val as i16),
			32 => Const::I32(val as i32),
			64 => Const::I64(val as i64),
			128 => Const::I128(val),
			_ => Const::Int {
				bits,
				signed: true,
				val: (val as u128) << unused >> unused,
			},
		})
	}

	/// The two's complement bits of an integer.
	pub fn int_bits(self) -> Option<u128> {
		Some(match self {
			Const::U8(v) => v as u128,
			Const::U16(v) => v as u128,
			Const::U32(v) => v as u128,
			Const::U64(v) => v as u128,
			Const::U128(v) => v,
			Const::I8(v) => v as u8 as u128,
			Const::I16(v) => v as u16 as u128,
			Const::I32(v) => v as u32 as u128,
			Const::I64(v) => v as u64 as u128,
			Const::I128(v) => v as u128,
			Const::Int { val, .. } => val,
			_ => return None,
		})
	}

	/// The value of a `Const::Int`.
	pub fn sign_extend(bits: u16, signed: bool, val: u128) -> i128 {
		let unused = 128 - bits as u32;
		if signed {
			((val << unused) as i128) >> unused
		} else {
			val as i128
		}
	}
}


/// Identifies a loop inside a crate. `break` and `continue` name the loop they leave
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub struct LoopId(pub u32);


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum IntArithmeticFlg {
	Overflow,
	Checked,
	Saturating,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum IntArithmeticOp {
	Add,
	Sub,
	Mul,
	Div,
	Rem,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum IntConditionOp {
	Eq,
	Ne,
	Gt,
	Lt,
	GtEq,
	LtEq,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum IntLogicOp {
	And,
	Or,
	Xor,
	Shl,
	Shr,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum FloatArithmeticOp {
	Add,
	Sub,
	Mul,
	Div,
	Rem,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum FloatConditionOp {
	Eq,
	Ne,
	Gt,
	Lt,
	GtEq,
	LtEq,
}


/// Vector and matrix operations; the operands are instances of the `type::vecN` / `type::matN`
/// types and their scalars.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum VecOp {
	/// A vector with every component set to one scalar.
	Splat,
	Dot,
	Cross,
	Length,
	Normalize,
	Distance,
	Reflect,
	Min,
	Max,
	Clamp,
	MatTimesVec,
	VecTimesMat,
	MatTimesMat,
	Transpose,
	/// The same bits as another type of the same size.
	Bitcast,
}


/// How an atomic operation orders the accesses around it, as in C++.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum AtomicOrdering {
	Relaxed,
	Acquire,
	Release,
	AcqRel,
	SeqCst,
}

impl AtomicOrdering {
	pub const ALL: [Self; 5] = [
		Self::Relaxed,
		Self::Acquire,
		Self::Release,
		Self::AcqRel,
		Self::SeqCst,
	];
}

/// An atomic operation on the memory of its first argument, which `args` reaches as a place in
/// GPU dialects and through a reference elsewhere.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum AtomicOp {
	Load,
	/// `(value)`
	Store,
	/// The read-modify-write operations take `(value)` and give the old value.
	Add,
	Sub,
	Min,
	Max,
	And,
	Or,
	Xor,
	Exchange,
	/// `(expected, new)`: writes `new` if the value is `expected`; gives the old value.
	CompareExchange,
}

/// An operation across the invocations of a subgroup, on its first argument.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum SubgroupOp {
	Add,
	Min,
	Max,
	/// Whether the condition holds for every active invocation.
	All,
	/// Whether the condition holds for some active invocation.
	Any,
	/// The value of the active invocation with the lowest id.
	BroadcastFirst,
	/// `(id)`: the value of invocation `id`.
	Shuffle,
	/// Whether this is the active invocation with the lowest id; takes no argument.
	Elect,
}

/// A barrier for the invocations of a compute workgroup.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum Barrier {
	/// Waits for the workgroup and makes its writes to workgroup memory visible.
	Workgroup,
	/// As `Workgroup`, for buffer memory too.
	Storage,
}

/// An operation on a texture or storage image, its first argument.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum TexOp {
	/// `(uv)`, with the level of detail from the derivatives; fragment shaders only.
	Sample,
	/// `(uv, lod)`
	SampleLod,
	/// `(uv, lod, offset)`, with a constant texel offset.
	SampleLodOffset,
	/// `(uv, ddx, ddy)`
	SampleGrad,
	/// `(uv, reference)`: the comparison of the texels with `reference`; fragment shaders only.
	SampleCmp,
	/// `(uv, component)`: one component of the four texels around `uv`.
	Gather,
	/// `(texel, lod)`
	Fetch,
	/// `(lod)` for a texture, `()` for a storage image.
	Size,
	/// `(texel)`
	Load,
	/// `(texel, value)`
	Store,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum FloatFn {
	Floor,
	Ceil,
	Sin,
	Cos,
	Exp,
	Exp2,
	Log,
	Log2,
	/// `|dpdx| + |dpdy|`; fragment shaders only, like the two below.
	Fwidth,
	Dpdx,
	Dpdy,
}


/// Portable SIMD operation on `[T * N]` or `[T *]`.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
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

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum BoolConditionOp {
	Eq,
	Ne,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum BoolLogicOp {
	And,
	Or,
	Xor,
}


#[derive(Debug, Copy, Clone, PartialEq, Encode, Decode)]
pub enum ExprKind {
	GenericExpr {
		generic: ItemId,
		idx: u32,
	},
	GenericRaw {
		generic: ItemId,
		kind: ExprId,
	},
	Error,

	// Const
	Const(Const),

	// Addr
	Ref(ExprId, bool /* ism */),
	Deref(ExprId, bool),

	// Ref
	GlobalRef(ItemId),
	LocalRef(u32),

	// Variable
	Let {
		local: u32,
		init: ExprId,
	},

	// Code
	Block {
		stmt: ExprRng,
		expr: Option<ExprId>,
	},
	/// A block whose loads and stores through references and pointers are volatile.
	// TypeOf
	TypeOf {
		kind: TypeId,
	},
	SizeOf(TypeId),
	AlignOf(TypeId),

	// Assign
	Assign {
		lhs: ExprId,
		rhs: ExprId,
	},

	// Loop
	Loop {
		id: LoopId,
		blok: ExprId,
		elsb: Option<ExprId>,
	},

	// Route
	Return(ExprId),
	Break {
		target: LoopId,
		val: Option<ExprId>,
	},
	Continue {
		target: LoopId,
	},
	/// Stops the program.
	Trap,

	// Branch
	If {
		cond: ExprId,
		then: ExprId,
		elsb: Option<ExprId>,
	},

	/// A system call; `args[0]` is the call number.
	Syscall {
		args: ExprRng,
	},

	// Call
	Call {
		callee: ExprId,
		args: ExprRng,
	},

	/// The method `idx` of `trait_ty` for a `self_ty` that depends on a type parameter; an
	/// instance names the method of the impl instead.
	TraitMethod {
		self_ty: TypeId,
		trait_ty: TypeId,
		idx: u32,
		/// As `ItemAttr::ReturnsHeld`.
		held: bool,
	},
	BoundSelfMethod {
		callee: ExprId,
		this: ExprId,
	},
	BoundIfaceMethod {
		this: ExprId,
		iface_ty: TypeId,
		method_idx: u32,
		fn_ty: TypeId,
		/// As `ItemAttr::ReturnsHeld`.
		held: bool,
	},
	IfaceCall {
		this: ExprId,
		iface_ty: TypeId,
		method_idx: u32,
		fn_ty: TypeId,
		args: ExprRng,
		held: bool,
	},
	/// A value of a variant type: case `case` with its payload.
	VariantNew {
		case: u32,
		payload: ExprId,
	},
	/// The constructor of a case that carries a payload; only called.
	VariantCtor {
		case: u32,
	},
	/// Whether `val` is case `case`.
	VariantIs {
		val: ExprId,
		case: u32,
	},
	/// The payload of `val`, which must be case `case`.
	VariantPayload {
		val: ExprId,
		case: u32,
	},

	FatPtrLen(ExprId),
	FatPtrData(ExprId),
	StrAsBytes(ExprId),
	SliceFromRaw {
		ptr: ExprId,
		len: ExprId,
	},

	// Field
	Field {
		target: ExprId,
		idx: u32,
	},
	Index {
		target: ExprId,
		index: ExprId,
		volatile: bool,
		/// Whether an index past the end stops the program.
		checked: bool,
	},
	CombinatedInit {
		kind: TypeId,
		fields: ExprRng,
	},

	// Integer
	IntArithmetic {
		op: IntArithmeticOp,
		flg: IntArithmeticFlg,
		lhs: ExprId,
		rhs: ExprId,
	},
	AssignIntArithmetic {
		op: IntArithmeticOp,
		flg: IntArithmeticFlg,
		lhs: ExprId,
		rhs: ExprId,
	},

	IntCondition {
		op: IntConditionOp,
		lhs: ExprId,
		rhs: ExprId,
	},

	IntLogic {
		op: IntLogicOp,
		lhs: ExprId,
		rhs: ExprId,
	},
	AssignIntLogic {
		op: IntLogicOp,
		lhs: ExprId,
		rhs: ExprId,
	},

	IntNeg(ExprId),
	IntNot(ExprId),
	IntSwapBytes(ExprId),
	IntAbs(ExprId),
	IntMin(ExprId, ExprId),
	IntMax(ExprId, ExprId),

	// Floating
	FloatArithmetic {
		op: FloatArithmeticOp,
		lhs: ExprId,
		rhs: ExprId,
	},
	AssignFloatArithmetic {
		op: FloatArithmeticOp,
		lhs: ExprId,
		rhs: ExprId,
	},

	FloatCondition {
		op: FloatConditionOp,
		lhs: ExprId,
		rhs: ExprId,
	},

	FloatNeg(ExprId),
	FloatAbs(ExprId),
	FloatSqrt(ExprId),
	FloatFn(FloatFn, ExprId),
	/// The value of a built-in input of the shader stage.
	GpuBuiltin(crate::Builtin),
	/// Ends the invocation of a fragment shader without writing its outputs.
	GpuDiscard,
	/// A value that may differ between the invocations of a draw or dispatch, to index arrays
	/// of descriptors with.
	GpuNonUniform(ExprId),
	GpuBarrier(Barrier),
	Atomic {
		op: AtomicOp,
		order: AtomicOrdering,
		/// The order of a `CompareExchange` that writes nothing.
		fail_order: AtomicOrdering,
		args: ExprRng,
	},
	AtomicFence(AtomicOrdering),
	Subgroup {
		op: SubgroupOp,
		args: ExprRng,
	},
	VecMath {
		op: VecOp,
		args: ExprRng,
	},
	Texture {
		op: TexOp,
		args: ExprRng,
	},
	FloatMin(ExprId, ExprId),
	FloatMax(ExprId, ExprId),

	// Bool
	BoolCondition {
		op: BoolConditionOp,
		lhs: ExprId,
		rhs: ExprId,
	},
	BoolLogic {
		op: BoolLogicOp,
		lhs: ExprId,
		rhs: ExprId,
	},
	BoolNot(ExprId),

	// Cast
	/// Primitive integer cast (x as i64, etc.)
	IntCast(ExprId),
	FloatCast(ExprId),

	IntToFloatCast(ExprId),
	FloatToIntCast(ExprId),

	/// &Type => &Iface
	CastToIfaceRef {
		ref_of_expr: ExprId,
		ref_of_type: TypeId,
		target_iface: TypeId,
	},

	/// &[T; N] => &[T]
	CastToSlice(ExprId),

	/// Type => Trait
	CastToTrait {
		expr: ExprId,
		target_trait: TypeId,
	},

	CastToPtr {
		expr: ExprId,
	},

	/// Portable SIMD operation on `[T * N]` or `[T *]`.
	Simd {
		op: SimdOp,
		vec_ty: TypeId,
		args: ExprRng,
	},

	/// `[a, b; N]`: `items` are evaluated once and copied `count` times. `count` is a `u64`
	/// constant unless it depends on a value parameter.
	Repeat {
		items: ExprRng,
		count: ExprId,
	},
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum ExprCategory {
	RValue,
	LValueMut,
	LValueImm,
}

impl ExprKind {
	/// Calls `f` for every expression this one directly contains. `cre` is the crate that owns
	/// the expression (its ranges point into that crate).
	pub fn for_each_child(&self, cre: &Krate, mut f: impl FnMut(ExprId)) {
		use ExprKind::*;

		let rng = |rng: ExprRng, f: &mut dyn FnMut(ExprId)| {
			for id in cre.extra_get(rng) {
				f(id);
			}
		};

		match *self {
			GenericExpr { .. }
			| Error
			| Trap
			| VariantCtor { .. }
			| GlobalRef(..)
			| LocalRef(..)
			| TraitMethod { .. }
			| TypeOf { .. }
			| SizeOf(..)
			| AlignOf(..)
			| GpuBuiltin(..)
			| GpuDiscard
			| GpuBarrier(..)
			| AtomicFence(..)
			| Continue { .. }
			| BoundIfaceMethod { .. } => {}

			Const(self::Const::Array(_, items)) => rng(items, &mut f),
			Const(..) => {}

			GenericRaw { kind: x, .. }
			| Ref(x, _)
			| Deref(x, _)
			| Let { init: x, .. }
			| Return(x)
			| FatPtrLen(x)
			| FatPtrData(x)
			| StrAsBytes(x)
			| Field { target: x, .. }
			| IntNeg(x)
			| IntNot(x)
			| IntSwapBytes(x)
			| IntAbs(x)
			| FloatNeg(x)
			| FloatAbs(x)
			| FloatSqrt(x)
			| FloatFn(_, x)
			| GpuNonUniform(x)
			| VariantNew { payload: x, .. }
			| VariantIs { val: x, .. }
			| VariantPayload { val: x, .. }
			| BoolNot(x)
			| IntCast(x)
			| FloatCast(x)
			| IntToFloatCast(x)
			| FloatToIntCast(x)
			| CastToIfaceRef { ref_of_expr: x, .. }
			| CastToSlice(x)
			| CastToTrait { expr: x, .. }
			| CastToPtr { expr: x } => f(x),

			Assign { lhs: a, rhs: b }
			| BoundSelfMethod { callee: a, this: b }
			| SliceFromRaw { ptr: a, len: b }
			| Index {
				target: a,
				index: b,
				..
			}
			| IntArithmetic { lhs: a, rhs: b, .. }
			| AssignIntArithmetic { lhs: a, rhs: b, .. }
			| IntCondition { lhs: a, rhs: b, .. }
			| IntLogic { lhs: a, rhs: b, .. }
			| AssignIntLogic { lhs: a, rhs: b, .. }
			| IntMin(a, b)
			| IntMax(a, b)
			| FloatArithmetic { lhs: a, rhs: b, .. }
			| AssignFloatArithmetic { lhs: a, rhs: b, .. }
			| FloatCondition { lhs: a, rhs: b, .. }
			| FloatMin(a, b)
			| FloatMax(a, b)
			| BoolCondition { lhs: a, rhs: b, .. }
			| BoolLogic { lhs: a, rhs: b, .. } => {
				f(a);
				f(b);
			}

			Block { stmt, expr } => {
				rng(stmt, &mut f);
				if let Some(x) = expr {
					f(x);
				}
			}

			Loop { blok, elsb, .. } => {
				f(blok);
				if let Some(x) = elsb {
					f(x);
				}
			}

			Break { val, .. } => {
				if let Some(x) = val {
					f(x);
				}
			}

			If { cond, then, elsb } => {
				f(cond);
				f(then);
				if let Some(x) = elsb {
					f(x);
				}
			}

			Call { callee, args } => {
				f(callee);
				rng(args, &mut f);
			}

			Syscall { args } | Simd { args, .. } => rng(args, &mut f),

			Repeat { items, count } => {
				rng(items, &mut f);
				f(count);
			}

			IfaceCall { this, args, .. } => {
				f(this);
				rng(args, &mut f);
			}

			CombinatedInit { fields, .. }
			| VecMath { args: fields, .. }
			| Atomic { args: fields, .. }
			| Subgroup { args: fields, .. }
			| Texture { args: fields, .. } => rng(fields, &mut f),
		}
	}
}


impl ExprCategory {
	pub fn lvalue(ism: bool) -> Self {
		if ism {
			ExprCategory::LValueMut
		} else {
			ExprCategory::LValueImm
		}
	}

	pub fn is_lvalue(&self) -> bool {
		matches!(self, ExprCategory::LValueImm | ExprCategory::LValueMut)
	}
}


#[derive(Debug, Copy, Clone, PartialEq, Encode, Decode)]
pub struct Expr {
	pub kind: ExprKind,
	pub category: ExprCategory,
	pub pos: Span,

	/// Evaluated Type
	pub ety: TypeId,
}
