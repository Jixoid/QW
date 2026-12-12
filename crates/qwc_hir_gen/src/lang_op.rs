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

use crate::{Ctx, Infer, TypeMatch};


/// An operator on literal operands whose trait is checked once inference fixes their type.
pub(crate) struct OpCheck {
	/// `None` for an inherent method.
	trait_ty: Option<hir::TypeId>,
	method: Sid,
	args: Vec<hir::ExprId>,
	pos: Span,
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
		let origin = match ctx.spec_of_path(ctx.get(item).path) {
			Some(crate::SpecInfo {
				origin: hir::SpecOrigin::Item(origin),
				..
			}) => origin,
			_ => item,
		};
		ctx.get_krate(origin.cid()).lang_key_of(origin)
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

		let lhs = args[0];
		let rhs = args.get(1).copied();
		let flg = hir::IntArithmeticFlg::Overflow;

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
			OpIntAdd => ia(IA::Add),
			OpIntSub => ia(IA::Sub),
			OpIntMul => ia(IA::Mul),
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

			OpIntAbs => Some(K::IntAbs(lhs)),
			OpIntMin => rhs.map(|rhs| K::IntMin(lhs, rhs)),
			OpIntMax => rhs.map(|rhs| K::IntMax(lhs, rhs)),
			OpFloatAbs => Some(K::FloatAbs(lhs)),
			OpFloatSqrt => Some(K::FloatSqrt(lhs)),
			OpFloatFloor => Some(K::FloatFn(hir::FloatFn::Floor, lhs)),
			OpFloatCeil => Some(K::FloatFn(hir::FloatFn::Ceil, lhs)),
			OpFloatSin => Some(K::FloatFn(hir::FloatFn::Sin, lhs)),
			OpFloatCos => Some(K::FloatFn(hir::FloatFn::Cos, lhs)),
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
					hir::Thing::NamedConst(_, cons) => Some(match cons {
						hir::Const::U8(v) => v as u128,
						hir::Const::U16(v) => v as u128,
						hir::Const::U32(v) => v as u128,
						hir::Const::U64(v) => v as u128,
						hir::Const::U128(v) => v,
						_ => 0,
					}),
					_ => None,
				})
				.fold(0u128, |acc, bits| acc | bits)
		};
		let mask = match ctx.get(repr).kind {
			hir::TypeKind::Int(8, false) => hir::Const::U8(mask as u8),
			hir::TypeKind::Int(16, false) => hir::Const::U16(mask as u16),
			hir::TypeKind::Int(64, false) => hir::Const::U64(mask as u64),
			hir::TypeKind::Int(128, false) => hir::Const::U128(mask),
			_ => hir::Const::U32(mask as u32),
		};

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
			LangKey::OpStrPtr | LangKey::OpSlicePtr | LangKey::OpSliceMutPtr | LangKey::OpSliceFromRaw
		) && ctx.cmap.unsafe_level == 0
		{
			ret_err!(
				sum,
				Message::error(REQUIRES_UNSAFE_BLOCK, Label::new_pos(pos))
			);
		}

		match Self::build(ctx, key, args, ety, pos) {
			Some(expr) => Success(Some(expr)),
			None => ret_err!(
				sum,
				Message::error(
					LANG_OPERATION_X_CANNOT_BE_CALLED.args(&[key.name()]),
					Label::new_pos(pos)
				)
			),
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
		if let Some(expr) = Self::builtin_fn(ctx, item, args, ety, pos) {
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
						kind: hir::ExprKind::Deref(arg),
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

	/// A call of a function bound to `fn::size_of`, `fn::align_of` or `fn::syscall0..6`, also
	/// through one of its instances.
	fn builtin_fn(
		ctx: &mut Ctx,
		item: hir::ItemId,
		args: &[hir::ExprId],
		ety: hir::TypeId,
		pos: Span,
	) -> Option<hir::ExprId> {
		use LangKey::*;

		let key = Self::lang_key(ctx, item)?;
		let spec = ctx.spec_of_path(ctx.get(item).path);
		let type_arg = || hir::TypeId::from_any(spec.as_ref().unwrap().args[0]);

		let kind = match key {
			FnSizeOf => hir::ExprKind::SizeOf(type_arg()),
			FnAlignOf => hir::ExprKind::AlignOf(type_arg()),
			FnSyscall0 | FnSyscall1 | FnSyscall2 | FnSyscall3 | FnSyscall4 | FnSyscall5 | FnSyscall6 => {
				hir::ExprKind::Syscall {
					args: ctx.cre.extra(args),
				}
			}
			_ => return None,
		};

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
		let Some(expr) = Self::build(ctx, key, &args, of_self(ret), pos) else {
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

			let found = match check.args.get(1) {
				Some(&rhs) => {
					Infer::lookup_method_with_trait(ctx, sum, trait_ty, lhs, rhs, check.method, check.pos)
				}
				None => {
					Infer::lookup_method_with_trait_unary(ctx, sum, trait_ty, lhs, check.method, check.pos)
				}
			};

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
