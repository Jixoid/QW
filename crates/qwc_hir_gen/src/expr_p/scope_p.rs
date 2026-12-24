// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast as ast;
use qwc_hir as hir;
use qwc_diagnostic::{Label, Message, Status, Summary, msg::X_IS_NOT_AVAILABLE_IN_X_SHADERS, ret_err};
use qwc_target::DialectOption;

use crate::{Ctx, FunCtx, ExprLow};


pub fn low_unsafe(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	blok: ast::ExprId,
	want: Option<hir::TypeId>,
) -> Status<hir::ExprId> {
	ctx.cmap.unsafe_level += 1;
	let blok = ExprLow::low_as(ctx, fctx, sum, blok, want);
	ctx.cmap.unsafe_level -= 1;

	blok
}

pub fn low_relaxed(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	blok: ast::ExprId,
	want: Option<hir::TypeId>,
) -> Status<hir::ExprId> {
	ctx.cmap.relaxed_level += 1;
	let blok = ExprLow::low_as(ctx, fctx, sum, blok, want);
	ctx.cmap.relaxed_level -= 1;

	blok
}

pub fn low_volatile(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	blok: ast::ExprId,
	want: Option<hir::TypeId>,
) -> Status<hir::ExprId> {
	if ctx
		.dialect
		.contains(DialectOption::SPECIFIED_ADDRESS_SPACES)
	{
		ret_err!(
			sum,
			Message::error(
				X_IS_NOT_AVAILABLE_IN_X_SHADERS.args(&["volatile", "GPU"]),
				Label::new_pos(it.pos)
			)
		);
	}
	ctx.cmap.volatile_level += 1;
	let blok = ExprLow::low_as(ctx, fctx, sum, blok, want);
	ctx.cmap.volatile_level -= 1;

	blok
}
