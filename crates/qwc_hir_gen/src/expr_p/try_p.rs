// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir::{self as hir, ExprCategory, LangKey, PushOkApi};
use qwc_ast as ast;

use super::{
	Coerce,
	pattern_p::{PatLow, Place, Step},
	variant_p::VariantLow,
};
use crate::{Ctx, ExprLow, FunCtx, TypeMatch};


/// `x!!` and `x?` on a variant with a case bound to `case::some` or `case::ok`.
pub struct TryLow;

impl TryLow {
	/// `x!!`: the value of the present case, or the program stops.
	pub fn unwrap(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		it: &ast::Expr,
		val: ast::ExprId,
	) -> Status<hir::ExprId> {
		Self::low(ctx, fctx, sum, it, val, false)
	}

	/// `x?`: the value of the present case, or the function returns the other case.
	pub fn try_(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		it: &ast::Expr,
		val: ast::ExprId,
	) -> Status<hir::ExprId> {
		Self::low(ctx, fctx, sum, it, val, true)
	}

	/// The case of `ty` that `!!`, `?` and `else` take the value of.
	fn present_of(ctx: &Ctx, sum: &mut Summary, ty: hir::TypeId, pos: Span) -> Status<u32> {
		let Some(case) = VariantLow::present(ctx, ty) else {
			let name = ctx.type_name(sum, ty);
			ret_err!(
				sum,
				Message::error(X_HAS_NO_PRESENT_CASE.args(&[&name]), Label::new_pos(pos))
			);
		};
		Success(case)
	}

	/// `lhs else rhs`
	pub fn or_else(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		it: &ast::Expr,
		lhs: ast::ExprId,
		rhs: ast::ExprId,
	) -> Status<hir::ExprId> {
		let val = ExprLow::low(ctx, fctx, sum, lhs)?;
		Self::present_or(ctx, fctx, sum, it, val, rhs)
	}

	/// What is present in `val`, or `rhs`.
	pub fn present_or(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		it: &ast::Expr,
		val: hir::ExprId,
		rhs: ast::ExprId,
	) -> Status<hir::ExprId> {
		let pos = it.pos;
		let ty = ctx.resolve_infer(ctx.cre.get(val).ety);
		let case = Self::present_of(ctx, sum, ty, ctx.cre.get(val).pos)?;
		let out_ty = VariantLow::payload(ctx, ty, case);

		let rhs = ExprLow::low_as(ctx, fctx, sum, rhs, Some(out_ty))?;
		let rhs = Coerce::to(ctx, sum, out_ty, rhs, ctx.cre.get(rhs).pos)?;

		let (root, keep) = PatLow::keep(ctx, val, ty, pos);
		let place = Place::of(root);
		let whole = PatLow::place(ctx, &place, pos);
		let kind = hir::ExprKind::VariantIs { val: whole, case };
		let cond = PatLow::expr(ctx, kind, pos, ctx.prims.ty_bool);
		let then = PatLow::place(ctx, &place.with(Step::Payload(case)), pos);
		let kind = hir::ExprKind::If {
			cond,
			then,
			elsb: Some(rhs),
		};
		let value = PatLow::expr(ctx, kind, pos, out_ty);
		Success(match keep {
			Some(keep) => PatLow::block(ctx, &[keep], Some(value), pos),
			None => value,
		})
	}

	fn low(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		it: &ast::Expr,
		val: ast::ExprId,
		propagate: bool,
	) -> Status<hir::ExprId> {
		let pos = it.pos;
		let val = ExprLow::low(ctx, fctx, sum, val)?;
		let ty = ctx.resolve_infer(ctx.cre.get(val).ety);

		let present = Self::present_of(ctx, sum, ty, pos)? as usize;
		let cases = VariantLow::cases(ctx, ty).unwrap();
		let out_ty = cases[present].1;

		let local = ctx.loc.insert_hidden(ctx.sin.sid_core(), ty, pos);

		// The other cases, each leaving with a return or a trap.
		let mut chain = None;
		for (case, &(lang, _)) in cases.iter().enumerate().rev() {
			if case == present {
				continue;
			}
			let case = case as u32;
			let leave = if propagate {
				Self::leave(ctx, fctx, sum, local, ty, case, lang, pos)?
			} else {
				Self::expr(ctx, hir::ExprKind::Trap, pos, ctx.prims.ty_never)
			};
			chain = Some(match chain {
				None => leave,
				Some(elsb) => {
					let cond = Self::is(ctx, local, case, pos);
					Self::expr(
						ctx,
						hir::ExprKind::If {
							cond,
							then: leave,
							elsb: Some(elsb),
						},
						pos,
						ctx.prims.ty_never,
					)
				}
			});
		}

		let value = Self::payload(ctx, local, present as u32, pos);
		let expr = match chain {
			None => value,
			Some(elsb) => {
				let cond = Self::is(ctx, local, present as u32, pos);
				Self::expr(
					ctx,
					hir::ExprKind::If {
						cond,
						then: value,
						elsb: Some(elsb),
					},
					pos,
					out_ty,
				)
			}
		};

		let init = Self::expr(
			ctx,
			hir::ExprKind::Let { local, init: val },
			pos,
			ctx.prims.ty_unit,
		);
		let stmt = ctx.cre.extra(&[init]);
		hir::Expr {
			kind: hir::ExprKind::Block {
				stmt,
				expr: Some(expr),
			},
			category: ExprCategory::RValue,
			pos,
			ety: out_ty,
		}
		.push_ok(ctx.cre)
	}

	/// `ret` the case of the function's return type bound to the same key as `case`.
	#[allow(clippy::too_many_arguments)]
	fn leave(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		local: u32,
		ty: hir::TypeId,
		case: u32,
		lang: Option<LangKey>,
		pos: Span,
	) -> Status<hir::ExprId> {
		let ret_ty = fctx.ret_ty.unwrap_or(ctx.prims.ty_unit);
		let target = lang.and_then(|lang| {
			VariantLow::cases(ctx, ret_ty)?
				.iter()
				.position(|&(key, _)| key == Some(lang))
		});
		let Some(target) = target else {
			let (from, to) = (ctx.type_name(sum, ty), ctx.type_name(sum, ret_ty));
			ret_err!(
				sum,
				Message::error(
					CANNOT_RETURN_CASE_X_FROM_X.args(&[&from, &to]),
					Label::new_pos(pos)
				)
			);
		};
		let target = target as u32;

		let payload = Self::payload(ctx, local, case, pos);
		let payload_ty = ctx.cre.get(payload).ety;
		let want = VariantLow::payload(ctx, ret_ty, target);
		TypeMatch::matches(ctx, sum, want, payload_ty, pos, None)?;

		let value = Self::expr(
			ctx,
			hir::ExprKind::VariantNew {
				case: target,
				payload,
			},
			pos,
			ret_ty,
		);
		Success(Self::expr(
			ctx,
			hir::ExprKind::Return(value),
			pos,
			ctx.prims.ty_never,
		))
	}

	fn local(ctx: &mut Ctx, local: u32, pos: Span) -> hir::ExprId {
		let ety = ctx.loc.get_local(local).ty;
		hir::Expr {
			kind: hir::ExprKind::LocalRef(local),
			category: ExprCategory::lvalue(false),
			pos,
			ety,
		}
		.push(ctx.cre)
	}

	fn is(ctx: &mut Ctx, local: u32, case: u32, pos: Span) -> hir::ExprId {
		let val = Self::local(ctx, local, pos);
		Self::expr(
			ctx,
			hir::ExprKind::VariantIs { val, case },
			pos,
			ctx.prims.ty_bool,
		)
	}

	fn payload(ctx: &mut Ctx, local: u32, case: u32, pos: Span) -> hir::ExprId {
		let val = Self::local(ctx, local, pos);
		let ety = VariantLow::payload(ctx, ctx.cre.get(val).ety, case);
		Self::expr(ctx, hir::ExprKind::VariantPayload { val, case }, pos, ety)
	}

	fn expr(ctx: &mut Ctx, kind: hir::ExprKind, pos: Span, ety: hir::TypeId) -> hir::ExprId {
		hir::Expr {
			kind,
			category: ExprCategory::RValue,
			pos,
			ety,
		}
		.push(ctx.cre)
	}
}
