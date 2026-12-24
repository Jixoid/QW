// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use itertools::{Itertools, izip};
use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err, send_err,
};
use qwc_hir::{self as hir, ExprCategory, LangKey, PushOkApi};
use qwc_ast::{self as ast, Ident, PropAccessor};
use qwc_string_interner::Sid;
use rustc_hash::FxHashMap;

use super::helper;
use super::named_p::NamedArgs;
use super::pattern_p::{PatLow, Place, Root, Step};
use super::prop_p::PropLow;
use crate::{
	GenericImpl, Ctx, ExprLow, HiddenSpace, LangOp, TypeMatch,
	expr_p::{Coerce, const_p},
	FunCtx, Infer, OpUse, Privacy, Specialization, TypeHint,
};


// Binary
#[allow(clippy::too_many_arguments)]
pub fn low_binary(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	op: ast::BinaryOp,
	lhs: ast::ExprId,
	rhs: ast::ExprId,
	want: Option<hir::TypeId>,
) -> Status<hir::ExprId> {
	let lhs = ExprLow::low(ctx, fctx, sum, lhs)?;
	use ast::BinaryOp::*;

	// `found == Ok(2)`: the case is one of the type it is compared with.
	let lhs_ty = ctx.cre.get(lhs).ety;
	let is_variant = matches!(ctx.get(lhs_ty).kind, hir::TypeKind::ItemVariant { .. });
	let compared = (matches!(op, Eq | Ne) && is_variant).then_some(lhs_ty);
	let rhs = ExprLow::low_as(ctx, fctx, sum, rhs, compared)?;

	err_bypass!(ctx, it.pos, lhs, rhs);

	let ex = match op {
		// Arithmetic
		Add | Sub | Mul | Div | Rem => low_binary_arithmetic(ctx, sum, it, op, lhs, rhs)?,
		AddSat | SubSat | MulSat => low_binary_saturating(ctx, sum, it, op, lhs, rhs)?,

		Gt | Lt | GtEq | LtEq | Eq | Ne => low_binary_condition(ctx, sum, it, op, lhs, rhs)?,

		And | Or | Xor => low_binary_logic(ctx, sum, it, op, lhs, rhs)?,

		BitAnd | BitOr | BitXor | Shl | Shr => low_binary_bit(ctx, sum, it, op, lhs, rhs)?,

		Overlap => low_binary_overlap(ctx, sum, it, lhs, rhs)?,

		Range | RangeEq => low_range_of(ctx, sum, it, lhs, rhs, want, ctx.prims.ty_i32)?,

		_ => ret_err!(
			sum,
			Message::error(
				X_IS_NOT_SUPPORTED_YET.args(&["this operator"]),
				Label::new_pos(it.pos)
			)
		),
	};

	Success(ex)
}

fn try_unify_numeric(
	ctx: &Ctx,
	lhs_ety: hir::TypeId,
	rhs_ety: hir::TypeId,
	pos: Span,
) -> Option<hir::TypeId> {
	let t1 = ctx.resolve_infer(lhs_ety);
	let t2 = ctx.resolve_infer(rhs_ety);
	let k1 = ctx.get(t1).kind;
	let k2 = ctx.get(t2).kind;

	let is_int = |k| {
		matches!(
			k,
			hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(..) | hir::TypeKind::InferInt(..)
		)
	};
	let is_flt = |k| matches!(k, hir::TypeKind::Float(..) | hir::TypeKind::InferFloat(..));

	if (is_int(k1) && is_int(k2)) || (is_flt(k1) && is_flt(k2)) {
		let mut tmp = Summary::new();
		if matches!(
			TypeMatch::matches(ctx, &mut tmp, t1, t2, pos, None),
			Status::Success(())
		) {
			return Some(ctx.resolve_infer(t1));
		}
	}
	None
}

fn low_binary_arithmetic(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	op: ast::BinaryOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<hir::ExprId> {
	use ast::BinaryOp::*;
	let (key, sid) = match op {
		Add => (LangKey::TraitAdd, ctx.sin.sid_add()),
		Sub => (LangKey::TraitSub, ctx.sin.sid_sub()),
		Mul => (LangKey::TraitMul, ctx.sin.sid_mul()),
		Div => (LangKey::TraitDiv, ctx.sin.sid_div()),
		Rem => (LangKey::TraitRem, ctx.sin.sid_rem()),
		_ => unreachable!(),
	};

	low_trait_op(ctx, sum, it.pos, key, sid, lhs, rhs, OpForm::Value)
}

fn low_binary_saturating(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	op: ast::BinaryOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<hir::ExprId> {
	use ast::BinaryOp::*;
	let (key, sid) = match op {
		AddSat => (LangKey::TraitAddSat, ctx.sin.sid_saturating_add()),
		SubSat => (LangKey::TraitSubSat, ctx.sin.sid_saturating_sub()),
		MulSat => (LangKey::TraitMulSat, ctx.sin.sid_saturating_mul()),
		_ => unreachable!(),
	};

	low_trait_op(ctx, sum, it.pos, key, sid, lhs, rhs, OpForm::Value)
}

fn low_binary_condition(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	op: ast::BinaryOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<hir::ExprId> {
	low_order(ctx, sum, it.pos, op, lhs, rhs)
}

/// `lhs op rhs` of lowered operands, for the operators that compare.
pub fn low_order(
	ctx: &mut Ctx,
	sum: &mut Summary,
	pos: Span,
	op: ast::BinaryOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<hir::ExprId> {
	use ast::BinaryOp::*;
	let (key, sid) = match op {
		Eq => (LangKey::TraitPartialEq, ctx.sin.sid_eq()),
		Ne => (LangKey::TraitPartialEq, ctx.sin.sid_ne()),
		Lt => (LangKey::TraitPartialOrd, ctx.sin.sid_lt()),
		LtEq => (LangKey::TraitPartialOrd, ctx.sin.sid_le()),
		Gt => (LangKey::TraitPartialOrd, ctx.sin.sid_gt()),
		GtEq => (LangKey::TraitPartialOrd, ctx.sin.sid_ge()),
		_ => unreachable!(),
	};

	low_trait_op(ctx, sum, pos, key, sid, lhs, rhs, OpForm::Compare)
}

/// `lhs == rhs` of lowered operands.
pub fn low_eq(
	ctx: &mut Ctx,
	sum: &mut Summary,
	pos: Span,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<hir::ExprId> {
	let sid = ctx.sin.sid_eq();
	low_trait_op(
		ctx,
		sum,
		pos,
		LangKey::TraitPartialEq,
		sid,
		lhs,
		rhs,
		OpForm::Compare,
	)
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum OpForm {
	/// `lhs op rhs`, of the method's result type.
	Value,
	/// A comparison, `bool`.
	Compare,
	/// `lhs op= rhs`, `()`.
	Assign,
}

/// `lhs op rhs` through the method `sid` of the trait bound to `key`. A method bound to an
/// operation is emitted inline; on literal operands the trait is checked after inference.
#[allow(clippy::too_many_arguments)]
fn low_trait_op(
	ctx: &mut Ctx,
	sum: &mut Summary,
	pos: Span,
	key: LangKey,
	sid: Sid,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
	form: OpForm,
) -> Status<hir::ExprId> {
	let op_trt = ctx.lang_trait(sum, key, pos)?;
	let lhs_ety = ctx.cre.get(lhs).ety;
	let rhs_ety = ctx.cre.get(rhs).ety;

	try_unify_numeric(ctx, lhs_ety, rhs_ety, pos);

	let lit_ety = |ctx: &Ctx, ty| match form {
		OpForm::Value => ty,
		OpForm::Compare => ctx.prims.ty_bool,
		OpForm::Assign => ctx.prims.ty_unit,
	};
	if let Some(expr) = LangOp::literal(ctx, op_trt, sid, &[lhs, rhs], lit_ety, pos) {
		return Success(expr);
	}
	fix_literal_lhs(ctx, sum, op_trt, sid, lhs, rhs, pos)?;

	let (op_fun, op_ret) = Infer::lookup_op(ctx, sum, op_trt, lhs, Some(rhs), sid, OpUse::Value, pos)
		.map_err(|| {
			let hint = TypeHint::operand(ctx, sum, lhs_ety, rhs_ety);
			send_err!(
				sum,
				Message::error(
					X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
						"trait",
						&format!(
							"{}<{}>",
							ctx.type_name(sum, op_trt),
							ctx.type_name(sum, rhs_ety)
						),
						&ctx.type_name(sum, lhs_ety),
					]),
					Label::new_pos(pos)
				) + hint
			)
		})?;

	if let Some(expr) = LangOp::inline(ctx, sum, op_fun, &[lhs, rhs], op_ret, pos)? {
		return Success(expr);
	}

	let op_fun_ty = ctx.cre.get(op_fun).ety;
	let hir::TypeKind::Fun { args, .. } = ctx.get(op_fun_ty).kind else {
		unreachable!()
	};
	let param_ty = ctx.extra_get(args).next().map(|id| {
		let hir::Thing::NamedType(_, ty) = *ctx.get(id) else {
			unreachable!()
		};
		ty
	});

	let lhs_arg = op_self(ctx, sum, op_fun, lhs, pos)?;
	let rhs_arg = by_param(ctx, param_ty, rhs, pos);

	LangOp::call(ctx, sum, (op_fun, op_ret), &[lhs_arg, rhs_arg], pos)
}

/// A literal `lhs` beside a typed `rhs` takes the first type of its class whose impl of the
/// operator accepts `rhs`, as in `2.0 * v`.
fn fix_literal_lhs(
	ctx: &mut Ctx,
	sum: &mut Summary,
	op_trt: hir::TypeId,
	sid: Sid,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
	pos: Span,
) -> Status<()> {
	let lhs_ety = ctx.cre.get(lhs).ety;
	let is_literal = |ctx: &Ctx, ty| {
		matches!(
			ctx.get(ctx.resolve_infer(ty)).kind,
			hir::TypeKind::InferInt(..) | hir::TypeKind::InferFloat(..)
		)
	};
	if !is_literal(ctx, lhs_ety) || is_literal(ctx, ctx.cre.get(rhs).ety) {
		return Success(());
	}

	let p = ctx.prims;
	let candidates = match ctx.get(ctx.resolve_infer(lhs_ety)).kind {
		hir::TypeKind::InferFloat(..) => vec![p.ty_f32, p.ty_f64, p.ty_f16, p.ty_f128],
		_ => vec![
			p.ty_i32, p.ty_i64, p.ty_u32, p.ty_u64, p.ty_isize, p.ty_usize, p.ty_i8, p.ty_i16, p.ty_i128,
			p.ty_u8, p.ty_u16, p.ty_u128,
		],
	};
	for ty in candidates {
		let probe = hir::Expr {
			ety: ty,
			..*ctx.cre.get(lhs)
		}
		.push(ctx.cre);
		let scratch = &mut Summary::new();
		let found = Infer::lookup_op(
			ctx,
			scratch,
			op_trt,
			probe,
			Some(rhs),
			sid,
			OpUse::Value,
			pos,
		);
		if found.is_success() {
			return TypeMatch::matches(ctx, sum, ty, lhs_ety, pos, None);
		}
	}
	Success(())
}

/// `this` as the operator method `op_fun` takes it: by value, or borrowed.
pub fn op_self(
	ctx: &mut Ctx,
	sum: &mut Summary,
	op_fun: hir::ExprId,
	this: hir::ExprId,
	pos: Span,
) -> Status<hir::ExprId> {
	let hir::TypeKind::Fun {
		self_kind: Some(recv),
		..
	} = ctx.get(ctx.cre.get(op_fun).ety).kind
	else {
		return Success(this);
	};
	let hir::TypeKind::Ref { kind: of, ism, .. } = ctx.get(recv).kind else {
		return Success(this);
	};

	let mut this = this;
	let mut this_ty = ctx.resolve_infer(ctx.cre.get(this).ety);
	let of_ref = matches!(ctx.get(of).kind, hir::TypeKind::Ref { .. });

	// Through a reference: the reference itself, or its target borrowed again.
	if let hir::ExprKind::Deref(inner, _) = ctx.cre.get(this).kind
		&& let inner_ty = ctx.resolve_infer(ctx.cre.get(inner).ety)
		&& matches!(ctx.get(inner_ty).kind, hir::TypeKind::Ref { ism: have, .. } if have == ism)
	{
		return Success(inner);
	}
	if !of_ref
		&& let hir::TypeKind::Ref {
			kind, ism: have, ..
		} = ctx.get(this_ty).kind
	{
		if have == ism {
			return Success(this);
		}
		this = hir::Expr {
			kind: hir::ExprKind::Deref(this, ctx.cmap.volatile_level > 0),
			category: ExprCategory::lvalue(have),
			pos: ctx.cre.get(this).pos,
			ety: kind,
		}
		.push(ctx.cre);
		this_ty = kind;
	}

	if ism {
		if let Some(place) = super::ImmPlace::to_mut(ctx, sum, this)? {
			this = place;
		}
		let msg = match ctx.cre.get(this).category {
			ExprCategory::LValueMut => None,
			ExprCategory::LValueImm => Some(CANNOT_ASSIGN_IMMUTABLE),
			ExprCategory::RValue => Some(CANNOT_ASSIGN_RVALUE),
		};
		if let Some(msg) = msg {
			ret_err!(sum, Message::error(msg, Label::new_pos(pos)));
		}
	}

	let ety = HiddenSpace::ref_ty(ctx, this, this_ty, ism);
	hir::Expr {
		kind: hir::ExprKind::Ref(this, ism),
		category: ExprCategory::RValue,
		pos: ctx.cre.get(this).pos,
		ety,
	}
	.push_ok(ctx.cre)
}

/// `&` of what the reference `this` refers to.
fn reborrow_shared(ctx: &mut Ctx, this: hir::ExprId) -> hir::ExprId {
	let place = deref_ref(ctx, this);
	if place == this {
		return this;
	}
	let it = *ctx.cre.get(place);
	hir::Expr {
		kind: hir::ExprKind::Ref(place, false),
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: ctx.tin.ty_ref(ctx.cre, it.ety, false, None),
	}
	.push(ctx.cre)
}

/// The place the reference `this` refers to.
fn deref_ref(ctx: &mut Ctx, this: hir::ExprId) -> hir::ExprId {
	let it = *ctx.cre.get(this);
	let hir::TypeKind::Ref { kind, ism, .. } = ctx.get(it.ety).kind else {
		return this;
	};
	hir::Expr {
		kind: hir::ExprKind::Deref(this, false),
		category: ExprCategory::lvalue(ism),
		pos: it.pos,
		ety: kind,
	}
	.push(ctx.cre)
}

/// `arg`, referenced if the parameter takes a reference.
fn by_param(ctx: &mut Ctx, param: Option<hir::TypeId>, arg: hir::ExprId, pos: Span) -> hir::ExprId {
	let Some(hir::TypeKind::Ref { ism, .. }) = param.map(|ty| ctx.get(ty).kind) else {
		return arg;
	};
	let arg_ety = ctx.cre.get(arg).ety;
	if matches!(
		ctx.get(ctx.resolve_infer(arg_ety)).kind,
		hir::TypeKind::Ref { .. }
	) {
		return arg;
	}

	let ty = HiddenSpace::ref_ty(ctx, arg, arg_ety, ism);
	hir::Expr {
		kind: hir::ExprKind::Ref(arg, ism),
		category: ExprCategory::RValue,
		pos,
		ety: ty,
	}
	.push(ctx.cre)
}

fn low_binary_logic(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	op: ast::BinaryOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<hir::ExprId> {
	let lhs_ex = ctx.cre.get(lhs);
	let rhs_ex = ctx.cre.get(rhs);

	let lhs_ety = lhs_ex.ety;
	let rhs_ety = rhs_ex.ety;
	let lhs_ty = ctx.get(lhs_ety);

	if !matches!(lhs_ty.kind, hir::TypeKind::Bool) {
		let found = ctx.type_name(sum, lhs_ety);
		ret_err!(
			sum,
			Message::error(
				EXPECTED_BUT_FOUND.args(&["bool", &found]),
				Label::new_pos(it.pos)
			)
		);
	}

	if lhs_ety != rhs_ety {
		let found = ctx.type_name(sum, rhs_ety);
		ret_err!(
			sum,
			Message::error(
				MISMATCHED_TYPES.args(&["bool", &found]),
				Label::new_pos(it.pos)
			)
		);
	}

	use ast::BinaryOp::*;

	let kind = match op {
		And => hir::ExprKind::If {
			cond: lhs,
			then: rhs,
			elsb: Some(const_p::low_bool(ctx, it, false)?),
		},

		Or => hir::ExprKind::If {
			cond: lhs,
			then: const_p::low_bool(ctx, it, true)?,
			elsb: Some(rhs),
		},

		Xor => hir::ExprKind::BoolLogic {
			op: hir::BoolLogicOp::Xor,
			lhs,
			rhs,
		},

		_ => unreachable!(),
	};


	// Post
	let this = hir::Expr {
		kind,
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: ctx.prims.ty_bool,
	};

	Success(ctx.cre.push(this))
}

fn low_binary_bit(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	op: ast::BinaryOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<hir::ExprId> {
	use ast::BinaryOp::*;
	let (key, sid) = match op {
		BitAnd => (LangKey::TraitBitAnd, ctx.sin.sid_bitand()),
		BitOr => (LangKey::TraitBitOr, ctx.sin.sid_bitor()),
		BitXor => (LangKey::TraitBitXor, ctx.sin.sid_bitxor()),
		Shl => (LangKey::TraitShl, ctx.sin.sid_shl()),
		Shr => (LangKey::TraitShr, ctx.sin.sid_shr()),
		_ => unreachable!(),
	};

	low_trait_op(ctx, sum, it.pos, key, sid, lhs, rhs, OpForm::Value)
}

/// `start..end`; two literals are of the type that a wanted range has, else `int` or `f32`.
#[allow(clippy::too_many_arguments)]
pub fn low_range_of(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
	want: Option<hir::TypeId>,
	int: hir::TypeId,
) -> Status<hir::ExprId> {
	let lhs_ety = ctx.cre.get(lhs).ety;
	let rhs_ety = ctx.cre.get(rhs).ety;
	TypeMatch::matches(ctx, sum, lhs_ety, rhs_ety, it.pos, None)?;
	let elem = ctx.resolve_infer(lhs_ety);
	let ends = matches!(
		it.kind,
		ast::ExprKind::Binary {
			op: ast::BinaryOp::RangeEq,
			..
		}
	);
	// The element of the range that is wanted.
	let wanted = want
		.and_then(|want| ctx.spec_of_type(want))
		.and_then(|want| match want.args[..] {
			[arg] if arg.kind() == hir::id::NodeKind::Type => {
				let arg = hir::TypeId::from_any(arg);
				let range = crate::LangVariant::range(ctx, sum, arg, ends, it.pos).ok()?;
				(ctx.spec_of_type(range)?.origin == want.origin).then(|| (arg, ctx.get(arg).kind))
			}
			_ => None,
		});
	let fallback = match (ctx.get(elem).kind, wanted) {
		(
			hir::TypeKind::InferInt(..),
			Some((ty, hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(..))),
		)
		| (hir::TypeKind::InferFloat(..), Some((ty, hir::TypeKind::Float(..)))) => Some(ty),
		(hir::TypeKind::InferInt(..), _) => Some(int),
		(hir::TypeKind::InferFloat(..), _) => Some(ctx.prims.ty_f32),
		_ => None,
	};
	if let Some(ty) = fallback {
		TypeMatch::matches(ctx, sum, ty, elem, it.pos, None)?;
	}
	let elem = ctx.resolve_infer(lhs_ety);
	let kind = crate::LangVariant::range(ctx, sum, elem, ends, it.pos)?;
	let mut fields = vec![lhs, rhs];
	if ends {
		fields.push(const_p::low_bool(ctx, it, false)?);
	}
	let fields = ctx.cre.extra(&fields);

	hir::Expr {
		kind: hir::ExprKind::CombinatedInit { kind, fields },
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: kind,
	}
	.push_ok(ctx.cre)
}

fn low_binary_overlap(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<hir::ExprId> {
	let lhs_ety = ctx.cre.get(lhs).ety;
	let rhs_ety = ctx.cre.get(rhs).ety;

	if lhs_ety != rhs_ety {
		let l_name = ctx.type_name(sum, lhs_ety);
		let r_name = ctx.type_name(sum, rhs_ety);
		ret_err!(
			sum,
			Message::error(
				MISMATCHED_TYPES.args(&[&l_name, &r_name]),
				Label::new_pos(it.pos)
			)
		);
	}

	if let hir::TypeKind::ItemFlag { repr, .. } = ctx.get(lhs_ety).kind {
		let and_expr = hir::Expr {
			kind: hir::ExprKind::IntLogic {
				op: hir::IntLogicOp::And,
				lhs,
				rhs,
			},
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: lhs_ety,
		}
		.push(ctx.cre);

		let zero_const = match ctx.get(repr).kind {
			hir::TypeKind::Int(bits, false) => hir::Const::uint(bits, 0).unwrap(),
			_ => hir::Const::U64(0),
		};

		let zero_expr = hir::Expr {
			kind: hir::ExprKind::Const(zero_const),
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: lhs_ety,
		}
		.push(ctx.cre);

		return hir::Expr {
			kind: hir::ExprKind::IntCondition {
				op: hir::IntConditionOp::Ne,
				lhs: and_expr,
				rhs: zero_expr,
			},
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: ctx.prims.ty_bool,
		}
		.push_ok(ctx.cre);
	}

	let found = ctx.type_name(sum, lhs_ety);
	ret_err!(
		sum,
		Message::error(
			EXPECTED_BUT_FOUND.args(&["flags", &found]),
			Label::new_pos(it.pos)
		)
	)
}


// Assign
pub fn low_assign(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	lhs: ast::ExprId,
	rhs: ast::ExprId,
	op_span: Span,
) -> Status<hir::ExprId> {
	if ctx
		.dialect
		.contains(qwc_target::DialectOption::DENY_MUTABLE_VARS)
	{
		ret_err!(
			sum,
			Message::error(
				MUTABLE_VARIABLES_NOT_ALLOWED_IN_DIALECT,
				Label::new_pos(op_span)
			)
		);
	}

	let lhs_hir = low_place(ctx, fctx, sum, lhs, true, None)?;
	let want = ctx.cre.get(lhs_hir).ety;
	let rhs_hir = ExprLow::low_as(ctx, fctx, sum, rhs, Some(want))?;
	err_bypass!(ctx, it.pos, lhs_hir, rhs_hir);

	helper::verify_assignable(ctx, sum, lhs, lhs_hir, op_span)?;

	let lhs_ty = ctx.cre.get(lhs_hir).ety;
	let rhs_hir = Coerce::to(ctx, sum, lhs_ty, rhs_hir, op_span)?;

	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::Assign {
			lhs: lhs_hir,
			rhs: rhs_hir,
		},
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: ctx.prims.ty_unit,
	};

	Success(ctx.cre.push(this))
}


// Assign Op
#[allow(clippy::too_many_arguments)]
pub fn low_assign_op(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	op: ast::BinaryOp,
	lhs: ast::ExprId,
	rhs: ast::ExprId,
	op_span: Span,
) -> Status<hir::ExprId> {
	if ctx
		.dialect
		.contains(qwc_target::DialectOption::DENY_MUTABLE_VARS)
	{
		ret_err!(
			sum,
			Message::error(
				MUTABLE_VARIABLES_NOT_ALLOWED_IN_DIALECT,
				Label::new_pos(op_span)
			)
		);
	}

	let lhs_hir = low_place(ctx, fctx, sum, lhs, true, None)?;
	let rhs_hir = ExprLow::low(ctx, fctx, sum, rhs)?;
	err_bypass!(ctx, it.pos, lhs_hir, rhs_hir);

	helper::verify_assignable(ctx, sum, lhs, lhs_hir, op_span)?;

	// Op
	use ast::BinaryOp::*;

	let ex = match op {
		// Arithmetic
		Add | Sub | Mul | Div | Rem => low_assign_arithmetic(ctx, sum, it, op, lhs_hir, rhs_hir)?,

		// Bitwise & Shift
		BitAnd | BitOr | BitXor | Shl | Shr => low_assign_bit(ctx, sum, it, op, lhs_hir, rhs_hir)?,

		_ => ret_err!(
			sum,
			Message::error(
				X_IS_NOT_SUPPORTED_YET.args(&["this operator"]),
				Label::new_pos(it.pos)
			)
		),
	};

	Success(ex)
}

fn low_assign_bit(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	op: ast::BinaryOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<hir::ExprId> {
	use ast::BinaryOp::*;
	let (key, sid) = match op {
		BitAnd => (LangKey::TraitBitAndAssign, ctx.sin.sid_bitand_assign()),
		BitOr => (LangKey::TraitBitOrAssign, ctx.sin.sid_bitor_assign()),
		BitXor => (LangKey::TraitBitXorAssign, ctx.sin.sid_bitxor_assign()),
		Shl => (LangKey::TraitShlAssign, ctx.sin.sid_shl_assign()),
		Shr => (LangKey::TraitShrAssign, ctx.sin.sid_shr_assign()),
		_ => unreachable!(),
	};

	low_trait_op(ctx, sum, it.pos, key, sid, lhs, rhs, OpForm::Assign)
}

fn low_assign_arithmetic(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	op: ast::BinaryOp,
	lhs: hir::ExprId,
	rhs: hir::ExprId,
) -> Status<hir::ExprId> {
	use ast::BinaryOp::*;
	let (key, sid) = match op {
		Add => (LangKey::TraitAddAssign, ctx.sin.sid_add_assign()),
		Sub => (LangKey::TraitSubAssign, ctx.sin.sid_sub_assign()),
		Mul => (LangKey::TraitMulAssign, ctx.sin.sid_mul_assign()),
		Div => (LangKey::TraitDivAssign, ctx.sin.sid_div_assign()),
		Rem => (LangKey::TraitRemAssign, ctx.sin.sid_rem_assign()),
		_ => unreachable!(),
	};

	low_trait_op(ctx, sum, it.pos, key, sid, lhs, rhs, OpForm::Assign)
}

// Call & Index
pub fn low_index(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	callee: ast::ExprId,
	args: ast::ExprRng,
	want_mut: bool,
) -> Status<hir::ExprId> {
	let target = low_place(ctx, fctx, sum, callee, want_mut, None)?;
	err_bypass!(ctx, it.pos, target);

	let mut arg_ids = Vec::with_capacity(args.count() as usize);
	for id in ctx.src.extra_get(args) {
		let lowered = match ctx.src.get(id).kind {
			// The ends of a range between `[` and `]` are indices.
			ast::ExprKind::Binary {
				op: ast::BinaryOp::Range | ast::BinaryOp::RangeEq,
				lhs,
				rhs,
			} => {
				let lhs = ExprLow::low(ctx, fctx, sum, lhs)?;
				let rhs = ExprLow::low(ctx, fctx, sum, rhs)?;
				err_bypass!(ctx, it.pos, lhs, rhs);
				low_range_of(
					ctx,
					sum,
					ctx.src.get(id),
					lhs,
					rhs,
					None,
					ctx.prims.ty_usize,
				)?
			}
			_ => ExprLow::low(ctx, fctx, sum, id)?,
		};
		err_bypass!(ctx, it.pos, lowered);
		arg_ids.push(lowered);
	}

	if arg_ids.is_empty() {
		ret_err!(
			sum,
			Message::error(
				FUNCTION_TAKES_X_ARGUMENTS_BUT_X_WERE_SUPPLIED.args(&["1", "0"]),
				Label::new_pos(it.pos)
			)
		);
	}

	index_place(ctx, sum, target, &arg_ids, want_mut, it.pos)
}

/// `target[args]` of lowered operands, through `Index` or `IndexMut` when the target has no
/// built-in indexing.
pub fn index_place(
	ctx: &mut Ctx,
	sum: &mut Summary,
	target: hir::ExprId,
	arg_ids: &[hir::ExprId],
	want_mut: bool,
	pos: Span,
) -> Status<hir::ExprId> {
	let source = target;
	let mut target = target;
	let mut target_ety = ctx.resolve_infer(ctx.cre.get(target).ety);
	let target_cat = ctx.cre.get(target).category;

	// `p.^[i]` on a slice indexes through `p`
	if let hir::TypeKind::Slice(_) = ctx.get(target_ety).kind
		&& let hir::ExprKind::Deref(inner, _) = ctx.cre.get(target).kind
	{
		target = inner;
		target_ety = ctx.resolve_infer(ctx.cre.get(inner).ety);
	}

	// Built-in Index<usize> / IndexMut<usize> fast-path for `[T; N]`, `&[T; N]`, `&mut [T; N]`, `&[T]`, `&mut [T]`
	let by_number = |ctx: &Ctx| ctx.type_path(ctx.cre.get(arg_ids[0]).ety).is_none();
	if arg_ids.len() == 1 && by_number(ctx) {
		let builtin = match ctx.get(target_ety).kind {
			hir::TypeKind::Array(elem_ty, _) => Some((elem_ty, target_cat)),
			hir::TypeKind::Ptr {
				kind: inner, ism, ..
			} => match ctx.get(inner).kind {
				hir::TypeKind::Slice(elem_ty) => Some((elem_ty, ExprCategory::lvalue(ism))),
				_ => None,
			},
			hir::TypeKind::Ref {
				kind: inner, ism, ..
			} => match ctx.get(inner).kind {
				hir::TypeKind::Array(elem_ty, _) | hir::TypeKind::Slice(elem_ty) => Some((
					elem_ty,
					if ism {
						ExprCategory::LValueMut
					} else {
						ExprCategory::LValueImm
					},
				)),
				_ => None,
			},
			_ => None,
		};

		if let Some((elem_ty, cat)) = builtin {
			let idx_expr = arg_ids[0];
			TypeMatch::matches(
				ctx,
				sum,
				ctx.prims.ty_usize,
				ctx.cre.get(idx_expr).ety,
				ctx.cre.get(idx_expr).pos,
				None,
			)?;

			let is_ptr_or_ref = matches!(
				ctx.get(target_ety).kind,
				hir::TypeKind::Ptr { .. } | hir::TypeKind::Ref { .. }
			);
			check_const_index(ctx, sum, target_ety, idx_expr)?;
			// A shader has no way to stop, and a raw slice is as long as its author says.
			let checked = ctx.cmap.unsafe_level == 0
				&& ctx.dialect.is_empty()
				&& !matches!(ctx.get(target_ety).kind, hir::TypeKind::Ptr { .. });
			return hir::Expr {
				kind: hir::ExprKind::Index {
					target,
					index: idx_expr,
					volatile: is_ptr_or_ref && ctx.cmap.volatile_level > 0,
					checked,
				},
				category: cat,
				pos,
				ety: elem_ty,
			}
			.push_ok(ctx.cre);
		}
	}

	// User-defined `core::ops::Index<Idx>` / `core::ops::IndexMut<Idx>`
	let idx_expr = pack_args(ctx, arg_ids, pos);

	if let Some(slice) = Coerce::index_target(ctx, sum, target, want_mut, pos)? {
		target = slice;
		target_ety = ctx.cre.get(slice).ety;
	}

	let this = match ctx.get(target_ety).kind {
		hir::TypeKind::Ref {
			kind: inner, ism, ..
		} => hir::Expr {
			kind: hir::ExprKind::Deref(target, ctx.cmap.volatile_level > 0),
			category: ExprCategory::lvalue(ism),
			pos: ctx.cre.get(target).pos,
			ety: inner,
		}
		.push(ctx.cre),
		_ => target,
	};
	if want_mut {
		check_mut(ctx, sum, this, pos)?;
	}

	let op_trt = ctx.lang_trait(sum, LangKey::TraitIndex, pos)?;
	let op_sid = ctx.sin.sid_index();

	let (op_fun, op_ret) = lookup_place_op(
		ctx,
		sum,
		op_trt,
		this,
		Some(idx_expr),
		op_sid,
		want_mut,
		pos,
	)?;
	let self_arg = op_self(ctx, sum, op_fun, this, pos)?;
	let imm = super::ImmPlace::Index {
		target: source,
		args: arg_ids.to_vec(),
		pos,
	};
	place_call(
		ctx,
		sum,
		(op_fun, op_ret),
		&[self_arg, idx_expr],
		imm,
		want_mut,
		pos,
	)
}

/// Several arguments as one: `(a, b)` for `a, b`.
fn pack_args(ctx: &mut Ctx, args: &[hir::ExprId], pos: Span) -> hir::ExprId {
	if let [arg] = args {
		return *arg;
	}
	if args.is_empty() {
		return hir::Expr {
			kind: hir::ExprKind::Const(hir::Const::Unit),
			category: ExprCategory::RValue,
			pos,
			ety: ctx.prims.ty_unit,
		}
		.push(ctx.cre);
	}
	let tys: Vec<hir::TypeId> = args.iter().map(|&id| ctx.cre.get(id).ety).collect();
	let tuple_ty = hir::Type {
		kind: hir::TypeKind::Tuple(ctx.cre.extra(&tys)),
		attr: hir::TypeAttr::empty(),
		layout: hir::Layout::STATIC,
	}
	.push(ctx.cre);
	hir::Expr {
		kind: hir::ExprKind::CombinatedInit {
			kind: tuple_ty,
			fields: ctx.cre.extra(args),
		},
		category: ExprCategory::RValue,
		pos,
		ety: tuple_ty,
	}
	.push(ctx.cre)
}

/// `f(args)` of a value that is not a function, through `Call`.
fn call_value(
	ctx: &mut Ctx,
	sum: &mut Summary,
	this: hir::ExprId,
	mut args: Vec<hir::ExprId>,
	pos: Span,
) -> Status<hir::ExprId> {
	let op_trt = ctx.lang_trait(sum, LangKey::TraitCall, pos)?;
	let this_ty = ctx.cre.get(this).ety;
	if let Some(want) = crate::Bounds::call_args(ctx, sum, this_ty) {
		let wants = match ctx.get(want).kind {
			hir::TypeKind::Tuple(items) if args.len() > 1 => ctx.extra_get(items).collect(),
			_ => vec![want],
		};
		for (arg, want) in args.iter_mut().zip(wants) {
			*arg = Coerce::toward_param(ctx, want, *arg);
			let is_uniq =
				|ty: hir::TypeId| matches!(ctx.get(ty).kind, hir::TypeKind::Ref { ism: true, .. });
			if !is_uniq(want) && is_uniq(ctx.cre.get(*arg).ety) {
				*arg = reborrow_shared(ctx, *arg);
			}
		}
	}
	let args = pack_args(ctx, &args, pos);

	let sid = ctx.sin.sid_call();
	let found = lookup_place_op(ctx, sum, op_trt, this, Some(args), sid, false, pos)?;
	let self_arg = op_self(ctx, sum, found.0, this, pos)?;
	LangOp::call(ctx, sum, found, &[self_arg, args], pos)
}

/// Reports a constant index past the end of an array.
fn check_const_index(
	ctx: &Ctx,
	sum: &mut Summary,
	target_ty: hir::TypeId,
	index: hir::ExprId,
) -> Status<()> {
	let array = match ctx.get(target_ty).kind {
		hir::TypeKind::Ref { kind, .. } => kind,
		_ => target_ty,
	};
	let index = *ctx.cre.get(index);
	if let hir::TypeKind::Array(_, len) = ctx.get(array).kind
		&& let hir::ExprKind::Const(len) = ctx.get(len).kind
		&& let Some(len) = len.int_bits()
		&& let hir::ExprKind::Const(at) = index.kind
		&& let Some(at) = at.int_bits()
		&& at >= len
	{
		ret_err!(
			sum,
			Message::error(
				INDEX_X_IS_OUT_OF_BOUNDS_OF_X.args(&[&at.to_string(), &len.to_string()]),
				Label::new_pos(index.pos)
			)
		);
	}
	Success(())
}

/// Reports a place that cannot be written.
pub fn check_mut(ctx: &Ctx, sum: &mut Summary, place: hir::ExprId, pos: Span) -> Status<()> {
	match ctx.cre.get(place).category {
		ExprCategory::LValueMut => Success(()),
		ExprCategory::LValueImm => ret_err!(
			sum,
			Message::error(CANNOT_ASSIGN_IMMUTABLE, Label::new_pos(pos))
		),
		ExprCategory::RValue => ret_err!(
			sum,
			Message::error(CANNOT_ASSIGN_RVALUE, Label::new_pos(pos))
		),
	}
}

/// The method of `Index` or `Deref` for a place in `this`.
#[allow(clippy::too_many_arguments)]
pub fn lookup_place_op(
	ctx: &mut Ctx,
	sum: &mut Summary,
	op_trt: hir::TypeId,
	this: hir::ExprId,
	arg: Option<hir::ExprId>,
	sid: Sid,
	want_mut: bool,
	pos: Span,
) -> Status<(hir::ExprId, hir::TypeId)> {
	if let Success(found) = Infer::lookup_op(
		ctx,
		sum,
		op_trt,
		this,
		arg,
		sid,
		OpUse::place(want_mut),
		pos,
	) {
		return Success(found);
	}
	if want_mut
		&& Infer::lookup_op(
			ctx,
			&mut Summary::new(),
			op_trt,
			this,
			arg,
			sid,
			OpUse::Read,
			pos,
		)
		.is_success()
	{
		ret_err!(
			sum,
			Message::error(CANNOT_ASSIGN_IMMUTABLE, Label::new_pos(pos))
		);
	}

	let mut name = ctx.type_name(sum, op_trt);
	if let Some(arg) = arg {
		name = format!("{name}<{}>", ctx.type_name(sum, ctx.cre.get(arg).ety));
	}
	ret_err!(
		sum,
		Message::error(
			X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
				"trait",
				&name,
				&ctx.type_name(sum, ctx.cre.get(this).ety),
			]),
			Label::new_pos(pos)
		)
	)
}

/// The call of a method of `Index` or `Deref`: the place it refers to when it returns a
/// reference, else the value.
pub fn place_call(
	ctx: &mut Ctx,
	sum: &mut Summary,
	found: (hir::ExprId, hir::TypeId),
	args: &[hir::ExprId],
	imm: super::ImmPlace,
	want_mut: bool,
	pos: Span,
) -> Status<hir::ExprId> {
	let call = LangOp::call(ctx, sum, found, args, pos)?;
	let op_ret = ctx.cre.get(call).ety;

	let hir::TypeKind::Ref { kind, ism, .. } = ctx.get(op_ret).kind else {
		if want_mut {
			check_mut(ctx, sum, call, pos)?;
		}
		return Success(call);
	};
	let place = hir::Expr {
		kind: hir::ExprKind::Deref(call, ctx.cmap.volatile_level > 0),
		category: ExprCategory::lvalue(ism),
		pos,
		ety: kind,
	}
	.push(ctx.cre);
	if want_mut {
		check_mut(ctx, sum, place, pos)?;
	} else {
		ctx.cmap.imm_places.insert(place, imm);
	}
	Success(place)
}

#[allow(clippy::too_many_arguments)]
pub fn low_call(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	callee: ast::ExprId,
	args: ast::ExprRng,
	want: Option<hir::TypeId>,
) -> Status<hir::ExprId> {
	let mut callee = ExprLow::low_callee(ctx, fctx, sum, callee)?;
	let named = NamedArgs::low(ctx, fctx, sum, callee, args, want)?;
	if let hir::ExprKind::GenericRaw { generic, kind } = ctx.cre.get(callee).kind {
		for id in named.exprs() {
			err_bypass!(ctx, it.pos, id);
		}
		let fn_ty = NamedArgs::fn_ty(ctx, kind);
		let mut pairs = named.pairs(ctx, fn_ty);
		pairs.extend(NamedArgs::receiver(ctx, kind));
		let want = want.and_then(|want| Some((ctx.sign_of(fn_ty)?.1, want)));
		let Some(args) = Specialization::infer_args(ctx, sum, generic, &pairs, want, it.pos) else {
			return ExprLow::needs_args(ctx, sum, callee);
		};
		callee = Specialization::spec_callee(ctx, sum, generic, &args, kind);
	}
	call_with(ctx, sum, callee, named, it.pos)
}

/// A call of an already lowered callee.
pub fn call_with(
	ctx: &mut Ctx,
	sum: &mut Summary,
	mut callee: hir::ExprId,
	named: NamedArgs,
	pos: Span,
) -> Status<hir::ExprId> {
	if let hir::ExprKind::VariantCtor { case } = ctx.cre.get(callee).kind {
		return super::variant_p::VariantLow::construct(ctx, sum, callee, case, named, pos);
	}

	// Dynamic dispatch on `&Iface` / `&mut Iface`
	if let hir::ExprKind::BoundIfaceMethod {
		mut this,
		iface_ty,
		method_idx,
		fn_ty,
		held,
	} = ctx.cre.get(callee).kind
	{
		err_bypass!(ctx, pos, this);

		for id in named.exprs() {
			err_bypass!(ctx, pos, id);
		}
		let mut user_args = named.order(ctx, sum, fn_ty, pos)?;

		let hir::TypeKind::Fun {
			self_kind,
			args: param_rng,
			ret: ret_ty,
			..
		} = ctx.get(fn_ty).kind
		else {
			unreachable!()
		};

		// Check `&uniq self` / `&?uniq self` mutability requirement
		let mut dyn_poly_resolved: Option<(bool, bool)> = None;
		if let Some(sk) = self_kind
			&& let hir::TypeKind::Ref {
				ism: need_mut,
				poly_mut: need_poly,
				..
			} = ctx.get(sk).kind
			&& let hir::TypeKind::Ref {
				ism: have_mut,
				poly_mut: have_poly,
				..
			} = ctx.get(ctx.cre.get(this).ety).kind
		{
			if need_poly {
				dyn_poly_resolved = Some((have_mut, have_poly));
			} else if need_mut && !have_mut {
				ret_err!(
					sum,
					Message::error(
						MISMATCHED_TYPES.args(&[
							&format!("&uniq {}", ctx.type_name(sum, iface_ty)),
							&ctx.type_name(sum, ctx.cre.get(this).ety),
						]),
						Label::new_pos(ctx.cre.get(this).pos)
					)
				);
			} else if have_mut && !need_mut {
				this = reborrow_shared(ctx, this);
			}
		}

		let expected_params: Vec<hir::TypeId> = {
			let krate = ctx.get_krate(fn_ty.cid());
			krate
				.extra_get(param_rng)
				.map(|pid| {
					let hir::Thing::NamedType(_, pty) = *krate.get(pid) else {
						unreachable!()
					};
					pty
				})
				.collect()
		};

		if user_args.len() != expected_params.len() {
			ret_err!(
				sum,
				Message::error(
					FUNCTION_TAKES_X_ARGUMENTS_BUT_X_WERE_SUPPLIED.args(&[
						&expected_params.len().to_string(),
						&user_args.len().to_string(),
					]),
					Label::new_pos(pos)
				)
			);
		}

		for (arg, &param_ty) in user_args.iter_mut().zip(expected_params.iter()) {
			*arg = Coerce::to(ctx, sum, param_ty, *arg, ctx.cre.get(*arg).pos)?;
		}

		let final_ret = if let Some((r_ism, r_poly)) = dyn_poly_resolved {
			instantiate_poly_mut(ctx, ret_ty, r_ism, r_poly)
		} else {
			ret_ty
		};

		let args_rng = ctx.cre.extra(&user_args);
		return hir::Expr {
			kind: hir::ExprKind::IfaceCall {
				this,
				iface_ty,
				method_idx,
				fn_ty,
				args: args_rng,
				held,
			},
			category: ExprCategory::RValue,
			pos,
			ety: final_ret,
		}
		.push_ok(ctx.cre);
	}

	let mut this = if let hir::ExprKind::BoundSelfMethod {
		callee: my_callee,
		this,
	} = ctx.cre.get(callee).kind
	{
		callee = my_callee;
		Some(this)
	} else {
		None
	};

	err_bypass!(ctx, pos, callee);

	if let Some(this) = this {
		err_bypass!(ctx, pos, this);
	}

	for id in named.exprs() {
		err_bypass!(ctx, pos, id);
	}
	if this.is_none() {
		while let hir::TypeKind::Ref { .. } = ctx.get(ctx.cre.get(callee).ety).kind {
			callee = deref_ref(ctx, callee);
		}
		let callee_ty = ctx.cre.get(callee).ety;
		if !matches!(ctx.get(callee_ty).kind, hir::TypeKind::Fun { .. }) {
			let args = named.order(ctx, sum, callee_ty, pos)?;
			return call_value(ctx, sum, callee, args, pos);
		}
	}
	let mut user_args = named.order(ctx, sum, ctx.cre.get(callee).ety, pos)?;

	// Target Function Selection via Infer
	if let Some(this) = this {
		callee = Infer::resolve_method(ctx, sum, this, callee, &user_args, pos)?;
	} else {
		callee = Infer::resolve_static_method(ctx, sum, callee, &user_args, pos)?;
	}
	Privacy::check_method(ctx, sum, callee, pos)?;
	if let Some(this) = this
		&& let Some(expr) = LangOp::literal_method(ctx, sum, callee, this, &user_args, pos)?
	{
		return Success(expr);
	}
	callee = HiddenSpace::instantiate(ctx, sum, callee, this, &user_args, pos)?;

	let callee_ety = ctx.cre.get(callee).ety;

	let hir::TypeKind::Fun {
		self_kind,
		args: trait_args,
		ret: trait_ret,
		..
	} = ctx.get(callee_ety).kind
	else {
		ret_err!(
			sum,
			Message::error(
				X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
					"trait",
					"core::ops::Call",
					&ctx.type_name(sum, callee_ety)
				]),
				Label::new_pos(pos)
			)
		)
	};


	// Self Check
	let mut poly_resolved: Option<(bool, bool)> = None;
	let explicit_self = match (self_kind, this) {
		(None, None) => false,

		// Member Called
		(Some(kind), Some(this_expr)) => {
			let mut this_expr = Coerce::toward(ctx, kind, this_expr);
			let this_ty = ctx.cre.get(this_expr).ety;
			let this_pos = ctx.cre.get(this_expr).pos;

			if let hir::TypeKind::Ref {
				kind: expected_inner,
				ism: need_mut,
				poly_mut: need_poly,
				view: expected_view,
				addrspace: expected_as,
				lifetime: expected_lt,
			} = ctx.get(kind).kind
			{
				match ctx.get(this_ty).kind {
					hir::TypeKind::Ref {
						kind: have_inner,
						ism: have_mut,
						poly_mut: have_poly,
						view: have_view,
						..
					} => {
						if need_poly {
							poly_resolved = Some((have_mut, have_poly));
						} else {
							let ok = if expected_view.is_partial() || have_view.is_partial() {
								hir::ViewMask::can_coerce(have_mut, have_view, need_mut, expected_view)
							} else {
								!(need_mut && !have_mut)
							};
							if !ok {
								ret_err!(
									sum,
									Message::error(
										MISMATCHED_TYPES
											.args(&[&ctx.type_name(sum, kind), &ctx.type_name(sum, this_ty),]),
										Label::new_pos(this_pos)
									)
								);
							}
						}
						TypeMatch::matches(ctx, sum, expected_inner, have_inner, this_pos, None)?;
					}
					_ => {
						let as_slice = Coerce::is_array_for(ctx, expected_inner, this_ty);
						let expected_inner = if as_slice { this_ty } else { expected_inner };
						TypeMatch::matches(ctx, sum, expected_inner, this_ty, this_pos, None)?;
						if need_poly {
							let auto_mut = ctx.cre.get(this_expr).category == ExprCategory::LValueMut;
							poly_resolved = Some((auto_mut, false));
							let ref_ty = ctx.tin.ty_ref_full(
								ctx.cre,
								expected_inner,
								auto_mut,
								false,
								expected_as,
								expected_lt,
								expected_view,
							);
							this_expr = hir::Expr {
								kind: hir::ExprKind::Ref(this_expr, auto_mut),
								category: ExprCategory::RValue,
								pos: this_pos,
								ety: ref_ty,
							}
							.push(ctx.cre);
						} else {
							if need_mut && let Some(place) = super::ImmPlace::to_mut(ctx, sum, this_expr)? {
								this_expr = place;
							}
							if need_mut && ctx.cre.get(this_expr).category == ExprCategory::LValueImm {
								ret_err!(
									sum,
									Message::error(CANNOT_ASSIGN_IMMUTABLE, Label::new_pos(this_pos))
								);
							}
							this_expr = hir::Expr {
								kind: hir::ExprKind::Ref(this_expr, need_mut),
								category: ExprCategory::RValue,
								pos: this_pos,
								ety: if as_slice {
									ctx.tin.ty_ref(ctx.cre, this_ty, need_mut, expected_as)
								} else {
									kind
								},
							}
							.push(ctx.cre);
						}
						this_expr = Coerce::toward(ctx, kind, this_expr);
					}
				}
			} else {
				let copy = ctx.lang_trait(sum, LangKey::TraitCopy, this_pos)?;
				let mut this_ty = this_ty;
				while let hir::TypeKind::Ref { kind: target, .. } = ctx.get(this_ty).kind
					&& crate::Bounds::implements(ctx, sum, target, copy)
				{
					this_expr = deref_ref(ctx, this_expr);
					this_ty = target;
				}
				TypeMatch::matches(ctx, sum, kind, this_ty, this_pos, None)?;
			}
			this = Some(this_expr);
			false
		}

		// Non Member
		(None, Some(..)) => {
			let fn_name = if let hir::ExprKind::GlobalRef(item) = ctx.cre.get(callee).kind {
				ctx.poit(item).to_string()
			} else {
				panic!()
			};
			ret_err!(
				sum,
				Message::error(
					USE_ASSOCIATED_FUNCTION_SYNTAX_INSTEAD.args(&[&fn_name]),
					Label::new_pos(pos)
				)
			);
		}

		(Some(..), None) => true,
	};

	let own_args = user_args.iter_mut().skip(explicit_self as usize);
	for (arg, param) in izip!(own_args, ctx.extra_get(trait_args).collect_vec()) {
		if let hir::Thing::NamedType(_, param_ty) = *ctx.get(param) {
			*arg = Coerce::toward_param(ctx, param_ty, *arg);
		}
	}

	let args_hir = {
		let mut vec = vec![];

		if let Some(this) = this {
			vec.push(this);
		}

		vec.extend(&user_args);

		ctx.cre.extra(&vec)
	};


	let args_ct = user_args.len() as u32;

	let trait_ct = if explicit_self {
		trait_args.count() + 1
	} else {
		trait_args.count()
	};


	if args_ct != trait_ct {
		let extra1 = if trait_ct > args_ct {
			Some(X_ARGUMENTS_ARE_MISSING.args(&[&(trait_ct - args_ct).to_string()]))
		} else {
			None
		};

		ret_err!(
			sum,
			Message::error(
				FUNCTION_TAKES_X_ARGUMENTS_BUT_X_WERE_SUPPLIED
					.args(&[&trait_ct.to_string(), &args_ct.to_string(),]),
				Label::new_pos(pos)
			) + extra1
		)
	}

	if explicit_self {
		let self_arg = user_args[0];
		let self_ty = ctx.cre.get(self_arg).ety;
		match_arg_with_poly(
			ctx,
			sum,
			self_kind.unwrap(),
			self_ty,
			ctx.cre.get(self_arg).pos,
			&mut poly_resolved,
		)?;

		for (&supp_hir, trt) in izip!(&user_args[1..], ctx.extra_get(trait_args)) {
			let hir::Thing::NamedType(_, trt_ty) = *ctx.get(trt) else {
				unreachable!()
			};

			let supp_ty = ctx.cre.get(supp_hir).ety;

			match_arg_with_poly(
				ctx,
				sum,
				trt_ty,
				supp_ty,
				ctx.cre.get(supp_hir).pos,
				&mut poly_resolved,
			)?;
		}
	} else {
		for (&supp_hir, trt) in izip!(&user_args, ctx.extra_get(trait_args)) {
			let hir::Thing::NamedType(_, trt_ty) = *ctx.get(trt) else {
				unreachable!()
			};

			let supp_ty = ctx.cre.get(supp_hir).ety;

			match_arg_with_poly(
				ctx,
				sum,
				trt_ty,
				supp_ty,
				ctx.cre.get(supp_hir).pos,
				&mut poly_resolved,
			)?;
		}
	}

	let trait_ret = if let Some((r_ism, r_poly)) = poly_resolved {
		instantiate_poly_mut(ctx, trait_ret, r_ism, r_poly)
	} else {
		trait_ret
	};


	let all_args = ctx.cre.extra_get(args_hir).collect_vec();
	if let Some(expr) = LangOp::inline_call(ctx, sum, callee, &all_args, trait_ret, pos)? {
		return Success(expr);
	}

	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::Call {
			callee,
			args: args_hir,
		},
		category: ExprCategory::RValue,
		pos,
		ety: trait_ret,
	};

	Success(ctx.cre.push(this))
}

fn match_arg_with_poly(
	ctx: &Ctx,
	sum: &mut Summary,
	expected: hir::TypeId,
	actual: hir::TypeId,
	pos: Span,
	poly_resolved: &mut Option<(bool, bool)>,
) -> Status<()> {
	if let (
		hir::TypeKind::Ref {
			kind: exp_inner,
			poly_mut: true,
			..
		},
		hir::TypeKind::Ref {
			kind: act_inner,
			ism: act_ism,
			poly_mut: act_poly,
			..
		},
	) = (ctx.get(expected).kind, ctx.get(actual).kind)
	{
		match *poly_resolved {
			None => *poly_resolved = Some((act_ism, act_poly)),
			Some((prev_ism, prev_poly)) => {
				// Intersection: unique only if all poly args are unique.
				*poly_resolved = Some((prev_ism && act_ism, prev_poly && act_poly));
			}
		}
		return TypeMatch::matches(ctx, sum, exp_inner, act_inner, pos, None);
	}
	TypeMatch::matches(ctx, sum, expected, actual, pos, None)
}

pub(crate) fn instantiate_poly_mut(
	ctx: &mut Ctx,
	ty: hir::TypeId,
	resolved_ism: bool,
	resolved_poly: bool,
) -> hir::TypeId {
	match ctx.get(ty).kind {
		hir::TypeKind::Ref {
			kind,
			poly_mut: true,
			addrspace,
			lifetime,
			view,
			..
		} => {
			let inner = instantiate_poly_mut(ctx, kind, resolved_ism, resolved_poly);
			ctx.tin.ty_ref_full(
				ctx.cre,
				inner,
				resolved_ism,
				resolved_poly,
				addrspace,
				lifetime,
				view,
			)
		}
		hir::TypeKind::Tuple(rng) => {
			let orig: Vec<hir::TypeId> = ctx.extra_get(rng).collect();
			let elems: Vec<hir::TypeId> = orig
				.into_iter()
				.map(|t| instantiate_poly_mut(ctx, t, resolved_ism, resolved_poly))
				.collect();
			let new_rng = ctx.cre.extra(&elems);
			hir::Type {
				kind: hir::TypeKind::Tuple(new_rng),
				layout: ctx.get(ty).layout,
				attr: ctx.get(ty).attr,
			}
			.push(ctx.cre)
		}
		_ => ty,
	}
}


// Field Create
#[allow(clippy::too_many_arguments)]
pub fn low_field_create(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	lhs: ast::ExprId,
	(fields, rest): (ast::ThingRng, Option<ast::ExprId>),
	brace_span: Span,
	want: Option<hir::TypeId>,
) -> Status<hir::ExprId> {
	let lhs = ExprLow::low(ctx, fctx, sum, lhs)?;

	// `..old` gives the fields that are not written.
	let old = match rest {
		Some(rest) => {
			let val = ExprLow::low_as(ctx, fctx, sum, rest, want)?;
			let ty = ctx.resolve_infer(ctx.cre.get(val).ety);
			let pos = ctx.src.get(rest).pos;
			// A constant can stand more than once, and so in the value of a global.
			let (root, keep) = match PropLow::is_constant(ctx, val) {
				true => (Root::Expr(val), None),
				false => PatLow::keep(ctx, val, ty, pos),
			};
			Some((Place::of(root), keep, ty, pos))
		}
		None => None,
	};
	let want = old.as_ref().map(|&(_, _, ty, _)| ty).or(want);

	let hir::ExprKind::TypeOf { mut kind } = ctx.cre.get(lhs).kind else {
		ret_err!(
			sum,
			Message::error(
				ONLY_TYPES_CAN_BE_INITIALIZED_IN_THIS_WAY,
				Label::new_pos(brace_span)
			)
		)
	};

	let whole = kind;
	let generic = match ctx.get(kind).kind {
		hir::TypeKind::GenericRaw {
			generic,
			kind: template,
		} => {
			kind = template;
			Some(generic)
		}
		_ => None,
	};


	// Get Keys
	let (keys, sort) = {
		let fields = match ctx.get(kind).kind {
			hir::TypeKind::Struct(fields) | hir::TypeKind::ItemStruct { fields, .. } => fields,
			_ => ret_err!(
				sum,
				Message::error(
					ONLY_TYPES_CAN_BE_INITIALIZED_IN_THIS_WAY,
					Label::new_pos(brace_span)
				)
			),
		};
		let krate = ctx.get_krate(kind.cid());

		let mut keys = FxHashMap::default();
		let mut sort = vec![];

		for id in krate.extra_get(fields) {
			let hir::Thing::NamedType(name, kind) = *krate.get(id) else {
				unreachable!()
			};

			keys.insert(name, (sort.len() as u32, kind));
			sort.push(name);
		}

		(keys, sort)
	};


	// Gived Keys
	let mut gived_keys = {
		let mut gived_keys = FxHashMap::default();
		let toward = generic
			.zip(want)
			.and_then(|(of, want)| Specialization::args_toward(ctx, sum, of, kind, want));

		for id in ctx.src.extra_get(fields) {
			let ast::ThingKind::NamedExpr(name, expr) = ctx.src.get(id).kind else {
				unreachable!()
			};

			let want = keys.get(&name.sid()).map(|&(_, ty)| ty);
			let want = match (generic, &toward) {
				(Some(of), Some(args)) => want.map(|ty| Specialization::spec_type(ctx, sum, of, args, ty)),
				(Some(of), None) => want.filter(|&ty| !GenericImpl::names(ctx, ty, of)),
				(None, _) => want,
			};
			let expr = ExprLow::low_as(ctx, fctx, sum, expr, want)?;

			if let Some(&(idx, _)) = keys.get(&name.sid()) {
				if !Privacy::sees_field(ctx, kind, idx) {
					return Privacy::refuse(sum, name.str(ctx.far), name.into());
				}
				ctx.note_member(name, kind, name.sid());
			} else {
				ret_err!(
					sum,
					Message::error(
						HAS_NO_FIELD_NAMED_X.args(&[name.str(ctx.far)]),
						Label::new_pos(name)
					)
				)
			}


			use std::collections::hash_map::Entry::*;
			match gived_keys.entry(name.sid()) {
				Vacant(entry) => {
					entry.insert((<Ident as Into<Span>>::into(name), expr));
				}

				Occupied(entry) => {
					ret_err!(
						sum,
						Message::error(
							FIELD_X_SPECIFIED_MORE_THAN_ONCE.args(&[name.str(ctx.far)]),
							Label::new_pos(name)
						) + Label::new(entry.get().0, FIRST_DEFINITION_HERE)
					)
				}
			}
		}

		gived_keys
	};


	// Missing Keys
	let mut defaults = vec![];
	{
		let missing_keys: Vec<Sid> = sort
			.iter()
			.filter(|&k| !gived_keys.contains_key(k))
			.copied()
			.collect();

		if let Some((place, _, ty, pos)) = &old {
			let is_it = match generic {
				Some(_) => ctx
					.spec_of_type(*ty)
					.is_some_and(|spec| spec.origin == hir::SpecOrigin::Type(kind)),
				None => *ty == kind,
			};
			if !is_it {
				let (want, found) = (ctx.type_name(sum, kind), ctx.type_name(sum, *ty));
				ret_err!(
					sum,
					Message::error(
						MISMATCHED_TYPES.args(&[&want, &found]),
						Label::new_pos(*pos)
					)
				);
			}
			for sid in missing_keys {
				let idx = keys[&sid].0;
				if !Privacy::sees_field(ctx, *ty, idx) {
					return Privacy::refuse(sum, ctx.sin.str(sid), *pos);
				}
				let val = PatLow::place(ctx, &place.with(Step::Field(idx)), *pos);
				gived_keys.insert(sid, (*pos, val));
			}
		} else {
			let mut emsg = String::new();
			let (off, len, fid) = brace_span.to();

			let mut broken = false;
			for sid in missing_keys {
				let name = (PropAccessor::Default, Ident::new(off, len, fid, sid));
				if Privacy::sees_field(ctx, kind, keys[&sid].0)
					&& let Some(val) = PropLow::constant(ctx, sum, whole, name, brace_span)
				{
					gived_keys.insert(sid, (brace_span, val?));
					defaults.push(sid);
				} else if PropLow::is_broken(ctx, PropAccessor::Default, sid) {
					broken = true;
				} else {
					emsg += &format!("`{}` ", ctx.sin.str(sid));
				}
			}
			emsg.pop();

			if !emsg.is_empty() {
				ret_err!(
					sum,
					Message::error(
						MISSING_FIELDS_X_ININITIALIZER.args(&[&emsg]),
						Label::new_pos(brace_span)
					)
				)
			}
			if broken {
				return Status::Fail;
			}
		}
	};


	// Resort
	let mut sorted: Vec<(hir::TypeId, hir::ExprId)> = sort
		.iter()
		.map(|sid| (keys[sid].1, gived_keys[sid].1))
		.collect();

	if let Some(generic) = generic {
		let want = want.map(|want| (kind, want));
		let given: Vec<_> = std::iter::zip(&sort, &sorted)
			.filter(|(sid, _)| !defaults.contains(sid))
			.map(|(_, &pair)| pair)
			.collect();
		let Some(args) = Specialization::infer_args(ctx, sum, generic, &given, want, it.pos) else {
			ret_err!(
				sum,
				Message::error(
					CANNOT_USE_GENERIC_WITHOUT_SPECIALIZATION,
					Label::new_pos(brace_span)
				)
			);
		};
		kind = Specialization::spec_type(ctx, sum, generic, &args, kind);
		for (ty, val) in &mut sorted {
			*ty = Specialization::spec_type(ctx, sum, generic, &args, *ty);
			if let hir::ExprKind::GenericRaw { kind, .. } = ctx.cre.get(*val).kind {
				*val = Specialization::spec_expr(ctx, sum, generic, &args, kind);
			}
		}
	}

	let mut values = vec![];
	for (ty, expr) in sorted {
		values.push(Coerce::to(ctx, sum, ty, expr, ctx.cre.get(expr).pos)?);
	}
	let fields = ctx.cre.extra(&values);


	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::CombinatedInit { kind, fields },
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: kind,
	};
	let this = ctx.cre.push(this);
	Success(match old.and_then(|(_, keep, ..)| keep) {
		Some(keep) => PatLow::block(ctx, &[keep], Some(this), it.pos),
		None => this,
	})
}


// Member
pub fn low_member(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	rng: ast::ExprRng,
	called: bool,
) -> Status<hir::ExprId> {
	let ids = ctx.src.extra_get(rng).collect_vec();
	let head = ExprLow::low(ctx, fctx, sum, ids[0])?;
	low_member_chain(ctx, sum, it, head, &ids[1..], called)
}

/// `id` as a place; one to assign through takes `IndexMut` for the indexing that leads to it,
/// as in `m[1].y = v` and `m[1][2] = v`.
pub fn low_place(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	id: ast::ExprId,
	want_mut: bool,
	want: Option<hir::TypeId>,
) -> Status<hir::ExprId> {
	let it = ctx.src.get(id);
	match it.kind {
		ast::ExprKind::Index { callee, args } => low_index(ctx, fctx, sum, it, callee, args, want_mut),
		ast::ExprKind::Unary {
			op: ast::UnaryOp::Deref,
			val,
		} if want_mut => super::op_unary_p::low_unary_deref(ctx, fctx, sum, it, val, true),
		ast::ExprKind::Member(rng) if want_mut => {
			let ids = ctx.src.extra_get(rng).collect_vec();
			let head = low_place(ctx, fctx, sum, ids[0], true, None)?;
			low_member_chain(ctx, sum, it, head, &ids[1..], false)
		}
		_ => ExprLow::low_as(ctx, fctx, sum, id, want),
	}
}

/// The members `ids` of `head`, one of the other. Of a field and a method of one name, the last
/// member is the method when it is `called`.
fn low_member_chain(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	head: hir::ExprId,
	ids: &[ast::ExprId],
	called: bool,
) -> Status<hir::ExprId> {
	let mut current_id = head;

	let mut at = 0;
	while let Some(&id) = ids.get(at) {
		err_bypass!(ctx, it.pos, current_id);

		let ast::ExprKind::Nick(ident) = ctx.src.get(id).kind else {
			ret_err!(
				sum,
				Message::error(EXPECTED_IDENTIFIER, Label::new_pos(ctx.src.get(id).pos))
			);
		};


		// Basic Search (fields auto-deref)
		let mut field_base = current_id;
		let mut active_view = hir::ViewMask::NONE;
		while let hir::TypeKind::Ref {
			kind, ism, view, ..
		} = ctx.get(ctx.cre.get(field_base).ety).kind
		{
			if view.is_partial() {
				active_view = view;
			}
			field_base = hir::Expr {
				kind: hir::ExprKind::Deref(field_base, ctx.cmap.volatile_level > 0),
				category: ExprCategory::lvalue(ism || view.uniq != 0),
				pos: ctx.cre.get(field_base).pos,
				ety: kind,
			}
			.push(ctx.cre);
		}

		let bsearch = match ctx.get(ctx.cre.get(field_base).ety).kind {
			hir::TypeKind::Struct(fields) | hir::TypeKind::ItemStruct { fields, .. } => Some(
				low_member_struct(ctx, sum, it, field_base, ident, fields, active_view)?,
			),
			hir::TypeKind::Tuple(items) | hir::TypeKind::ItemTuple { fields: items, .. } => {
				Some(low_member_tuple(ctx, it, field_base, ident, items))
			}

			_ => None,
		}
		.flatten();

		// A method may have the name of a field that is private here.
		let mut hidden = false;
		if let Some(chain) = bsearch {
			let base_ty = ctx.cre.get(field_base).ety;
			hidden = matches!(ctx.cre.get(chain).kind, hir::ExprKind::Field { idx, .. }
				if !Privacy::sees_field(ctx, base_ty, idx));
			if !hidden {
				if called
					&& at + 1 == ids.len()
					&& let Success(method) =
						Infer::lookup_method(ctx, &mut Summary::new(), current_id, ident.sid())
				{
					ctx.note_callee(ident, method);
					return Success(method);
				}
				ctx.note_member(ident, base_ty, ident.sid());
				current_id = chain;
				at += 1;
				continue;
			}
		}


		// Impl Search
		let errors = sum.sumerr();
		let isearch = Infer::lookup_method(ctx, sum, current_id, ident.sid());

		if let Success(chain) = isearch {
			ctx.note_callee(ident, chain);
			current_id = chain;
			at += 1;
			continue;
		}
		if sum.sumerr() > errors {
			return Status::Fail;
		}

		if hidden {
			return Privacy::refuse(sum, ident.str(ctx.far), ident.into());
		}
		// What the value refers to by its impl of `Deref` has the member.
		let base_ty = ctx.resolve_infer(ctx.cre.get(field_base).ety);
		if !matches!(ctx.get(base_ty).kind, hir::TypeKind::Ptr { .. })
			&& let Success(place) =
				super::op_unary_p::deref_place(ctx, &mut Summary::new(), field_base, false, ident.into())
		{
			current_id = place;
			continue;
		}
		if ctx.cmap.broken_members.contains(&ident.sid()) {
			return Status::Fail;
		}
		ret_err!(
			sum,
			Message::error(
				HAS_NO_MEMBER_NAMED_X.args(&[&ctx.type_name(sum, base_ty), ident.str(ctx.far)]),
				Label::new_pos(ident)
			)
		);
	}

	Success(current_id)
}

/// The field `t.0` of a tuple.
fn low_member_tuple(
	ctx: &mut Ctx,
	it: &ast::Expr,
	target: hir::ExprId,
	ident: Ident,
	items: hir::TypeRng,
) -> Option<hir::ExprId> {
	let name = ident.str(ctx.far);
	let idx: u32 = name.parse().ok()?;
	if name.len() > 1 && name.starts_with('0') {
		return None;
	}
	let ety = ctx.extra_get(items).nth(idx as usize)?;
	let field = hir::Expr {
		kind: hir::ExprKind::Field { target, idx },
		category: ctx.cre.get(target).category,
		pos: it.pos,
		ety,
	};
	Some(field.push(ctx.cre))
}

pub fn low_member_struct(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	chain: hir::ExprId,
	ident: Ident,
	fields: hir::ThingRng,
	active_view: hir::ViewMask,
) -> Status<Option<hir::ExprId>> {
	let krate = ctx.get_krate(ctx.cre.get(chain).ety.cid());

	let mut found = None;

	for (idx, id) in krate.extra_get(fields).enumerate() {
		let hir::Thing::NamedType(name, fty) = *krate.get(id) else {
			unreachable!()
		};
		if name == ident.sid() {
			found = Some((idx as u32, fty));
			break;
		}
	}

	let Some(found) = found else {
		return Success(None);
	};

	let category = if active_view.is_partial() {
		if !active_view.has_field(found.0) {
			ret_err!(
				sum,
				Message::error(
					PARTIAL_BORROW_FIELD_NOT_INCLUDED.args(&[ident.str(ctx.far)]),
					Label::new_pos(ident)
				)
			);
		}
		ExprCategory::lvalue(active_view.is_field_uniq(found.0))
	} else {
		ctx.cre.get(chain).category
	};

	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::Field {
			target: chain,
			idx: found.0,
		},
		category,
		pos: it.pos,
		ety: found.1,
	};

	Success(Some(ctx.cre.push(this)))
}
