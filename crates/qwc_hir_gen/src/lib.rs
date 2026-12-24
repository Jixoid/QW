// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


mod atomic;
mod bounds;
mod dialect_p;
mod expr_p;
mod generic_impl;
mod global_value;
mod hgen;
mod hidden_space;
mod infer_lit;
mod infer_p;
mod item_p;
mod lang_op;
mod privacy;
mod specialize;
mod ty_interner;
mod type_p;
mod uses;

use privacy::Privacy;
use specialize::{Count, OpenFn, OpenInst, Specialization};
use hidden_space::HiddenSpace;
use generic_impl::GenericImpl;
use global_value::GlobalValue;
use lang_op::LangOp;
use atomic::AtomicLow;
use bounds::{Bounds, ReqCheck};
use hgen::{Ctx, FunCtx, LoopCtx, SpecInfo};
use {
	type_p::{LangVariant, TypeHint, TypeLow, TypeMatch},
	expr_p::{ClosureLow, ExprLow, VariantLow, Want},
	item_p::{DefaultBody, DefaultMethods, Derive, ItemLow},
	infer_p::{Infer, OpUse},
};

pub use hgen::HGen;
