// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir as hir;
use qwc_ast as ast;

use super::{
	list_p::List,
	match_p::{MatchLow, Place, Root},
};
use crate::Ctx;


/// `let (a, b) = x;` and `let [a, .., z] = x;`: the value goes into a hidden local and each
/// name is bound to the part of it at its place.
pub struct LetPattern {
	ism: bool,
	pos: Span,
	lets: Vec<hir::ExprId>,
}

impl LetPattern {
	/// The statements that bind the names, for the block the pattern stands in.
	pub fn low(
		ctx: &mut Ctx,
		sum: &mut Summary,
		patt: ast::PattId,
		init: hir::ExprId,
		ty: hir::TypeId,
		ism: bool,
		pos: Span,
	) -> Status<Vec<hir::ExprId>> {
		let mut this = Self {
			ism,
			pos,
			lets: vec![],
		};
		// Like in a `match`, what a place holds is only taken by the names bound to it.
		if MatchLow::is_path(ctx, init) {
			let root = Place {
				root: Root::Expr(init),
				steps: vec![],
			};
			this.bind(ctx, sum, patt, &root, ty)?;
			return Success(this.lets);
		}

		// The block ends the temporaries of `init` with the statement.
		let stmt = ctx.cre.extra::<hir::Expr>(&[]);
		let init_ty = ctx.cre.get(init).ety;
		let init = MatchLow::expr(
			ctx,
			hir::ExprKind::Block {
				stmt,
				expr: Some(init),
			},
			pos,
			init_ty,
		);
		let local = ctx.loc.insert_hidden(ctx.sin.sid_core(), ty, pos);
		let unit = ctx.prims.ty_unit;
		let hidden = MatchLow::expr(ctx, hir::ExprKind::Let { local, init }, pos, unit);
		this.lets.push(hidden);
		let root = Place {
			root: Root::Local(local),
			steps: vec![],
		};
		this.bind(ctx, sum, patt, &root, ty)?;
		// What no name took ends here.
		let rest = MatchLow::place(ctx, &root, pos);
		this.lets.push(rest);
		Success(this.lets)
	}

	/// The statements that bind the names to the parts of what is at `place`.
	pub fn of_place(
		ctx: &mut Ctx,
		sum: &mut Summary,
		patt: ast::PattId,
		place: &Place,
		ty: hir::TypeId,
		pos: Span,
	) -> Status<Vec<hir::ExprId>> {
		let mut this = Self {
			ism: false,
			pos,
			lets: vec![],
		};
		this.bind(ctx, sum, patt, place, ty)?;
		Success(this.lets)
	}

	fn bind(
		&mut self,
		ctx: &mut Ctx,
		sum: &mut Summary,
		patt: ast::PattId,
		place: &Place,
		ty: hir::TypeId,
	) -> Status<()> {
		let ty = ctx.resolve_infer(ty);
		match *ctx.src.get(patt) {
			ast::Patt::One(name) => {
				let init = MatchLow::place(ctx, place, self.pos);
				let local = ctx.loc.insert(name.sid(), ty, self.ism, name);
				let it = MatchLow::expr(
					ctx,
					hir::ExprKind::Let { local, init },
					self.pos,
					ctx.prims.ty_unit,
				);
				self.lets.push(it);
				Success(())
			}
			ast::Patt::Under => Success(()),
			ast::Patt::Rest => ret_err!(
				sum,
				Message::error(REST_ONLY_ONCE_INSIDE_A_LIST, Label::new_pos(self.pos))
			),
			ast::Patt::Tuple(rng) => {
				let list = List::tuple(ctx, sum, ty, self.pos)?;
				self.bind_list(ctx, sum, rng, place, &list)
			}
			ast::Patt::Array(rng) => {
				let list = List::array(ctx, sum, ty, self.pos)?;
				self.bind_list(ctx, sum, rng, place, &list)
			}
		}
	}

	fn bind_list(
		&mut self,
		ctx: &mut Ctx,
		sum: &mut Summary,
		subs: ast::PattRng,
		place: &Place,
		list: &List,
	) -> Status<()> {
		let subs: Vec<_> = ctx.src.extra_get(subs).collect();
		let is_rest = |&sub: &ast::PattId| matches!(ctx.src.get(sub), ast::Patt::Rest);
		let rests: Vec<bool> = subs.iter().map(is_rest).collect();
		for (sub, idx) in list.spread(ctx, sum, &rests, self.pos)? {
			let (step, ty) = list.part(idx);
			self.bind(ctx, sum, subs[sub], &place.with(step), ty)?;
		}
		Success(())
	}
}
