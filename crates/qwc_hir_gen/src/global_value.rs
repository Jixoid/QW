// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_comptime::Evaluator;
use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir::{self as hir, ExprKind};
use itertools::Itertools;

use crate::{Bounds, Ctx, VariantLow};


/// The values of global variables, which must be known while compiling.
pub struct GlobalValue;

impl GlobalValue {
	/// Replaces the value of every global of this crate by a constant.
	pub fn compute_all(ctx: &mut Ctx, sum: &mut Summary) {
		for idx in 0..ctx.cre.len::<hir::Item>() {
			let item = ctx.cre.id_at::<hir::Item>(idx);
			let hir::ItemKind::Variable {
				expr: Some(expr), ..
			} = ctx.cre.get(item).kind
			else {
				continue;
			};
			let pos = ctx.cre.get(expr).pos;
			let Success(value) = Self::constant(ctx, sum, expr, pos) else {
				continue;
			};
			if let hir::ItemKind::Variable { expr, .. } = &mut ctx.cre.get_mut(item).kind {
				*expr = Some(value);
			}
		}
	}

	/// `id` as a tree of constants of this crate.
	fn constant(ctx: &mut Ctx, sum: &mut Summary, id: hir::ExprId, pos: Span) -> Status<hir::ExprId> {
		let whole = Evaluator::new(ctx.cre, ctx.ideps)
			.for_global()
			.reduce(sum, id)?;
		let it = *ctx.get(id);
		if whole != id {
			Self::check_copied(ctx, sum, id)?;
			return Self::constant(ctx, sum, whole, pos);
		}

		let kind = match it.kind {
			ExprKind::Const(hir::Const::Array(ty, items)) => {
				let items = Self::constants(ctx, sum, items, pos)?;
				ExprKind::Const(hir::Const::Array(ty, items))
			}
			ExprKind::CombinatedInit { kind, fields } => ExprKind::CombinatedInit {
				kind,
				fields: Self::constants(ctx, sum, fields, pos)?,
			},
			ExprKind::Repeat { items, count } => ExprKind::Repeat {
				items: Self::constants(ctx, sum, items, pos)?,
				count: Self::constant(ctx, sum, count, pos)?,
			},
			// A value whose cases all carry the same layout: at most one of them has data.
			ExprKind::VariantNew { case, payload } if Self::has_one_payload(ctx, it.ety) => {
				ExprKind::VariantNew {
					case,
					payload: Self::constant(ctx, sum, payload, pos)?,
				}
			}
			ExprKind::GlobalRef(item) if matches!(ctx.get(item).kind, hir::ItemKind::Function { .. }) => {
				it.kind
			}
			_ => ExprKind::Const(
				Evaluator::new(ctx.cre, ctx.ideps)
					.for_global()
					.eval(sum, id)?,
			),
		};
		if id.cid() == ctx.cre.cid() && kind == it.kind {
			return Success(id);
		}
		Success(ctx.cre.push(hir::Expr { kind, pos, ..it }))
	}

	fn has_one_payload(ctx: &Ctx, ty: hir::TypeId) -> bool {
		VariantLow::cases(ctx, ty).is_some_and(|cases| {
			let data = |&(_, ty): &(_, hir::TypeId)| !matches!(ctx.get(ty).kind, hir::TypeKind::Unit);
			cases.iter().filter(|case| data(case)).count() <= 1
		})
	}

	fn constants(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ids: hir::ExprRng,
		pos: Span,
	) -> Status<hir::ExprRng> {
		let mut values = vec![];
		for id in ctx.extra_get(ids).collect_vec() {
			values.push(Self::constant(ctx, sum, id, pos)?);
		}
		Success(ctx.cre.extra(&values))
	}

	/// Reports a value that is not `Copy` taken from another global, which keeps it.
	fn check_copied(ctx: &mut Ctx, sum: &mut Summary, id: hir::ExprId) -> Status<()> {
		let it = *ctx.get(id);
		let mut root = it.kind;
		let item = loop {
			root = match root {
				ExprKind::GlobalRef(item) => break item,
				ExprKind::Field { target, .. } | ExprKind::Index { target, .. } => ctx.get(target).kind,
				_ => return Success(()),
			};
		};
		let copy = ctx.lang_trait(sum, hir::LangKey::TraitCopy, it.pos)?;
		if !Bounds::implements(ctx, sum, it.ety, copy) {
			let name = ctx.get(item).name.map_or("", |name| ctx.sin.str(name));
			ret_err!(
				sum,
				Message::error(
					CANNOT_MOVE_OUT_OF_GLOBAL.args(&[name]),
					Label::new_pos(it.pos)
				)
			);
		}
		Success(())
	}
}
