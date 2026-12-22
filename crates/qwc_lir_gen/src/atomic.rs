// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_hir as hir;
use qwc_lir::{self as mir, PushOkApi, Value};

use crate::{Ctx, FunBuilder, builder::ExprEmit};


/// An atomic operation of HIR, whose operands are lowered.
pub struct AtomicLow {
	pub op: hir::AtomicOp,
	pub order: hir::AtomicOrdering,
	pub fail_order: hir::AtomicOrdering,
}

impl AtomicLow {
	/// The operation on the `kind` that `ptr` points to.
	pub fn emit(
		self,
		ctx: &mut Ctx,
		bbld: &mut FunBuilder,
		kind: mir::TypeId,
		ptr: Value,
		vals: &[Value],
	) -> Value {
		use hir::AtomicOp as H;
		use mir::AtomicOp as A;

		let op = match self.op {
			H::Load => A::Load,
			H::Store => A::Store,
			H::Add => A::Add,
			H::Sub => A::Sub,
			H::Min => A::Min,
			H::Max => A::Max,
			H::And => A::And,
			H::Or => A::Or,
			H::Xor => A::Xor,
			H::Exchange => A::Exchange,
			H::CompareExchange => A::CompareExchange,
		};
		let vals: Vec<_> = vals.iter().map(|val| val.push(ctx.cre)).collect();
		let res = mir::Expr::Atomic {
			op,
			order: Self::ordering(self.order),
			fail_order: Self::ordering(self.fail_order),
			kind,
			ptr,
			args: ctx.cre.extra(&vals),
		}
		.emit(bbld);
		res.map_or(Value::Const(mir::Const::Unit), Into::into)
	}

	pub fn fence(bbld: &mut FunBuilder, order: hir::AtomicOrdering) -> Value {
		mir::Expr::AtomicFence(Self::ordering(order)).emit(bbld);
		Value::Const(mir::Const::Unit)
	}

	fn ordering(order: hir::AtomicOrdering) -> mir::AtomicOrdering {
		use hir::AtomicOrdering as H;
		use mir::AtomicOrdering as O;

		match order {
			H::Relaxed => O::Relaxed,
			H::Acquire => O::Acquire,
			H::Release => O::Release,
			H::AcqRel => O::AcqRel,
			H::SeqCst => O::SeqCst,
		}
	}
}
