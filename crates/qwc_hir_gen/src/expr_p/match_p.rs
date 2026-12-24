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
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir as hir;

use super::{
	cond_p::Cond,
	cover_p::Cover,
	helper,
	pattern_p::{Pat, PatLow, Place},
	variant_p::VariantLow,
};
use crate::{Ctx, ExprLow, FunCtx};


/// `match x { pattern if cond => value, ... }`, lowered to a chain of `if`s over a hidden local.
pub struct MatchLow;

impl MatchLow {
	#[allow(clippy::too_many_arguments)]
	pub fn low(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		it: &ast::Expr,
		cond: ast::ExprId,
		arms: ast::ThingRng,
		want: Option<hir::TypeId>,
	) -> Status<hir::ExprId> {
		let scrut = ExprLow::low(ctx, fctx, sum, cond)?;
		let scrut_ty = ctx.resolve_infer(ctx.cre.get(scrut).ety);
		let scrut_pos = ctx.src.get(cond).pos;
		let (root, keep) = PatLow::keep(ctx, scrut, scrut_ty, it.pos);
		let place = Place::of(root);

		let mut pats: Vec<Pat> = vec![];
		let mut lowered = vec![];
		let mut last_free = None;
		for (at, arm) in ctx.src.extra_get(arms).enumerate() {
			let ast::ThingKind::MatchArm(pat, guard, body) = ctx.src.get(arm).kind else {
				unreachable!()
			};
			let pat = PatLow::read(ctx, fctx, sum, pat, scrut_ty)?;

			ctx.loc.push_scope(ctx.src.get(arm).pos);
			let arm = (|| {
				let step = Cond::matching(ctx, sum, &place, scrut_ty, &pat, None, scrut_pos)?;
				let mut cond = Cond { steps: vec![step] };
				if let Some(guard) = guard {
					cond.add(ctx, fctx, sum, guard)?;
				}
				let then = ExprLow::low_branch(ctx, fctx, sum, body, want)?;
				Success((cond, then))
			})();
			ctx.loc.pop_scope();
			lowered.push(arm?);

			// An arm with a condition may let its values pass.
			if guard.is_none() {
				pats.push(pat);
				last_free = Some(at);
			}
		}

		if !Cover::all(ctx, &pats.iter().collect::<Vec<_>>(), scrut_ty) {
			let name = ctx.type_name(sum, scrut_ty);
			ret_err!(
				sum,
				Message::error(
					MATCH_DOES_NOT_COVER_X.args(&[&name]),
					Label::new_pos(it.pos)
				)
			);
		}

		let mut ety = None;
		for &(_, then) in &lowered {
			let (then_ty, then_pos) = (ctx.cre.get(then).ety, ctx.cre.get(then).pos);
			ety = Some(match ety {
				None => then_ty,
				Some(prev) => helper::find_duo_res_ty(ctx, sum, then_pos, prev, Some(then_ty))?,
			});
		}
		let ety = ety.unwrap_or(ctx.prims.ty_never);
		for (_, then) in &mut lowered {
			*then = VariantLow::fit(ctx, ety, Some(*then), it.pos).unwrap();
		}

		// The arms without a condition cover every value, so nothing gets past the last of them,
		// and it needs no test. A type without values has no arms.
		let chain = last_free.map(|last| {
			lowered.truncate(last + 1);
			lowered[last].0.always();
			Cond::first_of(ctx, lowered, ety, it.pos)
		});

		let stmt = ctx.cre.extra(&Vec::from_iter(keep));
		let kind = hir::ExprKind::Block { stmt, expr: chain };
		Success(PatLow::expr(ctx, kind, it.pos, ety))
	}
}
