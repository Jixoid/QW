// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


mod dialect_p;
mod expr_p;
mod hgen;
mod infer_lit;
mod infer_p;
mod item_p;
mod specialize;
mod ty_interner;
mod type_p;

use specialize::Specialization;
use hgen::{Ctx, FunCtx, LoopCtx, SpecInfo};
use {
	type_p::{TypeLow, TypeMatch},
	expr_p::ExprLow,
	item_p::ItemLow,
	infer_p::Infer,
};

pub use hgen::HGen;
