// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{
	Label, Message,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err, send_err,
};
use qwc_hir::{self as hir, ExprCategory, LangKey, LangNs, PushOkApi, Span};
use qwc_string_interner::Sid;

use crate::{
	expr_p::operator_p::low_eq, Bounds, HiddenSpace, AtomicLow, Ctx, Derive, Infer, OpUse, TypeMatch,
	VariantLow,
};


/// An operator on literal operands whose trait is checked once inference fixes their type.
pub(crate) struct OpCheck {
	/// `None` for an inherent method.
	trait_ty: Option<hir::TypeId>,
	method: Sid,
	args: Vec<hir::ExprId>,
	pos: Span,
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum Scalar {
	Int,
	Float,
	Other,
}


/// Methods bound to a `fn::<class>::<op>` key: the compiler emits the operation inline.
pub struct LangOp;

impl LangOp {
	pub fn key_of(ctx: &Ctx, item: hir::ItemId) -> Option<LangKey> {
		let key = Self::lang_key(ctx, item)?;
		(key.ns() == LangNs::Op).then_some(key)
	}

	/// The key bound to `item`, or to the template it is an instance of.
	fn lang_key(ctx: &Ctx, item: hir::ItemId) -> Option<LangKey> {
		// An instance may itself be of an instance (a generic impl's method for a hidden space)
		let mut origin = item;
		while let Some(crate::SpecInfo {
			origin: hir::SpecOrigin::Item(next),
			..
		}) = ctx.spec_of_path(ctx.get(origin).path)
		{
			origin = next;
		}
		ctx.get_krate(origin.cid()).lang_key_of(origin)
	}

	fn atomic_op(key: LangKey) -> Option<hir::AtomicOp> {
		use LangKey::*;
		use hir::AtomicOp as A;
		Some(match key {
			OpAtomicLoad => A::Load,
			OpAtomicStore => A::Store,
			OpAtomicAdd => A::Add,
			OpAtomicSub => A::Sub,
			OpAtomicMin => A::Min,
			OpAtomicMax => A::Max,
			OpAtomicAnd => A::And,
			OpAtomicOr => A::Or,
			OpAtomicXor => A::Xor,
			OpAtomicExchange => A::Exchange,
			OpAtomicCompareExchange => A::CompareExchange,
			_ => return None,
		})
	}

	/// Whether an integer of `bits` bits has the operation `key`.
	pub(crate) fn fits_width(key: LangKey, bits: u16) -> bool {
		key != LangKey::OpIntSwapBytes || bits.is_multiple_of(16)
	}

	/// Operations on the fat reference itself rather than on the value it points to.
	fn on_ref(key: LangKey) -> bool {
		use LangKey::*;
		matches!(
			key,
			OpStrLen | OpStrPtr | OpStrAsBytes | OpSliceLen | OpSlicePtr | OpSliceMutPtr
		)
	}

	/// The operation `key` on `args`, or `None` if it has no inline form.
	pub fn build(
		ctx: &mut Ctx,
		key: LangKey,
		args: &[hir::ExprId],
		ety: hir::TypeId,
		pos: Span,
	) -> Option<hir::ExprId> {
		use LangKey::*;
		use hir::ExprKind as K;
		use hir::{
			BoolConditionOp as BC, BoolLogicOp as BL, FloatArithmeticOp as FA, FloatConditionOp as FC,
			IntArithmeticOp as IA, IntConditionOp as IC, IntLogicOp as IL,
		};

		if let Some(expr) = Self::build_vec(ctx, key, args, ety, pos) {
			return expr;
		}
		// An instance of a generic `impl` may not fit the operation
		let class = Self::class(ctx, ctx.cre.get(args[0]).ety);
		let float =
			key.name().starts_with("fn::float::") || matches!(key, OpGpuFwidth | OpGpuDpdx | OpGpuDpdy);
		let int = key.name().starts_with("fn::int::") || key == OpGpuNonUniform;
		if (float && class != Scalar::Float) || (int && class != Scalar::Int) {
			return None;
		}

		let lhs = args[0];
		let rhs = args.get(1).copied();
		let flg = match key {
			OpIntSaturatingAdd | OpIntSaturatingSub | OpIntSaturatingMul => {
				hir::IntArithmeticFlg::Saturating
			}
			_ => hir::IntArithmeticFlg::Overflow,
		};

		let ia = |op| rhs.map(|rhs| K::IntArithmetic { op, flg, lhs, rhs });
		let iaa = |op| rhs.map(|rhs| K::AssignIntArithmetic { op, flg, lhs, rhs });
		let ic = |op| rhs.map(|rhs| K::IntCondition { op, lhs, rhs });
		let il = |op| rhs.map(|rhs| K::IntLogic { op, lhs, rhs });
		let ila = |op| rhs.map(|rhs| K::AssignIntLogic { op, lhs, rhs });
		let fa = |op| rhs.map(|rhs| K::FloatArithmetic { op, lhs, rhs });
		let faa = |op| rhs.map(|rhs| K::AssignFloatArithmetic { op, lhs, rhs });
		let fc = |op| rhs.map(|rhs| K::FloatCondition { op, lhs, rhs });
		let bc = |op| rhs.map(|rhs| K::BoolCondition { op, lhs, rhs });
		let bl = |op| rhs.map(|rhs| K::BoolLogic { op, lhs, rhs });

		let kind = match key {
			OpIntAdd | OpIntWrappingAdd | OpIntSaturatingAdd => ia(IA::Add),
			OpIntSub | OpIntWrappingSub | OpIntSaturatingSub => ia(IA::Sub),
			OpIntMul | OpIntWrappingMul | OpIntSaturatingMul => ia(IA::Mul),
			OpIntCheckedAdd => return Self::checked(ctx, IA::Add, lhs, rhs?, ety, pos),
			OpIntCheckedSub => return Self::checked(ctx, IA::Sub, lhs, rhs?, ety, pos),
			OpIntCheckedMul => return Self::checked(ctx, IA::Mul, lhs, rhs?, ety, pos),
			OpIntSwapBytes => Some(K::IntSwapBytes(lhs)),
			OpIntDiv => ia(IA::Div),
			OpIntRem => ia(IA::Rem),
			OpIntAddAssign => iaa(IA::Add),
			OpIntSubAssign => iaa(IA::Sub),
			OpIntMulAssign => iaa(IA::Mul),
			OpIntDivAssign => iaa(IA::Div),
			OpIntRemAssign => iaa(IA::Rem),
			OpIntEq => ic(IC::Eq),
			OpIntNe => ic(IC::Ne),
			OpIntLt => ic(IC::Lt),
			OpIntLe => ic(IC::LtEq),
			OpIntGt => ic(IC::Gt),
			OpIntGe => ic(IC::GtEq),
			OpIntBitand => il(IL::And),
			OpIntBitor => il(IL::Or),
			OpIntBitxor => il(IL::Xor),
			OpIntShl => il(IL::Shl),
			OpIntShr => il(IL::Shr),
			OpIntBitandAssign => ila(IL::And),
			OpIntBitorAssign => ila(IL::Or),
			OpIntBitxorAssign => ila(IL::Xor),
			OpIntShlAssign => ila(IL::Shl),
			OpIntShrAssign => ila(IL::Shr),
			OpIntNeg => Some(K::IntNeg(lhs)),
			OpIntNot => Some(K::IntNot(lhs)),

			OpFloatAdd => fa(FA::Add),
			OpFloatSub => fa(FA::Sub),
			OpFloatMul => fa(FA::Mul),
			OpFloatDiv => fa(FA::Div),
			OpFloatRem => fa(FA::Rem),
			OpFloatAddAssign => faa(FA::Add),
			OpFloatSubAssign => faa(FA::Sub),
			OpFloatMulAssign => faa(FA::Mul),
			OpFloatDivAssign => faa(FA::Div),
			OpFloatRemAssign => faa(FA::Rem),
			OpFloatEq => fc(FC::Eq),
			OpFloatNe => fc(FC::Ne),
			OpFloatLt => fc(FC::Lt),
			OpFloatLe => fc(FC::LtEq),
			OpFloatGt => fc(FC::Gt),
			OpFloatGe => fc(FC::GtEq),
			OpFloatNeg => Some(K::FloatNeg(lhs)),

			OpBoolEq => bc(BC::Eq),
			OpBoolNe => bc(BC::Ne),
			OpBoolBitand => bl(BL::And),
			OpBoolBitor => bl(BL::Or),
			OpBoolBitxor => bl(BL::Xor),
			OpBoolNot => Some(K::BoolNot(lhs)),

			OpCharEq | OpPtrEq | OpEnumEq | OpFlagsEq => ic(IC::Eq),
			OpCharNe | OpPtrNe | OpEnumNe | OpFlagsNe => ic(IC::Ne),
			OpCharLt | OpPtrLt => ic(IC::Lt),
			OpCharLe | OpPtrLe => ic(IC::LtEq),
			OpCharGt | OpPtrGt => ic(IC::Gt),
			OpCharGe | OpPtrGe => ic(IC::GtEq),
			OpFlagsBitand => il(IL::And),
			OpFlagsBitor => il(IL::Or),
			OpFlagsBitxor => il(IL::Xor),
			OpFlagsBitandAssign => ila(IL::And),
			OpFlagsBitorAssign => ila(IL::Or),
			OpFlagsBitxorAssign => ila(IL::Xor),
			OpFlagsNot => return Self::flags_not(ctx, lhs, ety, pos),

			OpEndianPack | OpEndianPackSwapped => {
				let val = if key == OpEndianPackSwapped {
					let val_ty = ctx.cre.get(lhs).ety;
					Self::expr(ctx, K::IntSwapBytes(lhs), val_ty, pos)
				} else {
					lhs
				};
				Some(K::CombinatedInit {
					kind: ety,
					fields: ctx.cre.extra(&[val]),
				})
			}
			OpEndianUnpack => Some(K::Field {
				target: lhs,
				idx: 0,
			}),
			OpEndianUnpackSwapped => {
				let kind = K::Field {
					target: lhs,
					idx: 0,
				};
				Some(K::IntSwapBytes(Self::expr(ctx, kind, ety, pos)))
			}

			OpIntAbs => Some(K::IntAbs(lhs)),
			OpIntMin => rhs.map(|rhs| K::IntMin(lhs, rhs)),
			OpIntMax => rhs.map(|rhs| K::IntMax(lhs, rhs)),
			OpFloatAbs => Some(K::FloatAbs(lhs)),
			OpFloatSqrt => Some(K::FloatSqrt(lhs)),
			OpFloatFloor => Some(K::FloatFn(hir::FloatFn::Floor, lhs)),
			OpFloatCeil => Some(K::FloatFn(hir::FloatFn::Ceil, lhs)),
			OpFloatSin => Some(K::FloatFn(hir::FloatFn::Sin, lhs)),
			OpFloatCos => Some(K::FloatFn(hir::FloatFn::Cos, lhs)),
			OpFloatExp => Some(K::FloatFn(hir::FloatFn::Exp, lhs)),
			OpFloatExp2 => Some(K::FloatFn(hir::FloatFn::Exp2, lhs)),
			OpFloatLog => Some(K::FloatFn(hir::FloatFn::Log, lhs)),
			OpFloatLog2 => Some(K::FloatFn(hir::FloatFn::Log2, lhs)),
			OpGpuFwidth => Some(K::FloatFn(hir::FloatFn::Fwidth, lhs)),
			OpGpuDpdx => Some(K::FloatFn(hir::FloatFn::Dpdx, lhs)),
			OpGpuDpdy => Some(K::FloatFn(hir::FloatFn::Dpdy, lhs)),
			OpGpuNonUniform => Some(K::GpuNonUniform(lhs)),
			key if Self::atomic_op(key).is_some() => Some(K::Atomic {
				op: Self::atomic_op(key)?,
				order: hir::AtomicOrdering::Relaxed,
				fail_order: hir::AtomicOrdering::Relaxed,
				args: ctx.cre.extra(args),
			}),
			OpSubgroupAdd
			| OpSubgroupMin
			| OpSubgroupMax
			| OpSubgroupAll
			| OpSubgroupAny
			| OpSubgroupBroadcastFirst
			| OpSubgroupShuffle => {
				use hir::SubgroupOp as G;
				let op = match key {
					OpSubgroupAdd => G::Add,
					OpSubgroupMin => G::Min,
					OpSubgroupMax => G::Max,
					OpSubgroupAll => G::All,
					OpSubgroupAny => G::Any,
					OpSubgroupBroadcastFirst => G::BroadcastFirst,
					_ => G::Shuffle,
				};
				Some(K::Subgroup {
					op,
					args: ctx.cre.extra(args),
				})
			}
			OpTexSample | OpTexSampleLod | OpTexSampleLodOffset | OpTexSampleGrad | OpTexSampleCmp
			| OpTexGather | OpTexFetch | OpTexSize | OpTexLoad | OpTexStore => {
				use hir::TexOp as T;
				let op = match key {
					OpTexSample => T::Sample,
					OpTexSampleLod => T::SampleLod,
					OpTexSampleLodOffset => T::SampleLodOffset,
					OpTexSampleGrad => T::SampleGrad,
					OpTexSampleCmp => T::SampleCmp,
					OpTexGather => T::Gather,
					OpTexFetch => T::Fetch,
					OpTexSize => T::Size,
					OpTexLoad => T::Load,
					_ => T::Store,
				};
				Some(K::Texture {
					op,
					args: ctx.cre.extra(args),
				})
			}
			OpFloatMin => rhs.map(|rhs| K::FloatMin(lhs, rhs)),
			OpFloatMax => rhs.map(|rhs| K::FloatMax(lhs, rhs)),
			OpIntClamp | OpFloatClamp => {
				let (lo, hi) = (rhs?, *args.get(2)?);
				let (max, min): (fn(_, _) -> _, fn(_, _) -> _) = match key {
					OpIntClamp => (K::IntMax, K::IntMin),
					_ => (K::FloatMax, K::FloatMin),
				};
				let at_least = hir::Expr {
					kind: max(lhs, lo),
					category: ExprCategory::RValue,
					pos,
					ety,
				}
				.push(ctx.cre);
				Some(min(at_least, hi))
			}

			OpStrLen | OpSliceLen => Some(K::FatPtrLen(lhs)),
			OpStrPtr | OpSlicePtr | OpSliceMutPtr => Some(K::FatPtrData(lhs)),
			OpStrAsBytes => Some(K::StrAsBytes(lhs)),
			OpSliceFromRaw => rhs.map(|len| K::SliceFromRaw { ptr: lhs, len }),

			_ => None,
		}?;

		Some(
			hir::Expr {
				kind,
				category: ExprCategory::RValue,
				pos,
				ety,
			}
			.push(ctx.cre),
		)
	}

	/// Why `key` was not emitted for `args`: a vector or matrix of the wrong components, or an
	/// operation without an inline form.
	fn not_built(
		ctx: &Ctx,
		sum: &mut Summary,
		key: LangKey,
		args: &[hir::ExprId],
		pos: Span,
	) -> Message {
		if let Some(&first) = args.first() {
			let ty = Self::unref(ctx, ctx.cre.get(first).ety);
			if Self::is_vec(ctx, ty) {
				return Message::error(
					LANG_OPERATION_X_DOES_NOT_APPLY_TO_X.args(&[key.name(), &ctx.type_name(sum, ty)]),
					Label::new_pos(pos),
				);
			}
		}
		Message::error(
			LANG_OPERATION_X_CANNOT_BE_CALLED.args(&[key.name()]),
			Label::new_pos(pos),
		)
	}

	/// The operations on vectors and matrices; `None` for the other keys.
	fn build_vec(
		ctx: &mut Ctx,
		key: LangKey,
		args: &[hir::ExprId],
		ety: hir::TypeId,
		pos: Span,
	) -> Option<Option<hir::ExprId>> {
		use LangKey::*;
		use hir::ExprKind as K;
		use hir::{FloatArithmeticOp as FA, IntArithmeticOp as IA, VecOp as V};

		let &lhs = args.first()?;
		let mut lhs = lhs;
		let mut rhs = args.get(1).copied();
		let lhs_ty = ctx.cre.get(lhs).ety;
		let is_vec = Self::is_vec(ctx, lhs_ty);
		let class = Self::class(ctx, lhs_ty);
		let flg = hir::IntArithmeticFlg::Overflow;

		// A scalar beside a vector is splatted to it
		let arith_key = matches!(
			key,
			OpVecAdd
				| OpVecSub
				| OpVecMul
				| OpVecDiv
				| OpVecRem
				| OpVecAddAssign
				| OpVecSubAssign
				| OpVecMulAssign
				| OpVecDivAssign
				| OpVecRemAssign
		);
		if arith_key && let Some(r) = rhs {
			let rhs_ty = ctx.cre.get(r).ety;
			match (is_vec, Self::is_vec(ctx, rhs_ty)) {
				(true, false) => {
					let vec_ty = Self::unref(ctx, lhs_ty);
					rhs = Some(Self::vec_math(ctx, V::Splat, &[r], vec_ty, pos));
				}
				(false, true) => lhs = Self::vec_math(ctx, V::Splat, &[lhs], rhs_ty, pos),
				_ => {}
			}
		}
		let class = if is_vec {
			class
		} else {
			Self::class(ctx, ctx.cre.get(lhs).ety)
		};

		let arith = |class, lhs, rhs, fa, ia| match class {
			Scalar::Float => Some(K::FloatArithmetic { op: fa, lhs, rhs }),
			Scalar::Int => Some(K::IntArithmetic {
				op: ia,
				flg,
				lhs,
				rhs,
			}),
			Scalar::Other => None,
		};
		let assign = |class, lhs, rhs, fa, ia| match class {
			Scalar::Float => Some(K::AssignFloatArithmetic { op: fa, lhs, rhs }),
			Scalar::Int => Some(K::AssignIntArithmetic {
				op: ia,
				flg,
				lhs,
				rhs,
			}),
			Scalar::Other => None,
		};
		let float = class == Scalar::Float;

		let kind = match key {
			OpVecAdd => arith(class, lhs, rhs?, FA::Add, IA::Add),
			OpVecSub => arith(class, lhs, rhs?, FA::Sub, IA::Sub),
			OpVecMul => arith(class, lhs, rhs?, FA::Mul, IA::Mul),
			OpVecDiv => arith(class, lhs, rhs?, FA::Div, IA::Div),
			OpVecRem => arith(class, lhs, rhs?, FA::Rem, IA::Rem),
			OpVecAddAssign => assign(class, lhs, rhs?, FA::Add, IA::Add),
			OpVecSubAssign => assign(class, lhs, rhs?, FA::Sub, IA::Sub),
			OpVecMulAssign => assign(class, lhs, rhs?, FA::Mul, IA::Mul),
			OpVecDivAssign => assign(class, lhs, rhs?, FA::Div, IA::Div),
			OpVecRemAssign => assign(class, lhs, rhs?, FA::Rem, IA::Rem),
			OpVecNeg => match class {
				Scalar::Float => Some(K::FloatNeg(lhs)),
				Scalar::Int => Some(K::IntNeg(lhs)),
				Scalar::Other => None,
			},
			OpVecSplat => Some(K::VecMath {
				op: V::Splat,
				args: ctx.cre.extra(&[lhs]),
			}),

			OpVecDot | OpVecCross | OpVecLength | OpVecNormalize | OpVecDistance | OpVecReflect
			| OpMatMulVec | OpMatVecMul | OpMatMul | OpMatTranspose => {
				let op = match key {
					OpVecDot => V::Dot,
					OpVecCross => V::Cross,
					OpVecLength => V::Length,
					OpVecNormalize => V::Normalize,
					OpVecDistance => V::Distance,
					OpVecReflect => V::Reflect,
					OpMatMulVec => V::MatTimesVec,
					OpMatVecMul => V::VecTimesMat,
					OpMatMul => V::MatTimesMat,
					_ => V::Transpose,
				};
				float.then(|| K::VecMath {
					op,
					args: ctx.cre.extra(args),
				})
			}

			OpFloatMin | OpFloatMax | OpFloatClamp if is_vec => {
				let op = match key {
					OpFloatMin => V::Min,
					OpFloatMax => V::Max,
					_ => V::Clamp,
				};
				float.then(|| K::VecMath {
					op,
					args: ctx.cre.extra(args),
				})
			}
			OpFloatToBits | OpIntBitsToFloat => {
				let from = if key == OpFloatToBits {
					Scalar::Float
				} else {
					Scalar::Int
				};
				(class == from).then(|| K::VecMath {
					op: V::Bitcast,
					args: ctx.cre.extra(&[lhs]),
				})
			}
			OpGpuPtrToBits | OpGpuPtrFromBits => Some(K::VecMath {
				op: V::Bitcast,
				args: ctx.cre.extra(&[lhs]),
			}),

			_ => return None,
		};

		Some(kind.map(|kind| {
			hir::Expr {
				kind,
				category: ExprCategory::RValue,
				pos,
				ety,
			}
			.push(ctx.cre)
		}))
	}

	fn vec_math(
		ctx: &mut Ctx,
		op: hir::VecOp,
		args: &[hir::ExprId],
		ety: hir::TypeId,
		pos: Span,
	) -> hir::ExprId {
		hir::Expr {
			kind: hir::ExprKind::VecMath {
				op,
				args: ctx.cre.extra(args),
			},
			category: ExprCategory::RValue,
			pos,
			ety,
		}
		.push(ctx.cre)
	}

	fn unref(ctx: &Ctx, ty: hir::TypeId) -> hir::TypeId {
		let ty = ctx.resolve_infer(ty);
		match ctx.get(ty).kind {
			hir::TypeKind::Ref { kind, .. } => ctx.resolve_infer(kind),
			_ => ty,
		}
	}

	fn is_vec(ctx: &Ctx, ty: hir::TypeId) -> bool {
		let ty = Self::unref(ctx, ty);
		ctx
			.lang_type_of(ty)
			.is_some_and(|key| key.vec_len().is_some() || key.mat_len().is_some())
	}

	/// Whether `ty`, or the components of the vector or matrix `ty`, are integers or floats.
	fn class(ctx: &Ctx, ty: hir::TypeId) -> Scalar {
		let ty = Self::unref(ctx, ty);
		if Self::is_vec(ctx, ty)
			&& let hir::TypeKind::ItemStruct { fields, .. } = ctx.get(ty).kind
			&& let Some(first) = ctx.get_krate(ty.cid()).extra_get(fields).next()
			&& let hir::Thing::NamedType(_, field) = *ctx.get(first)
		{
			return Self::class(ctx, field);
		}
		match ctx.get(ty).kind {
			hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(_) | hir::TypeKind::InferInt(_) => {
				Scalar::Int
			}
			hir::TypeKind::Float(_) | hir::TypeKind::InferFloat(_) => Scalar::Float,
			_ => Scalar::Other,
		}
	}

	/// `op` on integers with overflow checks, as an option of the result.
	fn checked(
		ctx: &mut Ctx,
		op: hir::IntArithmeticOp,
		lhs: hir::ExprId,
		rhs: hir::ExprId,
		ety: hir::TypeId,
		pos: Span,
	) -> Option<hir::ExprId> {
		let val_ty = VariantLow::option_inner(ctx, ety)?;
		let ty_bool = ctx.prims.ty_bool;
		let pair_ty = hir::Type {
			kind: hir::TypeKind::Tuple(ctx.cre.extra(&[val_ty, ty_bool])),
			attr: hir::TypeAttr::empty(),
			layout: hir::Layout::STATIC,
		}
		.push(ctx.cre);

		let flg = hir::IntArithmeticFlg::Checked;
		let kind = hir::ExprKind::IntArithmetic { op, flg, lhs, rhs };
		let pair = Self::expr(ctx, kind, pair_ty, pos);
		let (let_pair, pair) = Self::bind(ctx, pair, pos);
		let field = |ctx: &mut Ctx, idx, ety| {
			let kind = hir::ExprKind::Field { target: pair, idx };
			Self::expr(ctx, kind, ety, pos)
		};
		let val = field(ctx, 0, val_ty);
		let cond = field(ctx, 1, ty_bool);
		let then = VariantLow::none(ctx, ety, pos);
		let some = VariantLow::some(ctx, ety, val);
		let kind = hir::ExprKind::If {
			cond,
			then,
			elsb: Some(some),
		};
		let res = Self::expr(ctx, kind, ety, pos);
		Some(Self::block(ctx, &[let_pair], res, pos))
	}

	/// Two structs part by part, up to the first that differs.
	fn struct_eq(
		ctx: &mut Ctx,
		sum: &mut Summary,
		key: LangKey,
		args: &[hir::ExprId],
		pos: Span,
	) -> Status<hir::ExprId> {
		let ty = ctx.resolve_infer(ctx.cre.get(args[0]).ety);
		// A struct that leads to itself through a plain reference has no end.
		if ctx.cmap.open_structs.contains(&ty) {
			ret_err!(sum, Self::not_built(ctx, sum, key, args, pos));
		}
		let ty_bool = ctx.prims.ty_bool;
		let bool_of = |ctx: &mut Ctx, val| {
			let kind = hir::ExprKind::Const(hir::Const::Bool(val));
			Self::expr(ctx, kind, ty_bool, pos)
		};

		let mut binds = vec![];
		let sides = [args[0], args[1]].map(|side| Self::place_once(ctx, side, &mut binds, pos));
		let parts = Bounds::parts(ctx, ty);
		ctx.cmap.open_structs.push(ty);
		let all = (|| {
			let mut all = None;
			for (idx, &part) in parts.iter().enumerate().rev() {
				let [lhs, rhs] = sides.map(|target| {
					hir::Expr {
						kind: hir::ExprKind::Field {
							target,
							idx: idx as u32,
						},
						category: ExprCategory::LValueImm,
						pos,
						ety: part,
					}
					.push(ctx.cre)
				});
				let same = low_eq(ctx, sum, pos, lhs, rhs)?;
				all = Some(match all {
					None => same,
					Some(then) => {
						let kind = hir::ExprKind::If {
							cond: same,
							then,
							elsb: Some(bool_of(ctx, false)),
						};
						Self::expr(ctx, kind, ty_bool, pos)
					}
				});
			}
			Success(all.unwrap_or_else(|| bool_of(ctx, true)))
		})();
		ctx.cmap.open_structs.pop();
		let mut res = all?;
		if key == LangKey::OpStructNe {
			res = Self::expr(ctx, hir::ExprKind::BoolNot(res), ty_bool, pos);
		}
		if !binds.is_empty() {
			res = Self::block(ctx, &binds, res, pos);
		}
		Success(res)
	}

	/// `val` as a place that may be read more than once; what it takes to find it goes to `binds`.
	fn place_once(
		ctx: &mut Ctx,
		val: hir::ExprId,
		binds: &mut Vec<hir::ExprId>,
		pos: Span,
	) -> hir::ExprId {
		let mut at = val;
		loop {
			at = match ctx.cre.get(at).kind {
				hir::ExprKind::LocalRef(_) | hir::ExprKind::GlobalRef(_) => return val,
				hir::ExprKind::Field { target, .. }
				| hir::ExprKind::Deref(target, false)
				| hir::ExprKind::Ref(target, _) => target,
				_ => break,
			};
		}
		if ctx.cre.get(val).category == ExprCategory::RValue {
			let (decl, used) = Self::bind(ctx, val, pos);
			binds.push(decl);
			return used;
		}
		let ty = ctx.cre.get(val).ety;
		let ref_ty = HiddenSpace::ref_ty(ctx, val, ty, false);
		let refs = Self::expr(ctx, hir::ExprKind::Ref(val, false), ref_ty, pos);
		let (decl, used) = Self::bind(ctx, refs, pos);
		binds.push(decl);
		hir::Expr {
			kind: hir::ExprKind::Deref(used, false),
			category: ExprCategory::LValueImm,
			pos,
			ety: ty,
		}
		.push(ctx.cre)
	}

	/// A hidden local with the value `init`: its declaration and a use of it.
	pub(crate) fn bind(ctx: &mut Ctx, init: hir::ExprId, pos: Span) -> (hir::ExprId, hir::ExprId) {
		let ety = ctx.cre.get(init).ety;
		let local = ctx.loc.insert_hidden(ctx.sin.sid_core(), ety, pos);
		let ty_unit = ctx.prims.ty_unit;
		let decl = Self::expr(ctx, hir::ExprKind::Let { local, init }, ty_unit, pos);
		let used = hir::Expr {
			kind: hir::ExprKind::LocalRef(local),
			category: ExprCategory::LValueImm,
			pos,
			ety,
		}
		.push(ctx.cre);
		(decl, used)
	}

	pub(crate) fn block(
		ctx: &mut Ctx,
		stmt: &[hir::ExprId],
		res: hir::ExprId,
		pos: Span,
	) -> hir::ExprId {
		let ety = ctx.cre.get(res).ety;
		let stmt = ctx.cre.extra(stmt);
		let kind = hir::ExprKind::Block {
			stmt,
			expr: Some(res),
		};
		Self::expr(ctx, kind, ety, pos)
	}

	pub(crate) fn expr(
		ctx: &mut Ctx,
		kind: hir::ExprKind,
		ety: hir::TypeId,
		pos: Span,
	) -> hir::ExprId {
		hir::Expr {
			kind,
			category: ExprCategory::RValue,
			pos,
			ety,
		}
		.push(ctx.cre)
	}

	/// `!flags`: the bits are inverted and those no value defines are cleared.
	fn flags_not(
		ctx: &mut Ctx,
		val: hir::ExprId,
		ety: hir::TypeId,
		pos: Span,
	) -> Option<hir::ExprId> {
		let hir::TypeKind::ItemFlag { repr, values, .. } = ctx.get(ety).kind else {
			return None;
		};

		let mask = {
			let krate = ctx.get_krate(ety.cid());
			krate
				.extra_get(values)
				.filter_map(|id| match *krate.get(id) {
					hir::Thing::NamedConst(_, cons) => cons.int_bits(),
					_ => None,
				})
				.fold(0u128, |acc, bits| acc | bits)
		};
		let bits = match ctx.get(repr).kind {
			hir::TypeKind::Int(bits, _) => bits,
			_ => 32,
		};
		let mask = hir::Const::uint(bits, mask)?;

		let mut push = |kind| {
			hir::Expr {
				kind,
				category: ExprCategory::RValue,
				pos,
				ety,
			}
			.push(ctx.cre)
		};
		let lhs = push(hir::ExprKind::IntNot(val));
		let rhs = push(hir::ExprKind::Const(mask));
		Some(push(hir::ExprKind::IntLogic {
			op: hir::IntLogicOp::And,
			lhs,
			rhs,
		}))
	}

	/// The call of the operator method `op_fun`, which `Infer::lookup_op` found.
	pub fn call(
		ctx: &mut Ctx,
		sum: &mut Summary,
		(op_fun, op_ret): (hir::ExprId, hir::TypeId),
		args: &[hir::ExprId],
		pos: Span,
	) -> Status<hir::ExprId> {
		let (kind, ety) = match ctx.cre.get(op_fun).kind {
			hir::ExprKind::TraitMethod {
				self_ty, idx, held, ..
			} if let hir::TypeKind::DynTrait(iface_ty, _) = ctx.get(self_ty).kind => {
				let method = Bounds::dyn_methods(ctx, iface_ty)[idx as usize];
				let call = hir::ExprKind::IfaceCall {
					this: args[0],
					iface_ty,
					method_idx: idx,
					fn_ty: Bounds::dyn_fun(ctx, sum, self_ty, method),
					args: ctx.cre.extra(&args[1..]),
					held,
				};
				(call, op_ret)
			}
			_ => {
				let (callee, ety) = HiddenSpace::op_call(ctx, sum, op_fun, op_ret, args, pos)?;
				let args = ctx.cre.extra(args);
				(hir::ExprKind::Call { callee, args }, ety)
			}
		};
		hir::Expr {
			kind,
			category: ExprCategory::RValue,
			pos,
			ety,
		}
		.push_ok(ctx.cre)
	}

	/// Whether `id` is a literal, or a struct of them.
	fn is_written_out(ctx: &Ctx, id: hir::ExprId) -> bool {
		match ctx.cre.get(id).kind {
			hir::ExprKind::Const(_) => true,
			hir::ExprKind::IntNeg(val) => Self::is_written_out(ctx, val),
			hir::ExprKind::CombinatedInit { fields, .. } => {
				(ctx.cre.extra_get(fields)).all(|field| Self::is_written_out(ctx, field))
			}
			_ => false,
		}
	}

	/// A call of a method bound to an operation, emitted inline; `None` for any other callee.
	pub fn inline(
		ctx: &mut Ctx,
		sum: &mut Summary,
		callee: hir::ExprId,
		args: &[hir::ExprId],
		ety: hir::TypeId,
		pos: Span,
	) -> Status<Option<hir::ExprId>> {
		let hir::ExprKind::GlobalRef(item) = ctx.cre.get(callee).kind else {
			return Success(None);
		};
		let Some(key) = Self::key_of(ctx, item) else {
			return Success(None);
		};
		if matches!(
			key,
			LangKey::OpStrPtr
				| LangKey::OpSlicePtr
				| LangKey::OpSliceMutPtr
				| LangKey::OpSliceFromRaw
				| LangKey::OpSimdLoad
				| LangKey::OpSimdStore
				| LangKey::OpSimdLoadMasked
				| LangKey::OpSimdStoreMasked
		) && ctx.cmap.unsafe_level == 0
		{
			ret_err!(
				sum,
				Message::error(REQUIRES_UNSAFE_BLOCK, Label::new_pos(pos))
			);
		}

		let of_instruction = match key {
			LangKey::OpTexSampleLodOffset => args.get(4),
			LangKey::OpTexGather => args.get(3),
			_ => None,
		};
		if let Some(&arg) = of_instruction
			&& !Self::is_written_out(ctx, arg)
		{
			let label = Label::new_pos(ctx.cre.get(arg).pos);
			ret_err!(sum, Message::error(ARGUMENT_MUST_BE_CONSTANT, label));
		}

		if let Some(op) = Self::atomic_op(key)
			&& let Some(expr) = AtomicLow::low(ctx, sum, op, args, ety, pos)?
		{
			return Success(Some(expr));
		}

		if let Some(res) = Self::build_simd(ctx, sum, item, key, args, ety, pos)? {
			return Success(res);
		}

		if matches!(key, LangKey::OpStructEq | LangKey::OpStructNe) {
			return Self::struct_eq(ctx, sum, key, args, pos).map(Some);
		}

		match Self::build(ctx, key, args, ety, pos) {
			Some(expr) => Success(Some(expr)),
			None => ret_err!(sum, Self::not_built(ctx, sum, key, args, pos)),
		}
	}

	/// A method call `args[0].method(args[1..])` on an operation: references are read through,
	/// since the operation works on the values.
	pub fn inline_call(
		ctx: &mut Ctx,
		sum: &mut Summary,
		callee: hir::ExprId,
		args: &[hir::ExprId],
		ety: hir::TypeId,
		pos: Span,
	) -> Status<Option<hir::ExprId>> {
		let hir::ExprKind::GlobalRef(item) = ctx.cre.get(callee).kind else {
			return Success(None);
		};
		if Self::lang_key(ctx, item) == Some(LangKey::FnAtomicFence) {
			return AtomicLow::fence(ctx, sum, args[0], pos).map(Some);
		}
		if let Some(expr) = Self::builtin_fn(ctx, sum, item, args, ety, pos)? {
			return Success(Some(expr));
		}
		let Some(key) = Self::key_of(ctx, item) else {
			return Success(None);
		};
		if Self::on_ref(key) {
			return Self::inline(ctx, sum, callee, args, ety, pos);
		}

		let values: Vec<hir::ExprId> = args
			.iter()
			.map(|&arg| {
				let arg_ty = ctx.resolve_infer(ctx.cre.get(arg).ety);
				match ctx.get(arg_ty).kind {
					hir::TypeKind::Ref { kind, ism, .. } => hir::Expr {
						kind: hir::ExprKind::Deref(arg, ctx.cmap.volatile_level > 0),
						category: if ism {
							ExprCategory::LValueMut
						} else {
							ExprCategory::LValueImm
						},
						pos: ctx.cre.get(arg).pos,
						ety: kind,
					}
					.push(ctx.cre),
					_ => arg,
				}
			})
			.collect();

		Self::inline(ctx, sum, callee, &values, ety, pos)
	}

	/// Builds an inline `OpSimd*` intrinsic call declared in `libs/core/src/simd.qw`.
	///
	/// Returns `Success(None)` for non-SIMD keys, `Success(Some(None))` when lowering should be
	/// deferred until specialization, and `Success(Some(Some(expr)))` when inlined.
	fn build_simd(
		ctx: &mut Ctx,
		sum: &mut Summary,
		item: hir::ItemId,
		key: LangKey,
		args: &[hir::ExprId],
		ety: hir::TypeId,
		pos: Span,
	) -> Status<Option<Option<hir::ExprId>>> {
		use LangKey::*;
		use hir::SimdOp as S;

		let is_simd_key = matches!(
			key,
			OpSimdSplat
				| OpSimdZero
				| OpSimdLanes
				| OpSimdFromArray
				| OpSimdToArray
				| OpSimdLoad
				| OpSimdStore
				| OpSimdLoadMasked
				| OpSimdStoreMasked
				| OpSimdWhileLt
				| OpSimdEq
				| OpSimdNe
				| OpSimdLt
				| OpSimdLe
				| OpSimdGt
				| OpSimdGe
				| OpSimdSelect
				| OpSimdAny
				| OpSimdAll
				| OpSimdToBitmask
				| OpSimdFma
				| OpSimdAbs
				| OpSimdSqrt
				| OpSimdMin
				| OpSimdMax
				| OpSimdReduceSum
				| OpSimdReduceMin
				| OpSimdReduceMax
				| OpSimdReduceAnd
				| OpSimdReduceOr
				| OpSimdReduceXor
				| OpSimdExtract
				| OpSimdInsert
				| OpSimdAdd
				| OpSimdSub
				| OpSimdMul
				| OpSimdDiv
				| OpSimdRem
				| OpSimdAddSat
				| OpSimdSubSat
				| OpSimdMulSat
				| OpSimdBitAnd
				| OpSimdBitOr
				| OpSimdBitXor
				| OpSimdShl
				| OpSimdShr
				| OpSimdNeg
				| OpSimdNot
		);
		if !is_simd_key {
			return Success(None);
		}

		// Determine the target SIMD vector type (`[T *]` or `[T * N]`):
		// - For `select`, `args[1]` is the data vector (not the mask `args[0]`).
		// - For `lanes` / `while_lt`, deduce from the specialized impl's type args (`T` or `T, N`).
		// - For static constructors (`splat`, `zero`, `load`, `load_masked`, `from_array`), `ety` is the vector.
		// - Otherwise `args[0]` is the vector (or mask).
		let is_vec_ty = |ctx: &Ctx, t: hir::TypeId| {
			matches!(
				ctx.get(ctx.resolve_infer(t)).kind,
				hir::TypeKind::Vector(..) | hir::TypeKind::VScale(..)
			)
		};
		let mut is_mask = false;
		let vec_ty = if key == OpSimdSelect && args.len() >= 2 {
			ctx.resolve_infer(ctx.cre.get(args[1]).ety)
		} else if matches!(
			key,
			OpSimdSplat | OpSimdZero | OpSimdFromArray | OpSimdLoad | OpSimdLoadMasked
		) {
			ctx.resolve_infer(ety)
		} else if matches!(key, OpSimdLanes | OpSimdWhileLt) {
			let spec = ctx.spec_of_path(ctx.get(item).path);
			let Some(spec) = spec else {
				return Success(Some(None));
			};
			let elem = hir::TypeId::from_any(spec.args[0]);
			if let Some(&n_any) = spec.args.get(1) {
				let len = hir::ExprId::from_any(n_any);
				hir::Type {
					kind: hir::TypeKind::Vector(elem, len),
					layout: hir::Layout::STATIC,
					attr: hir::TypeAttr::empty(),
				}
				.push(ctx.cre)
			} else {
				ctx.tin.ty_vscale(ctx.cre, elem)
			}
		} else if let Some(&a0) = args.first() {
			let t0 = ctx.resolve_infer(ctx.cre.get(a0).ety);
			if is_vec_ty(ctx, t0) {
				t0
			} else if ctx.lang_type_of(t0) == Some(TypeSimdMask) {
				is_mask = true;
				t0
			} else {
				ctx.resolve_infer(ety)
			}
		} else {
			ctx.resolve_infer(ety)
		};

		let elem_ty = match ctx.get(vec_ty).kind {
			hir::TypeKind::Vector(e, _) | hir::TypeKind::VScale(e) => ctx.resolve_infer(e),
			_ => ctx.resolve_infer(ety),
		};
		let elem_kind = ctx.get(elem_ty).kind;
		let is_generic = matches!(elem_kind, hir::TypeKind::GenericType { .. });
		let is_int = is_generic
			|| matches!(
				elem_kind,
				hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(_)
			);
		let is_float = is_generic || matches!(elem_kind, hir::TypeKind::Float(..));
		let is_bool = is_generic || is_mask || elem_kind == hir::TypeKind::Bool;

		let invalid = |ctx: &Ctx, sum: &mut Summary| {
			Message::error(
				SIMD_INVALID_OP.args(&[key.name(), &ctx.type_name(sum, vec_ty)]),
				Label::new_pos(pos),
			)
		};

		// Direct HIR arithmetic/logic ops on vectors
		let direct_kind = match key {
			OpSimdAdd | OpSimdSub | OpSimdMul | OpSimdDiv | OpSimdRem => {
				if is_generic {
					return Success(Some(None));
				}
				if is_float {
					let fop = match key {
						OpSimdAdd => hir::FloatArithmeticOp::Add,
						OpSimdSub => hir::FloatArithmeticOp::Sub,
						OpSimdMul => hir::FloatArithmeticOp::Mul,
						OpSimdDiv => hir::FloatArithmeticOp::Div,
						OpSimdRem => hir::FloatArithmeticOp::Rem,
						_ => unreachable!(),
					};
					Some(hir::ExprKind::FloatArithmetic {
						op: fop,
						lhs: args[0],
						rhs: args[1],
					})
				} else if is_int {
					let iop = match key {
						OpSimdAdd => hir::IntArithmeticOp::Add,
						OpSimdSub => hir::IntArithmeticOp::Sub,
						OpSimdMul => hir::IntArithmeticOp::Mul,
						OpSimdDiv => hir::IntArithmeticOp::Div,
						OpSimdRem => hir::IntArithmeticOp::Rem,
						_ => unreachable!(),
					};
					Some(hir::ExprKind::IntArithmetic {
						op: iop,
						flg: hir::IntArithmeticFlg::Overflow,
						lhs: args[0],
						rhs: args[1],
					})
				} else {
					ret_err!(sum, invalid(ctx, sum));
				}
			}
			OpSimdAddSat | OpSimdSubSat | OpSimdMulSat => {
				if !is_int {
					ret_err!(sum, invalid(ctx, sum));
				}
				let iop = match key {
					OpSimdAddSat => hir::IntArithmeticOp::Add,
					OpSimdSubSat => hir::IntArithmeticOp::Sub,
					OpSimdMulSat => hir::IntArithmeticOp::Mul,
					_ => unreachable!(),
				};
				Some(hir::ExprKind::IntArithmetic {
					op: iop,
					flg: hir::IntArithmeticFlg::Saturating,
					lhs: args[0],
					rhs: args[1],
				})
			}
			OpSimdBitAnd | OpSimdBitOr | OpSimdBitXor | OpSimdShl | OpSimdShr => {
				let lop = match key {
					OpSimdBitAnd => hir::IntLogicOp::And,
					OpSimdBitOr => hir::IntLogicOp::Or,
					OpSimdBitXor => hir::IntLogicOp::Xor,
					OpSimdShl => hir::IntLogicOp::Shl,
					OpSimdShr => hir::IntLogicOp::Shr,
					_ => unreachable!(),
				};
				if !is_int && !(is_bool && matches!(key, OpSimdBitAnd | OpSimdBitOr | OpSimdBitXor)) {
					ret_err!(sum, invalid(ctx, sum));
				}
				Some(hir::ExprKind::IntLogic {
					op: lop,
					lhs: args[0],
					rhs: args[1],
				})
			}
			OpSimdNeg => {
				if is_generic {
					return Success(Some(None));
				}
				if is_float {
					Some(hir::ExprKind::FloatNeg(args[0]))
				} else if is_int {
					Some(hir::ExprKind::IntNeg(args[0]))
				} else {
					ret_err!(sum, invalid(ctx, sum));
				}
			}
			OpSimdNot => {
				if !is_int && !is_bool {
					ret_err!(sum, invalid(ctx, sum));
				}
				Some(hir::ExprKind::IntNot(args[0]))
			}
			_ => None,
		};
		if let Some(kind) = direct_kind {
			return Success(Some(Some(
				hir::Expr {
					kind,
					category: ExprCategory::RValue,
					pos,
					ety,
				}
				.push(ctx.cre),
			)));
		}

		// Validate intrinsic element restrictions
		match key {
			OpSimdSqrt if !is_float => ret_err!(sum, invalid(ctx, sum)),
			OpSimdFma | OpSimdAbs | OpSimdMin | OpSimdMax | OpSimdReduceSum | OpSimdReduceMin
			| OpSimdReduceMax
				if !is_float && !is_int =>
			{
				ret_err!(sum, invalid(ctx, sum));
			}
			OpSimdReduceAnd | OpSimdReduceOr | OpSimdReduceXor if !is_int && !is_bool => {
				ret_err!(sum, invalid(ctx, sum));
			}
			_ => {}
		}

		let simd_op = match key {
			OpSimdSplat => S::Splat,
			OpSimdZero => S::Zero,
			OpSimdLanes => S::Lanes,
			OpSimdFromArray => S::FromArray,
			OpSimdToArray => S::ToArray,
			OpSimdLoad => S::Load,
			OpSimdStore => S::Store,
			OpSimdLoadMasked => S::LoadMasked,
			OpSimdStoreMasked => S::StoreMasked,
			OpSimdWhileLt => S::WhileLt,
			OpSimdEq => S::Eq,
			OpSimdNe => S::Ne,
			OpSimdLt => S::Lt,
			OpSimdLe => S::Le,
			OpSimdGt => S::Gt,
			OpSimdGe => S::Ge,
			OpSimdSelect => S::Select,
			OpSimdAny => S::Any,
			OpSimdAll => S::All,
			OpSimdToBitmask => S::ToBitmask,
			OpSimdFma => S::Fma,
			OpSimdAbs => S::Abs,
			OpSimdSqrt => S::Sqrt,
			OpSimdMin => S::Min,
			OpSimdMax => S::Max,
			OpSimdReduceSum => S::ReduceSum,
			OpSimdReduceMin => S::ReduceMin,
			OpSimdReduceMax => S::ReduceMax,
			OpSimdReduceAnd => S::ReduceAnd,
			OpSimdReduceOr => S::ReduceOr,
			OpSimdReduceXor => S::ReduceXor,
			OpSimdExtract => S::Extract,
			OpSimdInsert => S::Insert,
			_ => unreachable!(),
		};

		let args_rng = ctx.cre.extra(args);
		Success(Some(Some(
			hir::Expr {
				kind: hir::ExprKind::Simd {
					op: simd_op,
					vec_ty,
					args: args_rng,
				},
				category: ExprCategory::RValue,
				pos,
				ety,
			}
			.push(ctx.cre),
		)))
	}

	/// A call of a function bound to `fn::size_of`, `fn::align_of` or `fn::syscall0..6`, also
	/// through one of its instances.
	fn builtin_fn(
		ctx: &mut Ctx,
		sum: &mut Summary,
		item: hir::ItemId,
		args: &[hir::ExprId],
		ety: hir::TypeId,
		pos: Span,
	) -> Status<Option<hir::ExprId>> {
		use LangKey::*;

		let Some(key) = Self::lang_key(ctx, item) else {
			return Success(None);
		};
		let spec = ctx.spec_of_path(ctx.get(item).path);
		let type_arg = || hir::TypeId::from_any(spec.as_ref().unwrap().args[0]);

		let kind = match key {
			FnSizeOf => {
				let ty = type_arg();
				if crate::TypeLow::contains_vscale(ctx, ty) {
					ret_err!(
						sum,
						Message::error(
							VSCALE_NO_STATIC_SIZE.args(&["size_of", &ctx.type_name(sum, ty)]),
							Label::new_pos(pos)
						)
					);
				}
				hir::ExprKind::SizeOf(ty)
			}
			FnAlignOf => {
				let ty = type_arg();
				if crate::TypeLow::contains_vscale(ctx, ty) {
					ret_err!(
						sum,
						Message::error(
							VSCALE_NO_STATIC_SIZE.args(&["align_of", &ctx.type_name(sum, ty)]),
							Label::new_pos(pos)
						)
					);
				}
				hir::ExprKind::AlignOf(ty)
			}
			FnTrap => hir::ExprKind::Trap,
			FnGpuDiscard => hir::ExprKind::GpuDiscard,
			FnGpuBarrier => hir::ExprKind::GpuBarrier(hir::Barrier::Workgroup),
			FnGpuStorageBarrier => hir::ExprKind::GpuBarrier(hir::Barrier::Storage),
			FnSubgroupElect => hir::ExprKind::Subgroup {
				op: hir::SubgroupOp::Elect,
				args: ctx.cre.extra(&[]),
			},
			_ if Self::gpu_builtin(key).is_some() => {
				hir::ExprKind::GpuBuiltin(Self::gpu_builtin(key).unwrap())
			}
			FnSyscall0 | FnSyscall1 | FnSyscall2 | FnSyscall3 | FnSyscall4 | FnSyscall5 | FnSyscall6 => {
				hir::ExprKind::Syscall {
					args: ctx.cre.extra(args),
				}
			}
			_ => return Success(None),
		};

		Success(Some(
			hir::Expr {
				kind,
				category: ExprCategory::RValue,
				pos,
				ety,
			}
			.push(ctx.cre),
		))
	}

	/// The built-in input a `fn::gpu::` function reads.
	pub fn gpu_builtin(key: LangKey) -> Option<hir::Builtin> {
		use LangKey::*;
		use hir::Builtin as B;
		Some(match key {
			FnGpuVertexId => B::VertexIndex,
			FnGpuInstanceId => B::InstanceIndex,
			FnGpuFragCoord => B::FragCoord,
			FnGpuFrontFacing => B::FrontFacing,
			FnGpuGlobalInvocationId => B::GlobalInvocationId,
			FnGpuLocalInvocationId => B::LocalInvocationId,
			FnGpuLocalInvocationIndex => B::LocalInvocationIndex,
			FnGpuSubgroupSize => B::SubgroupSize,
			FnGpuSubgroupInvocationId => B::SubgroupInvocationId,
			FnGpuWorkgroupId => B::WorkgroupId,
			FnGpuNumWorkgroups => B::NumWorkgroups,
			_ => return None,
		})
	}

	/// `trait_ty::method` on operands whose type is still a literal variable: the operation is
	/// emitted for the variable and the trait is checked after inference.
	pub fn literal(
		ctx: &mut Ctx,
		trait_ty: hir::TypeId,
		method: Sid,
		args: &[hir::ExprId],
		ety: impl FnOnce(&Ctx, hir::TypeId) -> hir::TypeId,
		pos: Span,
	) -> Option<hir::ExprId> {
		let lhs_ty = ctx.cre.get(args[0]).ety;
		let class = match ctx.get(ctx.resolve_infer(lhs_ty)).kind {
			hir::TypeKind::InferInt(..) => "int",
			hir::TypeKind::InferFloat(..) => "float",
			_ => return None,
		};

		for &arg in &args[1..] {
			let arg_ty = ctx.cre.get(arg).ety;
			if TypeMatch::matches(ctx, &mut Summary::new(), lhs_ty, arg_ty, pos, None).is_fail() {
				return None;
			}
		}

		let key = LangKey::parse(&format!("fn::{class}::{}", ctx.sin.str(method)))?;
		let ety = ety(ctx, lhs_ty);
		let expr = Self::build(ctx, key, args, ety, pos)?;

		ctx.cmap.op_checks.push(OpCheck {
			trait_ty: Some(trait_ty),
			method,
			args: args.to_vec(),
			pos,
		});
		Some(expr)
	}

	/// `this.method(args)` on a literal: the operation is emitted for the literal's variable and
	/// the method is checked once inference fixes its type. `Self` in the method's signature is
	/// the literal's type.
	pub fn literal_method(
		ctx: &mut Ctx,
		sum: &mut Summary,
		callee: hir::ExprId,
		this: hir::ExprId,
		user_args: &[hir::ExprId],
		pos: Span,
	) -> Status<Option<hir::ExprId>> {
		let lhs_ty = ctx.cre.get(this).ety;
		if !matches!(
			ctx.get(ctx.resolve_infer(lhs_ty)).kind,
			hir::TypeKind::InferInt(..) | hir::TypeKind::InferFloat(..)
		) {
			return Success(None);
		}
		let hir::ExprKind::GlobalRef(item) = ctx.cre.get(callee).kind else {
			return Success(None);
		};
		let Some(key) = Self::key_of(ctx, item) else {
			return Success(None);
		};
		let hir::TypeKind::Fun {
			self_kind: Some(self_ty),
			args: params,
			ret,
			..
		} = ctx.get(ctx.get(item).symbol_kind().unwrap()).kind
		else {
			return Success(None);
		};
		if params.count() as usize != user_args.len() {
			return Success(None);
		}

		let params: Vec<_> = ctx
			.extra_get(params)
			.map(|id| match *ctx.get(id) {
				hir::Thing::NamedType(_, ty) => ty,
				_ => unreachable!(),
			})
			.collect();
		let of_self = |ty: hir::TypeId| if ty == self_ty { lhs_ty } else { ty };
		for (&param, &arg) in params.iter().zip(user_args) {
			let arg_pos = ctx.cre.get(arg).pos;
			TypeMatch::matches(
				ctx,
				sum,
				of_self(param),
				ctx.cre.get(arg).ety,
				arg_pos,
				None,
			)?;
		}

		let args: Vec<_> = std::iter::once(this)
			.chain(user_args.iter().copied())
			.collect();
		let ret = Derive::subst(ctx, ret, Some(self_ty), lhs_ty);
		let Some(expr) = Self::build(ctx, key, &args, ret, pos) else {
			ret_err!(
				sum,
				Message::error(
					LANG_OPERATION_X_CANNOT_BE_CALLED.args(&[key.name()]),
					Label::new_pos(pos)
				)
			);
		};
		ctx.cmap.op_checks.push(OpCheck {
			trait_ty: None,
			method: ctx.get(item).name.unwrap(),
			args,
			pos,
		});
		Success(Some(expr))
	}

	/// Checks the operators on literal operands, now that inference fixed their types.
	pub fn check_literals(ctx: &mut Ctx, sum: &mut Summary) {
		for check in std::mem::take(&mut ctx.cmap.op_checks) {
			for &arg in &check.args {
				let arg_ty = ctx.cre.get(arg).ety;
				if let Some(prim) = ctx.prims.of_kind(ctx.get(arg_ty).kind) {
					ctx.cre.get_mut(arg).ety = prim;
				}
			}
			let lhs = check.args[0];

			let Some(trait_ty) = check.trait_ty else {
				if Infer::lookup_method(ctx, &mut Summary::new(), lhs, check.method).is_fail() {
					send_err!(
						sum,
						Message::error(
							HAS_NO_FIELD_NAMED_X.args(&[ctx.sin.str(check.method)]),
							Label::new_pos(check.pos)
						)
					);
				}
				continue;
			};

			let rhs = check.args.get(1).copied();
			let (sid, pos) = (check.method, check.pos);
			let found = Infer::lookup_op(ctx, sum, trait_ty, lhs, rhs, sid, OpUse::Value, pos);

			if found.is_fail() {
				send_err!(
					sum,
					Message::error(
						X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
							"trait",
							&ctx.type_name(sum, trait_ty),
							&ctx.type_name(sum, ctx.cre.get(lhs).ety),
						]),
						Label::new_pos(check.pos)
					)
				);
			}
		}
	}
}
