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
use qwc_diagnostic::{Status, Summary};

use crate::{Ctx, FunCtx, ExprLow};


pub fn low_unsafe(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	blok: ast::ExprId,
) -> Status<hir::ExprId> {
	ctx.cmap.unsafe_level += 1;
	let blok = ExprLow::low(ctx, fctx, sum, blok);
	ctx.cmap.unsafe_level -= 1;

	blok
}

pub fn low_relaxed(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	blok: ast::ExprId,
) -> Status<hir::ExprId> {
	ctx.cmap.relaxed_level += 1;
	let blok = ExprLow::low(ctx, fctx, sum, blok);
	ctx.cmap.relaxed_level -= 1;

	blok
}
