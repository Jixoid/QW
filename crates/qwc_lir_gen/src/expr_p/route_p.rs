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

use crate::{Ctx, ExprLow, FunBuilder, LoopJump, RawTerminator};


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
	target: hir::LoopId,
	val: Option<hir::ExprId>,
) -> Status<()> {
	let frame = bbld.loop_targets(target).clone();

	if let Some(val_id) = val {
		let val = ExprLow::low(ctx, sum, bbld, val_id)?;
		if bbld.is_current_terminated() {
			return Success(());
		}
		if let (Some(slot), Some(val)) = (frame.result_slot, val) {
			bbld.build_store(slot.into(), frame.result_ty, val);
		}
	}

	let jump = LoopJump {
		target,
		is_continue: false,
	};
	bbld.jump(jump, ctx.tin.ty_i32());

	Success(())
}

pub fn low_continue(ctx: &Ctx, bbld: &mut FunBuilder, target: hir::LoopId) {
	let jump = LoopJump {
		target,
		is_continue: true,
	};
	bbld.jump(jump, ctx.tin.ty_i32());
}
