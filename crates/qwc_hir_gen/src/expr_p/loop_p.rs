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
	Label, Message, Span,
	Status::{self, Success},
	StatusApi, Summary,
	msg::*,
	ret_err, send_err,
};
use qwc_hir::{self as hir, ExprCategory, LangKey, PushOkApi};

use super::{
	Coerce, helper,
	let_p::LetPattern,
	match_p::{MatchLow, Place, Root, Step},
	operator_p,
	variant_p::VariantLow,
};
use crate::{LangOp, Ctx, ExprLow, FunCtx, HiddenSpace, Infer, LoopCtx, OpUse, TypeMatch};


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
			label: block_label(ctx, blok),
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
		label: block_label(ctx, blok),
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

	// The loop ends when the condition fails, even if its body never gets to its end.
	let blok_ty = match ctx.cre.get(blok).ety {
		ty if ty == ctx.prims.ty_never => ctx.prims.ty_unit,
		ty => ty,
	};
	let ety = helper::find_duo_res_ty(
		ctx,
		sum,
		it.pos,
		blok_ty,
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

/// The iterator `for` walks: `iter` itself, or what `into_iter` of `trait::IntoIterator` gives for
/// a reference or a value that is none.
fn into_iter(
	ctx: &mut Ctx,
	sum: &mut Summary,
	iter: hir::ExprId,
	pos: Span,
) -> Status<hir::ExprId> {
	let iter_ty = ctx.resolve_infer(ctx.cre.get(iter).ety);
	let want = match ctx.get(iter_ty).kind {
		hir::TypeKind::Ref { ism: true, .. } => OpUse::Write,
		_ => OpUse::Value,
	};
	let probe = |ctx: &mut Ctx, key, sid| {
		let trait_ty = ctx.lang_trait(&mut Summary::new(), key, pos)?;
		let scratch = &mut Summary::new();
		Infer::lookup_op(ctx, scratch, trait_ty, iter, None, sid, want, pos)
	};
	let sid = ctx.sin.sid_next();
	Coerce::settle(ctx, iter);
	if probe(ctx, LangKey::TraitIterator, sid).is_success() {
		return Success(iter);
	}
	let sid = ctx.sin.sid_into_iter();
	let Success((fun, ret)) = probe(ctx, LangKey::TraitIntoIterator, sid) else {
		return Success(iter);
	};
	let is_ref = |ctx: &Ctx, ty| {
		matches!(
			ctx.get(ctx.resolve_infer(ty)).kind,
			hir::TypeKind::Ref { .. }
		)
	};
	let borrows = match ctx.get(ctx.cre.get(fun).ety).kind {
		hir::TypeKind::Fun {
			self_kind: Some(this),
			..
		} => is_ref(ctx, this),
		_ => false,
	};
	// A value is walked by reference only when that is written.
	if borrows && !is_ref(ctx, ctx.cre.get(iter).ety) {
		return Success(iter);
	}

	let this = operator_p::op_self(ctx, sum, fun, iter, pos)?;
	LangOp::call(ctx, sum, (fun, ret), &[this], pos)
}

/// `for pattern in iter { body } else { elsb }`, lowered to
/// `{ var it = iter; loop { let next = it.next(); if next is Some { let pattern = payload; body } else { break } } else { elsb } }`
/// with `next` of `trait::Iterator`.
#[allow(clippy::too_many_arguments)]
pub fn low_for(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	vars: ast::PattId,
	iter: ast::ExprId,
	blok: ast::ExprId,
	elsb: Option<ast::ExprId>,
) -> Status<hir::ExprId> {
	let pos = it.pos;
	let iter = ExprLow::low(ctx, fctx, sum, iter)?;
	let iter = into_iter(ctx, sum, iter, pos)?;
	let iter_ty = ctx.resolve_infer(ctx.cre.get(iter).ety);
	let iter_local = ctx
		.loc
		.insert_hidden_as(ctx.sin.sid_core(), iter_ty, true, pos);
	let init_iter = MatchLow::expr(
		ctx,
		hir::ExprKind::Let {
			local: iter_local,
			init: iter,
		},
		pos,
		ctx.prims.ty_unit,
	);

	let place = hir::Expr {
		kind: hir::ExprKind::LocalRef(iter_local),
		category: ExprCategory::LValueMut,
		pos,
		ety: iter_ty,
	}
	.push(ctx.cre);
	let trait_ty = ctx.lang_trait(sum, LangKey::TraitIterator, pos)?;
	let sid = ctx.sin.sid_next();
	let (next_fun, next_ret) =
		Infer::lookup_op(ctx, sum, trait_ty, place, None, sid, OpUse::Value, pos).map_err(|| {
			send_err!(
				sum,
				Message::error(
					X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
						"trait",
						&ctx.type_name(sum, trait_ty),
						&ctx.type_name(sum, iter_ty),
					]),
					Label::new_pos(pos)
				)
			)
		})?;
	// Each `next` borrows the iterator itself again, also when only a reference to it is walked.
	let (place, place_ty) = match ctx.get(iter_ty).kind {
		hir::TypeKind::Ref { kind, ism, .. } => {
			let target = hir::Expr {
				kind: hir::ExprKind::Deref(place, false),
				category: ExprCategory::lvalue(ism),
				pos,
				ety: kind,
			};
			(target.push(ctx.cre), kind)
		}
		_ => (place, iter_ty),
	};
	let self_ty = HiddenSpace::ref_ty(ctx, place, place_ty, true);
	let self_ref = MatchLow::expr(ctx, hir::ExprKind::Ref(place, true), pos, self_ty);
	let call = LangOp::call(ctx, sum, (next_fun, next_ret), &[self_ref], pos)?;
	let next_ret = ctx.resolve_infer(ctx.cre.get(call).ety);
	let (Some(item_ty), Some(some)) = (
		VariantLow::option_inner(ctx, next_ret),
		VariantLow::case_of(ctx, next_ret, LangKey::CaseSome),
	) else {
		let found = ctx.type_name(sum, next_ret);
		ret_err!(
			sum,
			Message::error(
				EXPECTED_BUT_FOUND.args(&["an option", &found]),
				Label::new_pos(pos)
			)
		);
	};
	let next_local = ctx.loc.insert_hidden(ctx.sin.sid_core(), next_ret, pos);
	let init_next = MatchLow::expr(
		ctx,
		hir::ExprKind::Let {
			local: next_local,
			init: call,
		},
		pos,
		ctx.prims.ty_unit,
	);

	let id = new_loop_id(ctx);
	fctx.loops.borrow_mut().push(LoopCtx {
		id,
		label: block_label(ctx, blok),
		ret_ty: None,
		opt_ty: false,
		breaks: Vec::new(),
	});
	ctx.loc.push_scope(pos);
	let body = (|| {
		let root = Place {
			root: Root::Local(next_local),
			steps: vec![],
		};
		let item = root.with(Step::Payload(some));
		let binds = LetPattern::of_place(ctx, sum, vars, &item, item_ty, pos)?;
		let body = ExprLow::low(ctx, fctx, sum, blok)?;
		let body_ty = ctx.cre.get(body).ety;
		TypeMatch::matches(ctx, sum, ctx.prims.ty_unit, body_ty, pos, None)?;
		let stmt = ctx.cre.extra(&binds);
		Success(MatchLow::expr(
			ctx,
			hir::ExprKind::Block {
				stmt,
				expr: Some(body),
			},
			pos,
			ctx.prims.ty_unit,
		))
	})();
	ctx.loc.pop_scope();
	let lctx = fctx.loops.borrow_mut().pop().unwrap();
	let body = body?;
	let elsb = elsb
		.map(|id| ExprLow::low(ctx, fctx, sum, id))
		.transpose()?;
	let ety = helper::find_duo_res_ty(
		ctx,
		sum,
		pos,
		ctx.prims.ty_unit,
		elsb.map(|id| ctx.cre.get(id).ety),
	)?;
	let elsb = fit_breaks(ctx, &lctx, ety, elsb);

	let next = MatchLow::place(
		ctx,
		&Place {
			root: Root::Local(next_local),
			steps: vec![],
		},
		pos,
	);
	let cond = MatchLow::expr(
		ctx,
		hir::ExprKind::VariantIs {
			val: next,
			case: some,
		},
		pos,
		ctx.prims.ty_bool,
	);
	let brk = MatchLow::expr(
		ctx,
		hir::ExprKind::Break {
			target: id,
			val: None,
		},
		pos,
		ctx.prims.ty_never,
	);
	let step = MatchLow::expr(
		ctx,
		hir::ExprKind::If {
			cond,
			then: body,
			elsb: Some(brk),
		},
		pos,
		ctx.prims.ty_unit,
	);
	let stmt = ctx.cre.extra(&[init_next]);
	let blok = MatchLow::expr(
		ctx,
		hir::ExprKind::Block {
			stmt,
			expr: Some(step),
		},
		pos,
		ctx.prims.ty_unit,
	);
	let lop = MatchLow::expr(ctx, hir::ExprKind::Loop { id, blok, elsb }, pos, ety);

	let stmt = ctx.cre.extra(&[init_iter]);
	hir::Expr {
		kind: hir::ExprKind::Block {
			stmt,
			expr: Some(lop),
		},
		category: ExprCategory::RValue,
		pos,
		ety,
	}
	.push_ok(ctx.cre)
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


/// The label on the body of a loop.
fn block_label(ctx: &Ctx, blok: ast::ExprId) -> Option<Span> {
	match ctx.src.get(blok).kind {
		ast::ExprKind::Block { label, .. } => label,
		_ => None,
	}
}

/// Allocates a new `hir::LoopId`, unique in this crate
fn new_loop_id(ctx: &mut Ctx) -> hir::LoopId {
	let id = hir::LoopId(ctx.cmap.next_loop_id);
	ctx.cmap.next_loop_id += 1;
	id
}
