// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast as ast;
use qwc_diagnostic::{
	Label, Message,
	Status::{self, Success},
	StatusApi, Summary,
	msg::*,
	ret_err,
};
use qwc_hir::{self as hir, ExprCategory};

use super::{helper, variant_p::VariantLow};
use crate::{Ctx, ExprLow, FunCtx, LoopCtx, TypeMatch};


// Loop
pub fn low_loop(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	blok: ast::ExprId,
	elsb: Option<ast::ExprId>,
) -> Status<hir::ExprId> {
	let id = new_loop_id(ctx);

	let (blok, lctx) = {
		let lctx = LoopCtx {
			id,
			ret_ty: None,
			opt_ty: false,
			breaks: Vec::new(),
		};

		fctx.loops.borrow_mut().push(lctx);
		let blok_hir = ExprLow::low(ctx, fctx, sum, blok);

		let check = (|| {
			let ast::ExprKind::Block { expr, .. } = ctx.src.get(blok).kind else {
				unreachable!()
			};

			let Some(expr) = expr else { return Success(()) };

			let expr_hir = ExprLow::low(ctx, fctx, sum, expr)?;
			let expr_ty = ctx.cre.get(expr_hir).ety;

			TypeMatch::matches(
				ctx,
				sum,
				ctx.prims.ty_unit,
				expr_ty,
				ctx.get(expr_hir).pos,
				None,
			)
			//.add(Suggestion::new(YOU_MIGHT_HAVE_MEANT_TO_BREAK_THE_LOOP, Applicability::MaybeIncorrect, format!("{} {}{}", "break", expr_pos.str(ctx.far), ";"), Label::new_pos(expr_pos)))
		})();
		let lctx = fctx.loops.borrow_mut().pop().unwrap();

		check?;
		(blok_hir?, lctx)
	};

	let ety = match (lctx.opt_ty, lctx.ret_ty) {
		(false, None) => ctx.prims.ty_never,
		(true, None) => ctx.prims.ty_unit,

		(false, Some(ty)) => ty,

		(true, Some(ty)) => crate::LangVariant::option(ctx, sum, ty, it.pos)?,
	};

	let elsb = elsb
		.map(|id| ExprLow::low(ctx, fctx, sum, id))
		.transpose()?;

	let ety = helper::find_duo_res_ty(ctx, sum, it.pos, ety, elsb.map(|id| ctx.get(id).ety))?;
	let elsb = fit_breaks(ctx, &lctx, ety, elsb);


	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::Loop { id, blok, elsb },
		category: ExprCategory::RValue,
		pos: it.pos,
		ety,
	};

	Success(ctx.cre.push(this))
}

pub fn low_while(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	cond: ast::ExprId,
	blok: ast::ExprId,
	elsb: Option<ast::ExprId>,
) -> Status<hir::ExprId> {
	let cond_ast = ctx.src.get(cond);
	let cond = ExprLow::low(ctx, fctx, sum, cond)?;
	let cond_ty = ctx.cre.get(cond).ety;

	if cond_ty != ctx.prims.ty_bool {
		let found_ty = ctx.type_name(sum, cond_ty);
		ret_err!(
			sum,
			Message::error(
				EXPECTED_BUT_FOUND.args(&["bool", &found_ty]),
				Label::new(cond_ast.pos, EXPECTED_X.args(&["bool"])),
			)
		);
	}

	let id = new_loop_id(ctx);

	fctx.loops.borrow_mut().push(LoopCtx {
		id,
		ret_ty: None,
		opt_ty: false,
		breaks: Vec::new(),
	});
	let blok_res = ExprLow::low(ctx, fctx, sum, blok);
	let lctx = fctx.loops.borrow_mut().pop().unwrap();
	let blok = blok_res?;
	let elsb = elsb
		.map(|id| ExprLow::low(ctx, fctx, sum, id))
		.transpose()?;

	let ety = helper::find_duo_res_ty(
		ctx,
		sum,
		it.pos,
		ctx.cre.get(blok).ety,
		elsb.map(|id| ctx.cre.get(id).ety),
	)?;
	let elsb = fit_breaks(ctx, &lctx, ety, elsb);


	// Desugar
	let brk = hir::Expr {
		kind: hir::ExprKind::Break {
			target: id,
			val: None,
		},
		category: hir::ExprCategory::RValue,
		pos: it.pos,
		ety: ctx.prims.ty_never,
	};
	let brk = ctx.cre.push(brk);

	let if_expr = hir::Expr {
		kind: hir::ExprKind::If {
			cond,
			then: blok,
			elsb: Some(brk),
		},
		category: hir::ExprCategory::RValue,
		pos: it.pos,
		ety: ctx.prims.ty_unit,
	};
	let if_expr = ctx.cre.push(if_expr);


	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::Loop {
			id,
			blok: if_expr,
			elsb,
		},
		category: hir::ExprCategory::RValue,
		pos: it.pos,
		ety,
	};

	Success(ctx.cre.push(this))
}


/// Fits the values of the loop's `break`s and of its `else` to the loop's type `ety`.
fn fit_breaks(
	ctx: &mut Ctx,
	lctx: &LoopCtx,
	ety: hir::TypeId,
	elsb: Option<hir::ExprId>,
) -> Option<hir::ExprId> {
	for &brk in &lctx.breaks {
		let hir::ExprKind::Break { target, val } = ctx.cre.get(brk).kind else {
			unreachable!()
		};
		let pos = ctx.cre.get(brk).pos;
		let val = VariantLow::fit(ctx, ety, val, pos);
		ctx.cre.get_mut(brk).kind = hir::ExprKind::Break { target, val };
	}
	let pos = elsb.map(|id| ctx.cre.get(id).pos)?;
	VariantLow::fit(ctx, ety, elsb, pos)
}


/// Allocates a new `hir::LoopId`, unique in this crate
fn new_loop_id(ctx: &mut Ctx) -> hir::LoopId {
	let id = hir::LoopId(ctx.cmap.next_loop_id);
	ctx.cmap.next_loop_id += 1;
	id
}
