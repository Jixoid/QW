// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use rustc_hash::FxHashMap;
use inkwell::values::{BasicValueEnum, PhiValue};
use qwc_lir::{Expr, SSA};


pub struct FunCtx<'ctx> {
	pub params: Vec<BasicValueEnum<'ctx>>,
	pub ssa_map: FxHashMap<SSA, BasicValueEnum<'ctx>>,
	/// Phis, whose arguments are given once every block is made.
	pub phis: Vec<(PhiValue<'ctx>, Expr)>,
}


impl<'ctx> FunCtx<'ctx> {
	pub fn new(params: Vec<BasicValueEnum<'ctx>>) -> Self {
		Self {
			params,
			ssa_map: FxHashMap::default(),
			phis: vec![],
		}
	}
}
