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
use qwc_lir as lir;

use crate::{
	builder::{FunBuilder, RawTerminator},
	Ctx, ExprLow,
};


pub struct BlokLow;

impl BlokLow {
	pub fn low_fn(
		ctx: &mut Ctx,
		sum: &mut Summary,
		item_id: hir::ItemId,
		id: hir::ExprId,
		is_ret_unit: bool,
		param_tys: &[lir::TypeId],
	) -> Status<(lir::BlokId, lir::BlokRng)> {
		// Lower CPU/LLVM function bodies directly from high-level `qwc_mir` (with Drop elaboration).
		if !ctx.dialect.intersects(
			qwc_target::DialectOption::DENY_STACK
				| qwc_target::DialectOption::SPECIFIED_ADDRESS_SPACES,
		) && let Some(mir_krate) = ctx.mir
			&& let Some(body) = mir_krate.body_for(item_id)
		{
			return crate::mir_body::low_mir_body(ctx, sum, body, is_ret_unit, param_tys);
		}

		let mut fbld = FunBuilder::new(ctx);

		// Args
		for (idx, &param_ty) in param_tys.iter().enumerate() {
			if fbld.dialect.contains(qwc_target::DialectOption::DENY_STACK)
				|| fbld.binds_as_value(ctx, param_ty)
			{
				fbld.set_local_value(idx as u32, lir::Value::Param(idx as u32));
			} else {
				let slot = fbld.build_alloca(param_ty);
				fbld.set_local_slot(idx as u32, slot);
				fbld.build_store(slot, param_ty, lir::Value::Param(idx as u32));
			}
		}

		match ctx.src.get(id).kind {
			hir::ExprKind::Block { stmt, expr } => {
				for id in ctx.src.extra_get(stmt) {
					if fbld.is_current_terminated() {
						break;
					}
					ExprLow::low(ctx, sum, &mut fbld, id)?;
				}

				if !fbld.is_current_terminated()
					&& let Some(expr) = expr
				{
					let ret = ExprLow::low(ctx, sum, &mut fbld, expr)?;
					if !fbld.is_current_terminated() {
						RawTerminator::Return(ret).terminate(&mut fbld);
					}
				}
			}

			_ => {
				let ret = ExprLow::low(ctx, sum, &mut fbld, id)?;
				if !fbld.is_current_terminated() {
					RawTerminator::Return(ret).terminate(&mut fbld);
				}
			}
		}

		Success(fbld.finish(ctx.cre, is_ret_unit))
	}
}
