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
	cond_p::Cond,
	pattern_p::{PatLow, Place, Root, Step},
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

	let ety = lctx.ty(ctx, sum, ctx.prims.ty_never, it.pos)?;
	lctx.fit_breaks(ctx, ety);


	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::Loop { id, blok },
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
	let id = new_loop_id(ctx);

	let lctx = LoopCtx {
		id,
		label: block_label(ctx, blok),
		ret_ty: None,
		opt_ty: false,
		breaks: Vec::new(),
	};
	// The condition is looked at in every round, but it is not a part of the loop to leave.
	ctx.loc.push_scope(it.pos);
	let round = (|| {
		let cond = Cond::read(ctx, fctx, sum, cond)?;
		fctx.loops.borrow_mut().push(lctx);
		let blok = ExprLow::low(ctx, fctx, sum, blok);
		let lctx = fctx.loops.borrow_mut().pop().unwrap();
		Success((cond, blok?, lctx))
	})();
	ctx.loc.pop_scope();
	let (cond, blok, lctx) = round?;
	let blok_ty = ctx.cre.get(blok).ety;
	TypeMatch::matches(ctx, sum, ctx.prims.ty_unit, blok_ty, it.pos, None)?;
	let (end, ety) = lctx.end(ctx, fctx, sum, elsb, it.pos)?;


	// Desugar
	let ty_unit = ctx.prims.ty_unit;
	let always = Cond { steps: vec![] };
	let blok = Cond::first_of(ctx, vec![(cond, blok), (always, end)], ty_unit, it.pos);


	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::Loop { id, blok },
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

/// One walk over an iterator: `var it = iter` before the loop, and `let next = it.next()` in it.
struct Walk {
	init_iter: hir::ExprId,
	init_next: hir::ExprId,
	next: Place,
	some: u32,
	item_ty: hir::TypeId,
}

impl Walk {
	fn new(ctx: &mut Ctx, sum: &mut Summary, iter: hir::ExprId, pos: Span) -> Status<Self> {
		let iter = into_iter(ctx, sum, iter, pos)?;
		let iter_ty = ctx.resolve_infer(ctx.cre.get(iter).ety);
		let iter_local = ctx
			.loc
			.insert_hidden_as(ctx.sin.sid_core(), iter_ty, true, pos);
		let init_iter = PatLow::expr(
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
		let self_ref = PatLow::expr(ctx, hir::ExprKind::Ref(place, true), pos, self_ty);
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
		let init_next = PatLow::expr(
			ctx,
			hir::ExprKind::Let {
				local: next_local,
				init: call,
			},
			pos,
			ctx.prims.ty_unit,
		);

		Success(Self {
			init_iter,
			init_next,
			next: Place::of(Root::Local(next_local)),
			some,
			item_ty,
		})
	}

	fn range(
		ctx: &mut Ctx,
		sum: &mut Summary,
		range: ast::ExprId,
		[lhs, rhs]: [hir::ExprId; 2],
		pos: Span,
	) -> Status<Self> {
		let (it, int) = (ctx.src.get(range), ctx.prims.ty_i32);
		let iter = operator_p::low_range_of(ctx, sum, it, lhs, rhs, None, int)?;
		Self::new(ctx, sum, iter, pos)
	}

	fn item(&self) -> Place {
		self.next.with(Step::Payload(self.some))
	}
}

/// What `for` walks over.
enum Source {
	Walk(Walk),
	/// A range whose numbers get their type from the body, as the number of a `let` does from its uses.
	Open {
		range: ast::ExprId,
		ends: [hir::ExprId; 2],
		item: u32,
		item_ty: hir::TypeId,
	},
}

impl Source {
	fn read(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		iter: ast::ExprId,
		pos: Span,
	) -> Status<Self> {
		let it = *ctx.src.get(iter);
		let ast::ExprKind::Binary {
			op: ast::BinaryOp::Range | ast::BinaryOp::RangeEq,
			lhs,
			rhs,
		} = it.kind
		else {
			let iter = ExprLow::low(ctx, fctx, sum, iter)?;
			return Success(Self::Walk(Walk::new(ctx, sum, iter, pos)?));
		};
		let lhs = ExprLow::low(ctx, fctx, sum, lhs)?;
		let rhs = ExprLow::low(ctx, fctx, sum, rhs)?;
		let (lhs_ty, rhs_ty) = (ctx.cre.get(lhs).ety, ctx.cre.get(rhs).ety);
		TypeMatch::matches(ctx, sum, lhs_ty, rhs_ty, it.pos, None)?;
		let item_ty = ctx.resolve_infer(lhs_ty);
		let ends = [lhs, rhs];
		if !matches!(ctx.get(item_ty).kind, hir::TypeKind::InferInt(..)) {
			return Success(Self::Walk(Walk::range(ctx, sum, iter, ends, pos)?));
		}
		let item = ctx.loc.insert_hidden(ctx.sin.sid_core(), item_ty, pos);
		Success(Self::Open {
			range: iter,
			ends,
			item,
			item_ty,
		})
	}

	fn item(&self) -> (Place, hir::TypeId) {
		match self {
			Self::Walk(walk) => (walk.item(), walk.item_ty),
			Self::Open { item, item_ty, .. } => (Place::of(Root::Local(*item)), *item_ty),
		}
	}

	/// The walk, and `body` with the item it reads.
	fn finish(
		self,
		ctx: &mut Ctx,
		sum: &mut Summary,
		body: hir::ExprId,
		pos: Span,
	) -> Status<(Walk, hir::ExprId)> {
		let (range, ends, local) = match self {
			Self::Walk(walk) => return Success((walk, body)),
			Self::Open {
				range, ends, item, ..
			} => (range, ends, item),
		};
		let walk = Walk::range(ctx, sum, range, ends, pos)?;
		let init = PatLow::place(ctx, &walk.item(), pos);
		let bind = hir::ExprKind::Let { local, init };
		let bind = PatLow::expr(ctx, bind, pos, ctx.prims.ty_unit);
		let kind = hir::ExprKind::Block {
			stmt: ctx.cre.extra(&[bind]),
			expr: Some(body),
		};
		Success((walk, PatLow::expr(ctx, kind, pos, ctx.prims.ty_unit)))
	}
}

/// `for pattern in iter { body } else { elsb }`, lowered to
/// `{ var it = iter; loop { let next = it.next(); if next is Some { let pattern = payload; body } else { break elsb } } }`
/// with `next` of `trait::Iterator`.
#[allow(clippy::too_many_arguments)]
pub fn low_for(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	vars: ast::ExprId,
	iter: ast::ExprId,
	blok: ast::ExprId,
	elsb: Option<ast::ExprId>,
) -> Status<hir::ExprId> {
	let pos = it.pos;
	let source = Source::read(ctx, fctx, sum, iter, pos)?;
	let (item, item_ty) = source.item();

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
		let binds = LetPattern::of_place(ctx, fctx, sum, vars, &item, item_ty)?;
		let body = ExprLow::low(ctx, fctx, sum, blok)?;
		let body_ty = ctx.cre.get(body).ety;
		TypeMatch::matches(ctx, sum, ctx.prims.ty_unit, body_ty, pos, None)?;
		let stmt = ctx.cre.extra(&binds);
		Success(PatLow::expr(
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
	let (walk, body) = source.finish(ctx, sum, body?, pos)?;
	let (end, ety) = lctx.end(ctx, fctx, sum, elsb, pos)?;

	let next = PatLow::place(ctx, &walk.next, pos);
	let cond = PatLow::expr(
		ctx,
		hir::ExprKind::VariantIs {
			val: next,
			case: walk.some,
		},
		pos,
		ctx.prims.ty_bool,
	);
	let step = PatLow::expr(
		ctx,
		hir::ExprKind::If {
			cond,
			then: body,
			elsb: Some(end),
		},
		pos,
		ctx.prims.ty_unit,
	);
	let stmt = ctx.cre.extra(&[walk.init_next]);
	let blok = PatLow::expr(
		ctx,
		hir::ExprKind::Block {
			stmt,
			expr: Some(step),
		},
		pos,
		ctx.prims.ty_unit,
	);
	let lop = PatLow::expr(ctx, hir::ExprKind::Loop { id, blok }, pos, ety);

	let stmt = ctx.cre.extra(&[walk.init_iter]);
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


impl LoopCtx {
	/// The type of the loop. `end` is the type of its value when it ends without a `break`.
	fn ty(
		&self,
		ctx: &mut Ctx,
		sum: &mut Summary,
		end: hir::TypeId,
		pos: Span,
	) -> Status<hir::TypeId> {
		let (ty_unit, ty_never) = (ctx.prims.ty_unit, ctx.prims.ty_never);
		let brk = self.ret_ty.map_or(ty_never, |ty| ctx.resolve_infer(ty));
		let end = ctx.resolve_infer(end);
		let without = self.opt_ty || brk == ty_unit || end == ty_unit;
		let val = |ty| if ty == ty_unit { ty_never } else { ty };
		let ty = helper::find_duo_res_ty(ctx, sum, pos, val(brk), Some(val(end)))?;
		match (ty == ty_never, without) {
			(_, false) => Success(ty),
			(true, true) => Success(ty_unit),
			(false, true) => crate::LangVariant::option(ctx, sum, ty, pos),
		}
	}

	/// The `break` of a loop whose condition fails, with the value of its `else`, and the type of the
	/// loop.
	fn end(
		&self,
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		elsb: Option<ast::ExprId>,
		pos: Span,
	) -> Status<(hir::ExprId, hir::TypeId)> {
		let elsb = elsb
			.map(|id| ExprLow::low(ctx, fctx, sum, id))
			.transpose()?;
		let end_ty = elsb.map_or(ctx.prims.ty_unit, |id| ctx.cre.get(id).ety);
		let ety = self.ty(ctx, sum, end_ty, pos)?;
		self.fit_breaks(ctx, ety);
		let pos_end = elsb.map_or(pos, |id| ctx.cre.get(id).pos);
		let kind = hir::ExprKind::Break {
			target: self.id,
			val: VariantLow::fit(ctx, ety, elsb, pos_end),
		};
		let end = PatLow::expr(ctx, kind, pos, ctx.prims.ty_never);
		Success((end, ety))
	}

	/// Fits the values of the `break`s to the type of the loop.
	fn fit_breaks(&self, ctx: &mut Ctx, ety: hir::TypeId) {
		for &brk in &self.breaks {
			let hir::ExprKind::Break { target, val } = ctx.cre.get(brk).kind else {
				unreachable!()
			};
			let pos = ctx.cre.get(brk).pos;
			let val = VariantLow::fit(ctx, ety, val, pos);
			ctx.cre.get_mut(brk).kind = hir::ExprKind::Break { target, val };
		}
	}
}


/// The label on the body of a loop.
fn block_label(ctx: &Ctx, blok: ast::ExprId) -> Option<Span> {
	match ctx.src.get(blok).kind {
		ast::ExprKind::Block { label, .. } => label,
		_ => None,
	}
}

/// Allocates a new `hir::LoopId`, unique in this crate
pub fn new_loop_id(ctx: &mut Ctx) -> hir::LoopId {
	let id = hir::LoopId(ctx.cmap.next_loop_id);
	ctx.cmap.next_loop_id += 1;
	id
}
