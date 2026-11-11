/*
	This file is part of QAOS

	This file is licensed under the GNU General Public License version 3 (GPL3).

	You should have received a copy of the GNU General Public License
	along with QAOS. If not, see <https://www.gnu.org/licenses/>.

	Copyright (c) 2025-2026 by Kadir Aydın.
*/


mod expr_p;
mod hgen;
mod infer_p;
mod item_p;
mod specialize;
mod ty_interner;
mod type_p;

use specialize::Specialization;
use hgen::{Ctx, FunCtx, LoopCtx};
use {
	type_p::{TypeLow, TypeMatch},
	expr_p::ExprLow,
	item_p::ItemLow,
	infer_p::Infer,
};

pub use hgen::HGen;
