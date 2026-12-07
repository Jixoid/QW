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

use crate::{ExprId, ExprRng, ItemId, TypeId};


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

	// Float
	F16(ieee::Half),
	F32(ieee::Single),
	F64(ieee::Double),
	F128(ieee::Quad),

	// Array
	Array(TypeId, ExprRng /* must be const */),
}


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


#[derive(Debug, Copy, Clone, PartialEq, Eq, Encode, Decode)]
pub enum BuiltinMethod {
	FatLen,
	FatPtr,
	FatMutPtr,
	StrAsBytes,

	FloatAbs,
	FloatSqrt,
	FloatMin,
	FloatMax,
	FloatClamp,

	IntAbs,
	IntMin,
	IntMax,
	IntClamp,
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
	Deref(ExprId),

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
		blok: ExprId,
		elsb: Option<ExprId>,
	},

	// Route
	Return(ExprId),
	Break(Option<ExprId>),
	Continue,

	// Branch
	If {
		cond: ExprId,
		then: ExprId,
		elsb: Option<ExprId>,
	},

	// Call
	Call {
		callee: ExprId,
		args: ExprRng,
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
	},
	IfaceCall {
		this: ExprId,
		iface_ty: TypeId,
		method_idx: u32,
		fn_ty: TypeId,
		args: ExprRng,
	},
	BoundBuiltinMethod {
		this: ExprId,
		method: BuiltinMethod,
		ret_ty: TypeId,
	},
	FatPtrLen(ExprId),
	FatPtrData(ExprId),
	StrAsBytes(ExprId),
	BoundBuiltinStatic {
		ret_ty: TypeId,
		elem_ty: TypeId,
		ism: bool,
	},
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

	/// Type => Trait
	CastToTrait {
		expr: ExprId,
		target_trait: TypeId,
	},

	CastToPtr {
		expr: ExprId,
	},
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum ExprCategory {
	RValue,
	LValueMut,
	LValueImm,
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
