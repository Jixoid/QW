// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{Label, Message, Status, Summary, msg::*, ret_err};
use qwc_hir::{self as hir};
use qwc_ast as ast;

use crate::{Ctx, TypeLow};


pub fn low_option(ctx: &mut Ctx, sum: &mut Summary, kind: ast::TypeId) -> Status<hir::TypeId> {
	let hir_kind = TypeLow::low(ctx, sum, kind)?;

	// Check
	let pos = ctx.src.get(kind).pos;

	if is_unsized(ctx, hir_kind) {
		ret_err!(
			sum,
			Message::error(
				DST_TYPES_CANNOT_EXIST_IN_X.args(&["option"]),
				Label::new_pos(pos)
			)
		)
	}


	// Post
	Status::Success(ctx.tin.ty_option(ctx.cre, ctx.ideps, hir_kind))
}

pub fn low_result(
	ctx: &mut Ctx,
	sum: &mut Summary,
	sub: ast::TypeId,
	err: ast::TypeId,
) -> Status<hir::TypeId> {
	let hir_sub = TypeLow::low(ctx, sum, sub)?;
	let hir_err = TypeLow::low(ctx, sum, err)?;

	// Check
	if is_unsized(ctx, hir_sub) {
		ret_err!(
			sum,
			Message::error(
				DST_TYPES_CANNOT_EXIST_IN_X.args(&["result"]),
				Label::new_pos(ctx.src.get(sub).pos)
			)
		)
	}
	if is_unsized(ctx, hir_err) {
		ret_err!(
			sum,
			Message::error(
				DST_TYPES_CANNOT_EXIST_IN_X.args(&["result"]),
				Label::new_pos(ctx.src.get(err).pos)
			)
		)
	}

	// Post
	Status::Success(ctx.tin.ty_result(ctx.cre, ctx.ideps, hir_sub, hir_err))
}

/// `Self` and associated types inside a trait get their size from each `impl`, where it is checked.
fn is_unsized(ctx: &Ctx, ty: hir::TypeId) -> bool {
	let it = ctx.get(ty);
	it.layout.is_dynamic()
		&& !matches!(
			it.kind,
			hir::TypeKind::GenericSelfType | hir::TypeKind::AssociatedType { .. }
		)
}
