// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast as ast;
use qwc_diagnostic::{Label, Message, Status, Summary, msg::*, ret_err};
use qwc_hir::{self as hir, ExprCategory, PushOkApi};

use super::{helper, variant_p::VariantLow};
use crate::{ExprLow, Ctx, FunCtx};


// Condition
#[allow(clippy::too_many_arguments)]
pub fn low_if(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	cond: ast::ExprId,
	then: ast::ExprId,
	elsb: Option<ast::ExprId>,
	want: Option<hir::TypeId>,
) -> Status<hir::ExprId> {
	let cond_ast = ctx.src.get(cond);
	let cond = ExprLow::low(ctx, fctx, sum, cond)?;
	let cond_ty = (ctx.cre.get(cond) as &hir::Expr).ety;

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


	let then = ExprLow::low_branch(ctx, fctx, sum, then, want)?;

	let elsb = match elsb {
		Some(id) => Some(ExprLow::low_branch(ctx, fctx, sum, id, want)?),
		// `if c { x }` is a `?T`, which is what is expected here.
		None => want
			.filter(|&want| ctx.cre.get(then).ety == want)
			.and_then(|want| VariantLow::option_inner(ctx, want).map(|_| want))
			.map(|want| VariantLow::none(ctx, want, it.pos)),
	};

	let ety = helper::find_duo_res_ty(
		ctx,
		sum,
		it.pos,
		ctx.cre.get(then).ety,
		Some(
			elsb
				.map(|id| ctx.cre.get(id).ety)
				.unwrap_or(ctx.prims.ty_unit),
		),
	)?;


	let then = VariantLow::fit(ctx, ety, Some(then), it.pos).unwrap();
	let elsb = match elsb {
		Some(_) => VariantLow::fit(ctx, ety, elsb, it.pos),
		None if ety != ctx.prims.ty_unit => VariantLow::fit(ctx, ety, None, it.pos),
		None => None,
	};

	// Post
	hir::Expr {
		kind: hir::ExprKind::If { cond, then, elsb },
		category: ExprCategory::RValue,
		pos: it.pos,
		ety,
	}
	.push_ok(ctx.cre)
}
