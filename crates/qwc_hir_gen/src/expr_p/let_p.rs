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
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir as hir;

use super::{
	cover_p::Cover,
	pattern_p::{Pat, PatLow, Place, Root},
};
use crate::{Ctx, ExprLow, FunCtx};


/// `let (a, b) = x;` and `let Some(a) = x else { ret; };`: the value goes into a hidden local
/// and each name is bound to the part of it at its place.
pub struct LetPattern;

impl LetPattern {
	/// The statements that bind the names, for the block the pattern stands in. `elsb` is what
	/// happens to a value that does not fit; without one every value has to.
	#[allow(clippy::too_many_arguments)]
	pub fn low(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		patt: ast::ExprId,
		(init, ty): (hir::ExprId, hir::TypeId),
		elsb: Option<ast::ExprId>,
		ism: bool,
		pos: Span,
	) -> Status<Vec<hir::ExprId>> {
		let pat = PatLow::read(ctx, fctx, sum, patt, ty)?;
		let is_path = PatLow::is_path(ctx, init);
		let init = match is_path {
			true => init,
			// The block ends the temporaries of `init` with the statement.
			false => PatLow::block(ctx, &[], Some(init), pos),
		};
		let (root, keep) = PatLow::keep(ctx, init, ty, pos);
		let place = Place::of(root);
		let mut lets = Vec::from_iter(keep);

		if let Some(elsb) = elsb {
			lets.extend(Self::check(ctx, fctx, sum, &place, ty, &pat, elsb, pos)?);
		} else {
			Self::always_fits(ctx, sum, patt, &pat, ty)?;
		}
		lets.extend(Self::binds(ctx, sum, &place, ty, &pat, ism)?);
		if elsb.is_none()
			&& let Root::Local(_) = root
		{
			// What no name took ends here.
			lets.push(PatLow::place(ctx, &place, pos));
		}
		Success(lets)
	}

	/// The statements that bind the names to the parts of what is at `place`.
	pub fn of_place(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		patt: ast::ExprId,
		place: &Place,
		ty: hir::TypeId,
	) -> Status<Vec<hir::ExprId>> {
		let pat = PatLow::read(ctx, fctx, sum, patt, ty)?;
		Self::always_fits(ctx, sum, patt, &pat, ty)?;
		Self::binds(ctx, sum, place, ty, &pat, false)
	}

	fn binds(
		ctx: &mut Ctx,
		sum: &mut Summary,
		place: &Place,
		ty: hir::TypeId,
		pat: &Pat,
		ism: bool,
	) -> Status<Vec<hir::ExprId>> {
		let mut binds = vec![];
		PatLow::binds(ctx, sum, place, ty, pat, None, &mut binds)?;
		Success(PatLow::lets(ctx, binds, ism))
	}

	/// `elsb`, which leaves the block, for a value that does not fit.
	#[allow(clippy::too_many_arguments)]
	fn check(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		place: &Place,
		ty: hir::TypeId,
		pat: &Pat,
		elsb: ast::ExprId,
		pos: Span,
	) -> Status<Option<hir::ExprId>> {
		let leave = ExprLow::low(ctx, fctx, sum, elsb)?;
		if ctx.cre.get(leave).ety != ctx.prims.ty_never {
			ret_err!(
				sum,
				Message::error(
					ELSE_OF_LET_HAS_TO_LEAVE,
					Label::new_pos(ctx.src.get(elsb).pos)
				)
			);
		}
		let Some(cond) = PatLow::test(ctx, sum, place, ty, pat, pos)? else {
			return Success(None);
		};
		let kind = hir::ExprKind::If {
			cond,
			then: PatLow::block(ctx, &[], None, pos),
			elsb: Some(leave),
		};
		Success(Some(PatLow::expr(ctx, kind, pos, ctx.prims.ty_unit)))
	}

	fn always_fits(
		ctx: &Ctx,
		sum: &mut Summary,
		patt: ast::ExprId,
		pat: &Pat,
		ty: hir::TypeId,
	) -> Status<()> {
		if Cover::all(ctx, &[pat], ty) {
			return Success(());
		}
		let name = ctx.type_name(sum, ty);
		ret_err!(
			sum,
			Message::error(
				PATTERN_MAY_NOT_FIT_X.args(&[&name]),
				Label::new_pos(ctx.src.get(patt).pos)
			)
		)
	}
}
