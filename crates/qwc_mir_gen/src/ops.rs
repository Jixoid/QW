// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


//! The names HIR gives to operations, as MIR has them.

use qwc_hir as hir;
use qwc_mir::Const;
use qwc_ops as ops;
use rustc_apfloat::Float;


pub fn int_arithmetic(op: hir::IntArithmeticOp) -> ops::IntArithmeticOp {
	use hir::IntArithmeticOp as H;
	use ops::IntArithmeticOp as O;
	match op {
		H::Add => O::Add,
		H::Sub => O::Sub,
		H::Mul => O::Mul,
		H::Div => O::Div,
		H::Rem => O::Rem,
	}
}

pub fn int_flag(op: hir::IntArithmeticFlg) -> ops::IntArithmeticFlg {
	use hir::IntArithmeticFlg as H;
	use ops::IntArithmeticFlg as O;
	match op {
		H::Overflow => O::Overflow,
		H::Checked => O::Checked,
		H::Saturating => O::Saturating,
	}
}

pub fn int_logic(op: hir::IntLogicOp) -> ops::IntLogicOp {
	use hir::IntLogicOp as H;
	use ops::IntLogicOp as O;
	match op {
		H::And => O::And,
		H::Or => O::Or,
		H::Xor => O::Xor,
		H::Shl => O::Shl,
		H::Shr => O::Shr,
	}
}

pub fn int_condition(op: hir::IntConditionOp) -> ops::IntConditionOp {
	use hir::IntConditionOp as H;
	use ops::IntConditionOp as O;
	match op {
		H::Eq => O::Eq,
		H::Ne => O::Ne,
		H::Gt => O::Gt,
		H::Lt => O::Lt,
		H::GtEq => O::GtEq,
		H::LtEq => O::LtEq,
	}
}

pub fn bool_condition(op: hir::BoolConditionOp) -> ops::IntConditionOp {
	use hir::BoolConditionOp as H;
	use ops::IntConditionOp as O;
	match op {
		H::Eq => O::Eq,
		H::Ne => O::Ne,
	}
}

pub fn bool_logic(op: hir::BoolLogicOp) -> ops::IntLogicOp {
	use hir::BoolLogicOp as H;
	use ops::IntLogicOp as O;
	match op {
		H::And => O::And,
		H::Or => O::Or,
		H::Xor => O::Xor,
	}
}

pub fn float_arithmetic(op: hir::FloatArithmeticOp) -> ops::FloatArithmeticOp {
	use hir::FloatArithmeticOp as H;
	use ops::FloatArithmeticOp as O;
	match op {
		H::Add => O::Add,
		H::Sub => O::Sub,
		H::Mul => O::Mul,
		H::Div => O::Div,
		H::Rem => O::Rem,
	}
}

pub fn float_condition(op: hir::FloatConditionOp) -> ops::FloatConditionOp {
	use hir::FloatConditionOp as H;
	use ops::FloatConditionOp as O;
	match op {
		H::Eq => O::Eq,
		H::Ne => O::Ne,
		H::Gt => O::Gt,
		H::Lt => O::Lt,
		H::GtEq => O::GtEq,
		H::LtEq => O::LtEq,
	}
}

pub fn float_fn(op: hir::FloatFn) -> ops::FloatUnaryOp {
	use hir::FloatFn as H;
	use ops::FloatUnaryOp as O;
	match op {
		H::Floor => O::Floor,
		H::Ceil => O::Ceil,
		H::Sin => O::Sin,
		H::Cos => O::Cos,
		H::Exp => O::Exp,
		H::Exp2 => O::Exp2,
		H::Log => O::Log,
		H::Log2 => O::Log2,
		H::Fwidth => O::Fwidth,
		H::Dpdx => O::Dpdx,
		H::Dpdy => O::Dpdy,
	}
}

pub fn atomic(op: hir::AtomicOp) -> ops::AtomicOp {
	use hir::AtomicOp as H;
	use ops::AtomicOp as O;
	match op {
		H::Load => O::Load,
		H::Store => O::Store,
		H::Add => O::Add,
		H::Sub => O::Sub,
		H::Min => O::Min,
		H::Max => O::Max,
		H::And => O::And,
		H::Or => O::Or,
		H::Xor => O::Xor,
		H::Exchange => O::Exchange,
		H::CompareExchange => O::CompareExchange,
	}
}

pub fn ordering(op: hir::AtomicOrdering) -> ops::AtomicOrdering {
	use hir::AtomicOrdering as H;
	use ops::AtomicOrdering as O;
	match op {
		H::Relaxed => O::Relaxed,
		H::Acquire => O::Acquire,
		H::Release => O::Release,
		H::AcqRel => O::AcqRel,
		H::SeqCst => O::SeqCst,
	}
}

pub fn subgroup(op: hir::SubgroupOp) -> ops::SubgroupOp {
	use hir::SubgroupOp as H;
	use ops::SubgroupOp as O;
	match op {
		H::Add => O::Add,
		H::Min => O::Min,
		H::Max => O::Max,
		H::All => O::All,
		H::Any => O::Any,
		H::BroadcastFirst => O::BroadcastFirst,
		H::Shuffle => O::Shuffle,
		H::Elect => O::Elect,
	}
}

pub fn barrier(op: hir::Barrier) -> ops::Barrier {
	use hir::Barrier as H;
	use ops::Barrier as O;
	match op {
		H::Workgroup => O::Workgroup,
		H::Storage => O::Storage,
	}
}

pub fn texture(op: hir::TexOp) -> ops::TexOp {
	use hir::TexOp as H;
	use ops::TexOp as O;
	match op {
		H::Sample => O::Sample,
		H::SampleLod => O::SampleLod,
		H::SampleLodOffset => O::SampleLodOffset,
		H::SampleGrad => O::SampleGrad,
		H::SampleCmp => O::SampleCmp,
		H::Gather => O::Gather,
		H::Fetch => O::Fetch,
		H::Size => O::Size,
		H::Load => O::Load,
		H::Store => O::Store,
	}
}

pub fn simd(op: hir::SimdOp) -> ops::SimdOp {
	use hir::SimdOp as H;
	use ops::SimdOp as O;
	match op {
		H::Splat => O::Splat,
		H::Zero => O::Zero,
		H::Lanes => O::Lanes,
		H::FromArray => O::FromArray,
		H::ToArray => O::ToArray,
		H::Load => O::Load,
		H::Store => O::Store,
		H::LoadMasked => O::LoadMasked,
		H::StoreMasked => O::StoreMasked,
		H::WhileLt => O::WhileLt,
		H::Eq => O::Eq,
		H::Ne => O::Ne,
		H::Lt => O::Lt,
		H::Le => O::Le,
		H::Gt => O::Gt,
		H::Ge => O::Ge,
		H::Select => O::Select,
		H::Any => O::Any,
		H::All => O::All,
		H::ToBitmask => O::ToBitmask,
		H::Fma => O::Fma,
		H::Abs => O::Abs,
		H::Sqrt => O::Sqrt,
		H::Min => O::Min,
		H::Max => O::Max,
		H::ReduceSum => O::ReduceSum,
		H::ReduceMin => O::ReduceMin,
		H::ReduceMax => O::ReduceMax,
		H::ReduceAnd => O::ReduceAnd,
		H::ReduceOr => O::ReduceOr,
		H::ReduceXor => O::ReduceXor,
		H::Extract => O::Extract,
		H::Insert => O::Insert,
	}
}

pub fn builtin(op: hir::Builtin) -> ops::Builtin {
	use hir::Builtin as H;
	use ops::Builtin as O;
	match op {
		H::Position => O::Position,
		H::PointSize => O::PointSize,
		H::VertexIndex => O::VertexIndex,
		H::InstanceIndex => O::InstanceIndex,
		H::FragCoord => O::FragCoord,
		H::FrontFacing => O::FrontFacing,
		H::FragDepth => O::FragDepth,
		H::SampleIndex => O::SampleIndex,
		H::GlobalInvocationId => O::GlobalInvocationId,
		H::LocalInvocationId => O::LocalInvocationId,
		H::LocalInvocationIndex => O::LocalInvocationIndex,
		H::WorkgroupId => O::WorkgroupId,
		H::NumWorkgroups => O::NumWorkgroups,
		H::SubgroupSize => O::SubgroupSize,
		H::SubgroupInvocationId => O::SubgroupInvocationId,
	}
}

pub fn stage(op: hir::ShaderStage) -> ops::ShaderStage {
	use hir::ShaderStage as H;
	use ops::ShaderStage as O;
	match op {
		H::Vertex => O::Vertex,
		H::Fragment => O::Fragment,
		H::Compute => O::Compute,
	}
}

pub fn interpolation(op: hir::Interpolation) -> ops::Interpolation {
	use hir::Interpolation as H;
	use ops::Interpolation as O;
	match op {
		H::Smooth => O::Smooth,
		H::Flat => O::Flat,
		H::NoPerspective => O::NoPerspective,
	}
}

/// `None` for `Splat`, which repeats its argument.
pub fn math(op: hir::VecOp) -> Option<ops::MathOp> {
	use hir::VecOp as H;
	use ops::MathOp as O;
	Some(match op {
		H::Splat => return None,
		H::Dot => O::Dot,
		H::Cross => O::Cross,
		H::Length => O::Length,
		H::Normalize => O::Normalize,
		H::Distance => O::Distance,
		H::Reflect => O::Reflect,
		H::Min => O::Min,
		H::Max => O::Max,
		H::Clamp => O::Clamp,
		H::MatTimesVec => O::MatTimesVec,
		H::VecTimesMat => O::VecTimesMat,
		H::MatTimesMat => O::MatTimesMat,
		H::Transpose => O::Transpose,
		H::Bitcast => O::Bitcast,
	})
}

/// A constant without parts.
pub fn constant(val: hir::Const) -> Const {
	use hir::Const as C;
	let int = |bits: u16| Const::Int {
		bits,
		val: val.int_bits().unwrap(),
	};
	match val {
		C::Unit => Const::Unit,
		C::Bool(val) => Const::Bool(val),
		C::Char(val) => Const::Int {
			bits: 32,
			val: (val as u32).into(),
		},
		C::Str(val) => Const::Str(val),
		C::U8(_) | C::I8(_) => int(8),
		C::U16(_) | C::I16(_) => int(16),
		C::U32(_) | C::I32(_) => int(32),
		C::U64(_) | C::I64(_) => int(64),
		C::U128(_) | C::I128(_) => int(128),
		C::Int { bits, .. } => int(bits),
		C::F16(val) => Const::Float(val.to_bits()),
		C::F32(val) => Const::Float(val.to_bits()),
		C::F64(val) => Const::Float(val.to_bits()),
		C::F128(val) => Const::Float(val.to_bits()),
		C::Array(..) => unreachable!("has parts"),
	}
}
