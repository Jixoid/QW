// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_comptime::{Evaluator, GetConst};
use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir as hir;
use qwc_ast as ast;

use super::match_p::{MatchLow, Place, Root, Step};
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
				let fields: Vec<hir::TypeId> = match ctx.get(ty).kind {
					hir::TypeKind::Tuple(fields) | hir::TypeKind::ItemTuple { fields, .. } => {
						ctx.get_krate(ty.cid()).extra_get(fields).collect()
					}
					_ => return self.mismatch(ctx, sum, "a tuple", ty),
				};
				let subs: Vec<_> = ctx.src.extra_get(rng).collect();
				let steps = self.spread(ctx, sum, &subs, fields.len(), ty)?;
				for (sub, idx) in steps {
					let inner = place.with(Step::Field(idx));
					self.bind(ctx, sum, sub, &inner, fields[idx as usize])?;
				}
				Success(())
			}
			ast::Patt::Array(rng) => {
				let hir::TypeKind::Array(elem, ext) = ctx.get(ty).kind else {
					return self.mismatch(ctx, sum, "an array", ty);
				};
				let len = Evaluator::new(ctx.get_krate(ext.cid()))
					.eval(sum, ext)?
					.get_u64(sum)?;
				let subs: Vec<_> = ctx.src.extra_get(rng).collect();
				let steps = self.spread(ctx, sum, &subs, len as usize, ty)?;
				for (sub, idx) in steps {
					let inner = place.with(Step::Elem(idx));
					self.bind(ctx, sum, sub, &inner, elem)?;
				}
				Success(())
			}
		}
	}

	/// The index of each sub-pattern among `len` values; one `..` stands for the ones left out.
	fn spread(
		&self,
		ctx: &mut Ctx,
		sum: &mut Summary,
		subs: &[ast::PattId],
		len: usize,
		ty: hir::TypeId,
	) -> Status<Vec<(ast::PattId, u32)>> {
		let rests: Vec<usize> = (0..subs.len())
			.filter(|&i| matches!(ctx.src.get(subs[i]), ast::Patt::Rest))
			.collect();
		let fits = match rests[..] {
			[] => subs.len() == len,
			[_] => subs.len() - 1 <= len,
			_ => ret_err!(
				sum,
				Message::error(REST_ONLY_ONCE_INSIDE_A_LIST, Label::new_pos(self.pos))
			),
		};
		if !fits {
			let name = ctx.type_name(sum, ty);
			ret_err!(
				sum,
				Message::error(
					X_HAS_X_VALUES_PATTERN_HAS_X.args(&[
						&name,
						&len.to_string(),
						&(subs.len() - rests.len()).to_string()
					]),
					Label::new_pos(self.pos)
				)
			);
		}

		let skipped = len + rests.len() - subs.len();
		let mut out = vec![];
		let mut idx = 0;
		for (i, &sub) in subs.iter().enumerate() {
			if rests.contains(&i) {
				idx += skipped;
			} else {
				out.push((sub, idx as u32));
				idx += 1;
			}
		}
		Success(out)
	}

	fn mismatch(&self, ctx: &Ctx, sum: &mut Summary, what: &str, ty: hir::TypeId) -> Status<()> {
		let name = ctx.type_name(sum, ty);
		ret_err!(
			sum,
			Message::error(
				X_PATTERN_CANNOT_DESTRUCTURE_X.args(&[what, &name]),
				Label::new_pos(self.pos)
			)
		)
	}
}
