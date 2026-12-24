// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast as ast;
use qwc_diagnostic::{Status, Summary};
use qwc_hir as hir;

use super::{cond_p::Cond, helper, variant_p::VariantLow};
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
	ctx.loc.push_scope(it.pos);
	let cond = Cond::read(ctx, fctx, sum, cond);
	let then = match cond.is_success() {
		true => ExprLow::low_branch(ctx, fctx, sum, then, want),
		false => Status::Fail,
	};
	ctx.loc.pop_scope();
	let (cond, then) = (cond?, then?);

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
	Status::Success(match elsb {
		Some(elsb) => {
			let always = Cond { steps: vec![] };
			Cond::first_of(ctx, vec![(cond, then), (always, elsb)], ety, it.pos)
		}
		None => cond.choose(ctx, then, &mut |_| None, ety, it.pos),
	})
}
