// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{Label, Message, Status, Summary, msg::*, ret_err};
use qwc_hir::{self as hir, ExprCategory, PushOkApi};
use qwc_ast as ast;

use super::{let_p::LetPattern, pattern_p::PatLow, try_p::TryLow};
use crate::{Ctx, ExprLow, TypeLow, FunCtx, expr_p::Coerce};


// Block
#[allow(clippy::too_many_arguments)]
pub fn low_block(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	rng: ast::ExprRng,
	expr: Option<ast::ExprId>,
	want: Option<hir::TypeId>,
) -> Status<hir::ExprId> {
	ctx.loc.push_scope(it.pos);

	let mut stmt = vec![];
	let mut unreachable = false;

	for id in ctx.src.extra_get(rng) {
		if unreachable {
			let pos = ctx.src.get(id).pos;
			sum.add(Message::warn(
				UNREACHABLE_STATEMENT.args(&[]),
				Label::new_pos(pos),
			));
			break;
		}

		let seqs = ctx.cmap.lit_infer.borrow().seq_mark();
		let hir_id = ExprLow::low(ctx, fctx, sum, id);
		ctx.cmap.lit_infer.borrow_mut().close_seqs(seqs);
		if hir_id.is_fail() {
			ctx.loc.pop_scope();
			return Status::Fail;
		}
		let hir_id = hir_id.unwrap();
		// The names of a pattern belong to this block.
		if let ast::ExprKind::Let { .. } = ctx.src.get(id).kind
			&& let hir::ExprKind::Block { stmt: lets, .. } = ctx.cre.get(hir_id).kind
		{
			stmt.extend(ctx.cre.extra_get(lets));
		} else {
			stmt.push(hir_id);
		}

		let ety = ctx.resolve_infer(ctx.cre.get(hir_id).ety);
		let empty = [ctx.prims.ty_never, ctx.prims.ty_unit, ctx.prims.ty_error];
		if ctx.src.is_bare_stmt(id) && !empty.contains(&ety) {
			let msg = VALUE_OF_X_IS_NOT_USED.args(&[&ctx.type_name(sum, ety)]);
			sum.add(Message::error(msg, Label::new_pos(ctx.src.get(id).pos)));
		}
		if ety == ctx.prims.ty_never {
			unreachable = true;
		}
	}

	let stmt_rng = ctx.cre.extra(&stmt);

	let (expr_hir, is_unreachable) = if unreachable {
		if let Some(id) = expr {
			let pos = ctx.src.get(id).pos;
			sum.add(Message::warn(
				UNREACHABLE_STATEMENT.args(&[]),
				Label::new_pos(pos),
			));
		}
		(None, true)
	} else {
		let expr_hir = match expr {
			Some(id) => {
				let e = ExprLow::low_as(ctx, fctx, sum, id, want);
				if e.is_fail() {
					ctx.loc.pop_scope();
					return Status::Fail;
				}
				Some(e.unwrap())
			}
			None => None,
		};
		(expr_hir, false)
	};

	ctx.loc.pop_scope();

	let ety = if is_unreachable {
		ctx.prims.ty_never
	} else {
		expr_hir
			.map(|id| ctx.cre.get(id).ety)
			.unwrap_or_else(|| ctx.prims.ty_unit)
	};


	// Post
	hir::Expr {
		kind: hir::ExprKind::Block {
			stmt: stmt_rng,
			expr: expr_hir,
		},
		category: ExprCategory::RValue,
		pos: it.pos,
		ety,
	}
	.push_ok(ctx.cre)
}


// Variable
#[allow(clippy::too_many_arguments)]
pub fn low_let(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	item: ast::ExprId,
	kind: Option<ast::TypeId>,
	init: Option<ast::ExprId>,
	ism: bool,
) -> Status<hir::ExprId> {
	if ctx
		.dialect
		.contains(qwc_target::DialectOption::DENY_MUTABLE_VARS)
		&& ism
	{
		ret_err!(
			sum,
			Message::error(
				MUTABLE_VARIABLES_NOT_ALLOWED_IN_DIALECT,
				Label::new_pos(it.pos)
			)
		);
	}

	let Some(init) = init else {
		ret_err!(
			sum,
			Message::error(
				VARIABLE_REQUIRES_INITIALIZER.args(&[ctx.src.get(item).pos.str(ctx.far)]),
				Label::new_pos(it.pos)
			)
		);
	};
	let want = match kind {
		Some(kind) => Some(TypeLow::low(ctx, sum, kind)?),
		None => None,
	};
	let (mut init_hir, elsb) = match ctx.src.get(init).kind {
		// `else` belongs to the `let` if the pattern is one for the value before it.
		ast::ExprKind::Else { lhs, rhs } => {
			let lhs_hir = ExprLow::low(ctx, fctx, sum, lhs)?;
			let ty = ctx.resolve_infer(ctx.cre.get(lhs_hir).ety);
			if PatLow::is_for_present(ctx, item, ty) {
				let of = ctx.src.get(init);
				(TryLow::present_or(ctx, fctx, sum, of, lhs_hir, rhs)?, None)
			} else {
				(lhs_hir, Some(rhs))
			}
		}
		_ => (ExprLow::low_as(ctx, fctx, sum, init, want)?, None),
	};
	let init_ty = ctx.cre.get(init_hir).ety;

	let (kind, pos) = if let (Some(kind), Some(kind_ty)) = (kind, want) {
		let kind_pos = ctx.src.get(kind).pos;

		if init_ty != kind_ty {
			init_hir = Coerce::to(ctx, sum, kind_ty, init_hir, ctx.get(init_hir).pos)?;
		}

		(kind_ty, kind_pos)
	} else {
		let init_pos = ctx.src.get(init).pos;

		(init_ty, init_pos)
	};


	// GPU pointers are logical: they cannot be stored, so they cannot be reassigned either
	if ism
		&& ctx
			.dialect
			.contains(qwc_target::DialectOption::SPECIFIED_ADDRESS_SPACES)
		&& matches!(
			ctx.get(ctx.resolve_infer(kind)).kind,
			hir::TypeKind::Ref { .. } | hir::TypeKind::Ptr { .. }
		) {
		ret_err!(
			sum,
			Message::error(
				MUTABLE_REFERENCE_VARIABLES_NOT_ALLOWED_IN_DIALECT,
				Label::new_pos(it.pos)
			)
		);
	}

	let name = match ctx.src.get(item).kind {
		ast::ExprKind::Nick(name) if elsb.is_none() => Some(name),
		_ => None,
	};
	let Some(span) = name else {
		let val = (init_hir, kind);
		let lets = LetPattern::low(ctx, fctx, sum, item, val, elsb, ism, it.pos)?;
		let stmt = ctx.cre.extra(&lets);
		return hir::Expr {
			kind: hir::ExprKind::Block { stmt, expr: None },
			category: ExprCategory::RValue,
			pos: it.pos,
			ety: ctx.prims.ty_unit,
		}
		.push_ok(ctx.cre);
	};

	// Local Push
	let local_id = ctx.loc.insert(span.sid(), kind, ism, span);

	// is DST
	if ctx.get(kind).layout.is_dynamic() {
		ret_err!(
			sum,
			Message::error(
				DST_TYPES_CANNOT_EXIST_IN_X.args(&["stack"]),
				Label::new_pos(pos)
			)
		);
	}

	if ctx.get(kind).layout.is_meta() {
		ret_err!(
			sum,
			Message::error(
				META_TYPES_CANNOT_EXIST_IN_X.args(&["stack"]),
				Label::new_pos(pos)
			)
		);
	}


	// Post
	hir::Expr {
		kind: hir::ExprKind::Let {
			local: local_id,
			init: init_hir,
		},
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: ctx.prims.ty_unit,
	}
	.push_ok(ctx.cre)
}
