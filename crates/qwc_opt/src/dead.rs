// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir::{AtomicOp, Expr, Krate, SSA, TexOp, Value};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::fun::Fun;


/// Whether `expr` does more than give a value.
pub fn has_effect(expr: &Expr) -> bool {
	match expr {
		Expr::HeapStore { .. }
		| Expr::Call { .. }
		| Expr::CallIndirect { .. }
		| Expr::Syscall { .. }
		| Expr::Demote
		| Expr::Barrier(_)
		| Expr::AtomicFence(_)
		| Expr::HeapLoad { volatile: true, .. } => true,
		Expr::Atomic { op, .. } => *op != AtomicOp::Load,
		Expr::Texture { op, .. } => *op == TexOp::Store,
		Expr::Simd { .. } => !expr.have_result(),
		_ => false,
	}
}

/// What each value is made by.
pub fn defs(fun: &Fun) -> FxHashMap<SSA, Expr> {
	(fun.blocks.iter().flat_map(|blk| &blk.insts))
		.filter_map(|inst| Some((inst.dest?, inst.kind)))
		.collect()
}

/// The variable of the function that `val` is an address in, if it is one.
pub fn variable_of(defs: &FxHashMap<SSA, Expr>, mut val: Value) -> Option<SSA> {
	loop {
		let Value::SSA(ssa) = val else { return None };
		match defs.get(&ssa)? {
			Expr::StackAlloca { .. } => return Some(ssa),
			Expr::Gep { target, .. } | Expr::GepDyn { target, .. } => val = *target,
			_ => return None,
		}
	}
}

/// Takes out what makes values that nothing reads, and writes to variables that nothing reads.
pub fn remove(cre: &Krate, fun: &mut Fun) -> bool {
	let defs = defs(fun);
	let phis: FxHashMap<SSA, Vec<Value>> = (fun.blocks.iter().flat_map(|blk| &blk.phis))
		.map(|phi| (phi.dest, phi.args.iter().map(|it| it.1).collect()))
		.collect();
	let mut writes: FxHashMap<SSA, Vec<Value>> = FxHashMap::default();
	let mut work = vec![];
	for blk in &fun.blocks {
		work.extend(blk.term.value());
		for inst in &blk.insts {
			match inst.kind {
				Expr::HeapStore {
					target,
					value,
					volatile: false,
					..
				} if let Some(var) = variable_of(&defs, target) => {
					writes.entry(var).or_default().extend([target, value]);
				}
				_ if has_effect(&inst.kind) => inst.kind.for_each_value(cre, |val| work.push(val)),
				_ => {}
			}
		}
	}
	let mut read = FxHashSet::default();
	while let Some(val) = work.pop() {
		let Value::SSA(ssa) = val else { continue };
		if !read.insert(ssa) {
			continue;
		}
		if let Some(expr) = defs.get(&ssa) {
			expr.for_each_value(cre, |val| work.push(val));
		}
		work.extend(phis.get(&ssa).into_iter().flatten());
		work.extend(writes.remove(&ssa).into_iter().flatten());
	}

	let before = fun.size();
	for blk in &mut fun.blocks {
		blk.phis.retain(|phi| read.contains(&phi.dest));
		blk.insts.retain(|inst| match inst.kind {
			Expr::HeapStore {
				target,
				volatile: false,
				..
			} if let Some(var) = variable_of(&defs, target) => read.contains(&var),
			_ => has_effect(&inst.kind) || inst.dest.is_none_or(|dest| read.contains(&dest)),
		});
	}
	fun.size() != before
}
