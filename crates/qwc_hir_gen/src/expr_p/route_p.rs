// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{
	CodedMsg, Label, Message, Span, Status, StatusApi, StatusApi2, Summary, msg::*, ret_err, send_err,
};
use qwc_hir::{self as hir, ExprCategory, PushOkApi};
use qwc_ast as ast;

use crate::{
	ExprLow, FunCtx, LoopCtx,
	expr_p::{Coerce, const_p},
	hgen::Ctx,
	TypeMatch,
};


// Route
pub fn low_return(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	label: Option<Span>,
	val: Option<ast::ExprId>,
) -> Status<hir::ExprId> {
	if let Some(label) = label {
		ret_err!(sum, unknown_label(ctx, label));
	}
	let ret_ty = fctx.ret_ty.status().map_err(|| {
		let msg = match fctx.is_closure {
			true => CLOSURE_WITH_RET_NEEDS_ITS_TYPE,
			false => RETURN_OUTSIDE_OF_FUNCTION,
		};
		send_err!(sum, Message::error(msg, Label::new_pos(it.pos)))
	})?;

	let val_hir = val
		.map(|id| ExprLow::low_as(ctx, fctx, sum, id, Some(ret_ty)))
		.unwrap_or_else(|| const_p::low_unit(ctx, it))?;
	let val_hir = Coerce::to(ctx, sum, ret_ty, val_hir, ctx.get(val_hir).pos)?;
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
	label: Option<Span>,
	val: Option<ast::ExprId>,
) -> Status<hir::ExprId> {
	let val = val.map(|id| ExprLow::low(ctx, fctx, sum, id)).transpose()?;

	let mut lloop = fctx.loops.borrow_mut();

	let at = find_loop(ctx, sum, &lloop, label, it.pos, BREAK_OUTSIDE_OF_LOOP)?;
	let lloop = &mut lloop[at];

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
	label: Option<Span>,
) -> Status<hir::ExprId> {
	let loops = fctx.loops.borrow();
	let at = find_loop(ctx, sum, &loops, label, it.pos, CONTINUE_OUTSIDE_OF_LOOP)?;
	let target = loops[at].id;


	// Post
	hir::Expr {
		kind: hir::ExprKind::Continue { target },
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: ctx.prims.ty_never,
	}
	.push_ok(ctx.cre)
}

/// The loop a `break` or a `continue` is for: the innermost one, or the one with its label.
fn find_loop(
	ctx: &Ctx,
	sum: &mut Summary,
	loops: &[LoopCtx],
	label: Option<Span>,
	pos: Span,
	outside: CodedMsg,
) -> Status<usize> {
	let Some(last) = loops.len().checked_sub(1) else {
		ret_err!(sum, Message::error(outside, Label::new_pos(pos)));
	};
	let Some(label) = label else {
		return Status::Success(last);
	};
	let named = |it: &LoopCtx| {
		it.label
			.is_some_and(|l| l.str(ctx.far) == label.str(ctx.far))
	};
	match loops.iter().rposition(named) {
		Some(at) => Status::Success(at),
		None => ret_err!(sum, unknown_label(ctx, label)),
	}
}

fn unknown_label(ctx: &Ctx, label: Span) -> Message {
	let msg = CANNOT_FIND_LOOP_LABEL_X.args(&[label.str(ctx.far)]);
	Message::error(msg, Label::new_pos(label))
}
