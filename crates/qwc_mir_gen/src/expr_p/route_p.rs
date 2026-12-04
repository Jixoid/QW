// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{
	Status::{self, Success},
	Summary,
};
use qwc_hir as hir;

use crate::{Ctx, ExprLow, FunBuilder, RawTerminator};


pub fn low_return(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	val: hir::ExprId,
) -> Status<()> {
	let val = ExprLow::low(ctx, sum, bbld, val)?;

	RawTerminator::Return(val).terminate(bbld);

	Success(())
}

pub fn low_break(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	val: Option<hir::ExprId>,
) -> Status<()> {
	let frame = bbld
		.peek_loop()
		.cloned()
		.expect("break used outside of loop");

	if let Some(val_id) = val
		&& let Some(slot) = frame.result_slot
		&& let Some(v) = ExprLow::low(ctx, sum, bbld, val_id)?
	{
		bbld.build_store(slot.into(), frame.result_ty, v);
	}

	RawTerminator::Jump(frame.exit_bb).terminate(bbld);

	Success(())
}

pub fn low_continue(_ctx: &mut Ctx, _sum: &mut Summary, bbld: &mut FunBuilder) -> Status<()> {
	let frame = bbld
		.peek_loop()
		.cloned()
		.expect("continue used outside of loop");

	RawTerminator::Jump(frame.continue_bb).terminate(bbld);

	Success(())
}
