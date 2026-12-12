// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{
	Label, Message, Status, StatusApi, StatusApi2, Summary, msg::*, send_err,
};
use qwc_hir::{self as hir, ExprCategory, PushOkApi};
use qwc_ast as ast;

use crate::{ExprLow, FunCtx, expr_p::const_p, hgen::Ctx, TypeMatch};


// Route
pub fn low_return(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	val: Option<ast::ExprId>,
) -> Status<hir::ExprId> {
	let ret_ty = fctx.ret_ty.status().map_err(|| {
		send_err!(
			sum,
			Message::error(RETURN_OUTSIDE_OF_FUNCTION, Label::new_pos(it.pos))
		)
	})?;

	let val_hir = val
		.map(|id| ExprLow::low(ctx, fctx, sum, id))
		.unwrap_or_else(|| const_p::low_unit(ctx, it))?;
	let val_ty = ctx.cre.get(val_hir).ety;

	TypeMatch::matches(ctx, sum, ret_ty, val_ty, ctx.get(val_hir).pos, None)?;
	//.add(Label::new(fctx.sign_pos, DEFINED_HERE))


	// Post
	hir::Expr {
		kind: hir::ExprKind::Return(val_hir),
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: ctx.prims.ty_never,
	}
	.push_ok(ctx.cre)
}

pub fn low_break(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	val: Option<ast::ExprId>,
) -> Status<hir::ExprId> {
	let val = val.map(|id| ExprLow::low(ctx, fctx, sum, id)).transpose()?;

	let mut lloop = fctx.loops.borrow_mut();

	let lloop = lloop.last_mut().status().map_err(|| {
		send_err!(
			sum,
			Message::error(BREAK_OUTSIDE_OF_LOOP, Label::new_pos(it.pos))
		)
	})?;

	let target = lloop.id;

	match val {
		None => lloop.opt_ty = true,
		Some(val) => {
			let ety = ctx.cre.get(val).ety;

			if let Some(lty) = lloop.ret_ty {
				TypeMatch::matches(ctx, sum, lty, ety, it.pos, None)?;
				lloop.ret_ty = Some(ctx.resolve_infer(lty));
			} else {
				lloop.ret_ty = Some(ety)
			};
		}
	}


	// Post
	let id = hir::Expr {
		kind: hir::ExprKind::Break { target, val },
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: ctx.prims.ty_never,
	}
	.push(ctx.cre);
	lloop.breaks.push(id);
	Status::Success(id)
}

pub fn low_continue(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
) -> Status<hir::ExprId> {
	let target = fctx
		.loops
		.borrow()
		.last()
		.map(|lloop| lloop.id)
		.status()
		.map_err(|| {
			send_err!(
				sum,
				Message::error(CONTINUE_OUTSIDE_OF_LOOP, Label::new_pos(it.pos))
			)
		})?;


	// Post
	hir::Expr {
		kind: hir::ExprKind::Continue { target },
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: ctx.prims.ty_never,
	}
	.push_ok(ctx.cre)
}
