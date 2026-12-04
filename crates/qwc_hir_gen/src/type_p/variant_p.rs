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
	let lay = ctx.get(hir_kind).layout;
	let pos = ctx.src.get(kind).pos;

	if lay.is_dynamic() {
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
	if ctx.get(hir_sub).layout.is_dynamic() {
		ret_err!(
			sum,
			Message::error(
				DST_TYPES_CANNOT_EXIST_IN_X.args(&["result"]),
				Label::new_pos(ctx.src.get(sub).pos)
			)
		)
	}
	if ctx.get(hir_err).layout.is_dynamic() {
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
