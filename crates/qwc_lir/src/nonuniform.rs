// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use rustc_hash::{FxHashMap, FxHashSet};

use crate::{AnyId, BlokRng, Expr, Krate, SSA, SymbId, SymbolKind, Terminator, Value, id::NodeKind};


/// A value of a function that is not a constant.
#[derive(Copy, Clone, PartialEq, Eq, Hash)]
enum Local {
	Ssa(SSA),
	Param(u32),
}

impl Local {
	fn of(value: Value) -> Option<Self> {
		match value {
			Value::SSA(ssa) => Some(Self::Ssa(ssa)),
			Value::Param(idx) => Some(Self::Param(idx)),
			Value::GlobalRef(_) | Value::Const(_) => None,
		}
	}
}

/// The values made from an `x.nonuniform()`. A shader has to say so where it chooses a resource with
/// one, also behind variables and calls: a function does not see how its arguments were made.
#[derive(Default)]
pub struct NonUniform {
	values: FxHashSet<(SymbId, Local)>,
	/// Functions that return one.
	returns: FxHashSet<SymbId>,
}

impl NonUniform {
	pub fn find(cre: &Krate) -> Self {
		let mut out = Self::default();
		let funs: Vec<_> = cre
			.symbols()
			.enumerate()
			.filter_map(|(idx, sym)| match sym.kind {
				SymbolKind::Function { blocks, .. } => Some((
					SymbId::from_any(AnyId::new(idx as u32, NodeKind::Symb)),
					blocks,
				)),
				_ => None,
			})
			.collect();
		loop {
			let before = out.values.len() + out.returns.len();
			for &(sym, blocks) in &funs {
				out.visit(cre, sym, blocks);
			}
			if out.values.len() + out.returns.len() == before {
				return out;
			}
		}
	}

	/// Whether `value` of the function `sym` is one.
	pub fn has(&self, sym: SymbId, value: Value) -> bool {
		Local::of(value).is_some_and(|local| self.values.contains(&(sym, local)))
	}

	fn visit(&mut self, cre: &Krate, sym: SymbId, blocks: BlokRng) {
		let mut bases = FxHashMap::default();
		for blk in cre.extra_get(blocks).map(|id| cre.get(id)) {
			for inst in cre.extra_get(blk.insts).map(|id| cre.get(id)) {
				let has = |value: Value| self.has(sym, value);
				let made = match inst.kind {
					Expr::NonUniform { .. } => true,
					Expr::HeapLoad { target, .. } => has(target),
					Expr::Gep { target, .. } => has(target),
					Expr::GepDyn { target, idx, .. } => has(target) || has(idx),
					Expr::Select {
						cond,
						then_val,
						else_val,
						..
					} => has(cond) || has(then_val) || has(else_val),
					Expr::IntArithmetic { lhs, rhs, .. } | Expr::IntLogic { lhs, rhs, .. } => {
						has(lhs) || has(rhs)
					}
					Expr::IntUnary { val, .. }
					| Expr::IntCast { val, .. }
					| Expr::Extract { val, .. } => has(val),
					Expr::Phi { args, .. } | Expr::Construct { args, .. } => {
						cre.extra_get(args).any(|arg| has(*cre.get(arg)))
					}
					Expr::HeapStore { target, value, .. } => {
						if has(value)
							&& let Some(mut place) = Local::of(target)
						{
							// What a part of a variable holds may be read through another pointer
							while let Some(&base) = bases.get(&place) {
								place = base;
							}
							self.values.insert((sym, place));
						}
						false
					}
					Expr::Call {
						callee: Value::GlobalRef(callee),
						args,
					} => {
						for (idx, arg) in cre.extra_get(args).enumerate() {
							if self.has(sym, *cre.get(arg)) {
								self.values.insert((callee, Local::Param(idx as u32)));
							}
						}
						self.returns.contains(&callee)
					}
					_ => false,
				};
				let Some(dest) = inst.dest else {
					continue;
				};
				if let Expr::Gep { target, .. } | Expr::GepDyn { target, .. } = inst.kind
					&& let Some(base) = Local::of(target)
				{
					bases.insert(Local::Ssa(dest), base);
				}
				if made {
					self.values.insert((sym, Local::Ssa(dest)));
				}
			}
			if let Terminator::Return(Some(value)) = blk.term
				&& self.has(sym, value)
			{
				self.returns.insert(sym);
			}
		}
	}
}
