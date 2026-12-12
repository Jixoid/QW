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
mod generic_impl;
mod hgen;
mod hidden_space;
mod infer_lit;
mod infer_p;
mod lang_op;
mod item_p;
mod specialize;
mod ty_interner;
mod type_p;

use specialize::Specialization;
use hidden_space::HiddenSpace;
use generic_impl::GenericImpl;
use lang_op::LangOp;
use hgen::{Ctx, FunCtx, LoopCtx, SpecInfo};
use {
	type_p::{LangVariant, TypeLow, TypeMatch},
	expr_p::ExprLow,
	item_p::ItemLow,
	infer_p::Infer,
};

pub use hgen::HGen;
