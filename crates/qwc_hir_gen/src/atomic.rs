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
	ret_err,
};
use qwc_hir::{self as hir, LangKey, PushOkApi, Span};

use crate::{Ctx, LangOp, VariantLow};


/// The operations of `Atomic<T>`.
pub struct AtomicLow;

impl AtomicLow {
	/// The operation `op` on `args`: the atomic as a place, the operands, then the orderings.
	/// `None` if the first argument is no `Atomic`.
	pub fn low(
		ctx: &mut Ctx,
		sum: &mut Summary,
		op: hir::AtomicOp,
		args: &[hir::ExprId],
		ety: hir::TypeId,
		pos: Span,
	) -> Status<Option<hir::ExprId>> {
		use hir::{AtomicOp as A, AtomicOrdering as O};

		let atomic_ty = ctx.resolve_infer(ctx.cre.get(args[0]).ety);
		if ctx.lang_type_of(atomic_ty) != Some(LangKey::TypeAtomic) {
			return Success(None);
		}
		let place = Self::value_place(ctx, args[0]);
		let val_ty = ctx.cre.get(place).ety;
		Self::check_operand(ctx, sum, op, val_ty, pos)?;

		let orders = if op == A::CompareExchange { 2 } else { 1 };
		let (vals, orders) = args[1..].split_at(args.len() - 1 - orders);
		let order = Self::ordering(ctx, sum, orders[0])?;
		let fail_order = match orders.get(1) {
			Some(&fail) => Self::ordering(ctx, sum, fail)?,
			None => order,
		};
		let order_pos = ctx.cre.get(*orders.last().unwrap()).pos;
		match op {
			A::Load => Self::check_order(sum, order, O::Release, "a load", order_pos)?,
			A::Store => Self::check_order(sum, order, O::Acquire, "a store", order_pos)?,
			A::CompareExchange => Self::check_order(
				sum,
				fail_order,
				O::Release,
				"a failed `compare_exchange`",
				order_pos,
			)?,
			_ => {}
		}

		let ptr_ty = ctx.tin.ty_ref(ctx.cre, val_ty, false, None);
		let ptr = LangOp::expr(ctx, hir::ExprKind::Ref(place, false), ptr_ty, pos);
		let atomic = |ctx: &mut Ctx, args: &[hir::ExprId], ety| {
			let args = ctx.cre.extra(args);
			let kind = hir::ExprKind::Atomic {
				op,
				order,
				fail_order,
				args,
			};
			LangOp::expr(ctx, kind, ety, pos)
		};

		if op != A::CompareExchange {
			let args: Vec<_> = std::iter::once(ptr).chain(vals.iter().copied()).collect();
			return Success(Some(atomic(ctx, &args, ety)));
		}

		// The exchange happened if the value found is the expected one
		let (let_ptr, ptr) = LangOp::bind(ctx, ptr, pos);
		let (let_expected, expected) = LangOp::bind(ctx, vals[0], pos);
		let found = atomic(ctx, &[ptr, expected, vals[1]], val_ty);
		let (let_found, found) = LangOp::bind(ctx, found, pos);
		let cond = LangOp::expr(
			ctx,
			hir::ExprKind::IntCondition {
				op: hir::IntConditionOp::Eq,
				lhs: found,
				rhs: expected,
			},
			ctx.prims.ty_bool,
			pos,
		);
		let [then, elsb] = [LangKey::CaseOk, LangKey::CaseErr].map(|key| {
			let case = VariantLow::case_of(ctx, ety, key).unwrap();
			let kind = hir::ExprKind::VariantNew {
				case,
				payload: found,
			};
			LangOp::expr(ctx, kind, ety, pos)
		});
		let res = LangOp::expr(
			ctx,
			hir::ExprKind::If {
				cond,
				then,
				elsb: Some(elsb),
			},
			ety,
			pos,
		);
		Success(Some(LangOp::block(
			ctx,
			&[let_ptr, let_expected, let_found],
			res,
			pos,
		)))
	}

	/// `fence(order)`
	pub fn fence(
		ctx: &mut Ctx,
		sum: &mut Summary,
		order: hir::ExprId,
		pos: Span,
	) -> Status<hir::ExprId> {
		let order_pos = ctx.cre.get(order).pos;
		let order = Self::ordering(ctx, sum, order)?;
		if order == hir::AtomicOrdering::Relaxed {
			ret_err!(sum, Self::invalid_order(order, "a fence", order_pos));
		}
		let ty_unit = ctx.prims.ty_unit;
		Success(LangOp::expr(
			ctx,
			hir::ExprKind::AtomicFence(order),
			ty_unit,
			pos,
		))
	}

	/// The value inside the atomic `place`.
	fn value_place(ctx: &mut Ctx, mut place: hir::ExprId) -> hir::ExprId {
		loop {
			let it = *ctx.cre.get(place);
			let ty = ctx.resolve_infer(it.ety);
			let (
				Some(LangKey::TypeAtomic | LangKey::TypeUnsafeCell),
				hir::TypeKind::ItemStruct { fields, .. },
			) = (ctx.lang_type_of(ty), ctx.get(ty).kind)
			else {
				return place;
			};
			let field = ctx.extra_get(fields).next().unwrap();
			let hir::Thing::NamedType(_, ety) = *ctx.get(field) else {
				unreachable!()
			};
			place = hir::Expr {
				kind: hir::ExprKind::Field {
					target: place,
					idx: 0,
				},
				category: it.category,
				pos: it.pos,
				ety,
			}
			.push(ctx.cre);
		}
	}

	fn check_operand(
		ctx: &Ctx,
		sum: &mut Summary,
		op: hir::AtomicOp,
		ty: hir::TypeId,
		pos: Span,
	) -> Status<()> {
		use hir::{AtomicOp as A, TypeKind as T};

		let kind = ctx.get(ctx.resolve_infer(ty)).kind;
		let int = matches!(kind, T::Int(..) | T::ArchInt(_) | T::GenericType { .. });
		let (fits, needs) = match op {
			A::Load | A::Store | A::Exchange | A::CompareExchange => (true, ""),
			A::And | A::Or | A::Xor => (int || kind == T::Bool, "an integer or `bool`"),
			A::Add | A::Sub | A::Min | A::Max => (int, "an integer"),
		};
		if !fits {
			ret_err!(
				sum,
				Message::error(
					X_NEEDS_X_FOUND_X.args(&[
						&format!("fetch_{op:?}").to_lowercase(),
						needs,
						&ctx.type_name(sum, ty)
					]),
					Label::new_pos(pos)
				)
			);
		}
		Success(())
	}

	/// The constant `Ordering` that `id` is.
	fn ordering(ctx: &Ctx, sum: &mut Summary, id: hir::ExprId) -> Status<hir::AtomicOrdering> {
		let it = ctx.cre.get(id);
		if let hir::ExprKind::Const(cons) = it.kind
			&& let Some(val) = cons.int_bits()
			&& let Some(&order) = hir::AtomicOrdering::ALL.get(val as usize)
		{
			return Success(order);
		}
		ret_err!(
			sum,
			Message::error(ATOMIC_ORDERING_MUST_BE_CONSTANT, Label::new_pos(it.pos))
		)
	}

	/// `what` takes neither `refused` nor `AcqRel`.
	fn check_order(
		sum: &mut Summary,
		order: hir::AtomicOrdering,
		refused: hir::AtomicOrdering,
		what: &str,
		pos: Span,
	) -> Status<()> {
		if order == hir::AtomicOrdering::AcqRel || order == refused {
			ret_err!(sum, Self::invalid_order(order, what, pos));
		}
		Success(())
	}

	fn invalid_order(order: hir::AtomicOrdering, what: &str, pos: Span) -> Message {
		Message::error(
			ORDERING_X_IS_NOT_VALID_FOR_X.args(&[&format!("{order:?}"), what]),
			Label::new_pos(pos),
		)
	}
}
