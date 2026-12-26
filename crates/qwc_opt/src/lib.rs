// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


//! Makes LIR smaller and faster without changing what it does.
//!
//! LLVM does this for processors, so there only functions that nothing uses are taken out. A shader
//! goes to its driver as it is, and gets all of it.

mod consts;
mod dead;
mod flow;
mod fold;
mod fun;
mod inline;
mod memory;
mod returns;
mod same;
mod unused;
mod vars;

use qwc_lir::{Expr, Krate, SymbId, TypeId, TypeKind, Value};
use qwc_target::GpuAddrSpace;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::fun::Fun;


/// A function of at most this many instructions takes the place of every call of it. Mochi's shaders
/// came out smallest at about this size.
const SMALL: usize = 20;

pub struct Options {
	/// Whether to do more than what the target needs.
	pub optimize: bool,
	/// The target is a shader: an address says what it points to and in which memory.
	pub typed: bool,
	/// Addresses are not numbers (SPIR-V's logical addressing), so those of buffers cannot be given to
	/// a function.
	pub logical: bool,
	/// Checks each function after every pass, and stops the compiler at a fault.
	pub verify: bool,
	/// Passes that are left out, to find the one that is at fault.
	pub skip: Vec<String>,
}

pub fn run(cre: &mut Krate, opts: &Options) {
	unused::remove(cre);
	if opts.typed && (opts.optimize || opts.logical) {
		let mut opt = Opt {
			opts,
			bodies: FxHashMap::default(),
			once: FxHashSet::default(),
		};
		opt.all(cre);
		unused::remove(cre);
	}
}


struct Opt<'a> {
	opts: &'a Options,
	/// The functions done so far, as they take the place of a call.
	bodies: FxHashMap<SymbId, Fun>,
	/// Functions called from one place.
	once: FxHashSet<SymbId>,
}

impl Opt<'_> {
	fn all(&mut self, cre: &mut Krate) {
		let mut funs: FxHashMap<SymbId, Fun> = (unused::functions(cre).into_iter())
			.filter_map(|id| Some((id, Fun::load(cre, id)?)))
			.collect();
		let mut calls: FxHashMap<SymbId, usize> = FxHashMap::default();
		for id in funs.values().flat_map(inline::callees) {
			*calls.entry(id).or_default() += 1;
		}
		self.once = calls
			.into_iter()
			.filter(|it| it.1 == 1)
			.map(|it| it.0)
			.collect();

		for id in callees_first(&funs) {
			let mut fun = funs.remove(&id).unwrap();
			self.inline(cre, id, &mut fun);
			if self.opts.optimize {
				self.optimize(cre, id, &mut fun);
			}
			let body = fun.clone();
			if cre.entries().iter().all(|entry| entry.fun != id) {
				if !self.skips("returns") {
					returns::join(cre, &mut fun);
					self.check(cre, id, &fun, "returns");
				}
				self.bodies.insert(id, fun);
			}
			body.store(cre, id);
		}
	}

	fn skips(&self, pass: &str) -> bool {
		self.opts.skip.iter().any(|it| it == pass)
	}

	fn inline(&self, cre: &mut Krate, id: SymbId, fun: &mut Fun) {
		inline::inline(cre, fun, |cre, fun, callee, args| {
			let body = self.bodies.get(&callee)?;
			let worth = self.opts.optimize
				&& !self.skips("inline")
				&& (self.once.contains(&callee) || body.size() <= SMALL);
			(worth || self.opts.logical && has_to_be_inlined(cre, fun, body, args)).then_some(body)
		});
		self.check(cre, id, fun, "inline");
	}

	fn optimize(&self, cre: &mut Krate, id: SymbId, fun: &mut Fun) {
		type Pass = fn(&mut Krate, &mut Fun, &Options) -> bool;
		let passes: [(&str, Pass); 6] = [
			("vars", |cre, fun, opts| vars::promote(cre, fun, opts.typed)),
			("fold", |cre, fun, _| fold::simplify(cre, fun)),
			("flow", |cre, fun, _| flow::simplify(cre, fun)),
			("same", |cre, fun, opts| same::merge(cre, fun, opts.typed)),
			("narrow", |cre, fun, _| memory::narrow(cre, fun)),
			("dead", |cre, fun, _| dead::remove(cre, fun)),
		];
		for _ in 0..8 {
			let mut changed = false;
			for (name, pass) in passes {
				if !self.skips(name) && pass(cre, fun, self.opts) {
					changed = true;
					self.check(cre, id, fun, name);
				}
			}
			if !changed {
				break;
			}
		}
	}

	fn check(&self, cre: &mut Krate, id: SymbId, fun: &Fun, pass: &str) {
		if self.opts.verify {
			fun.store(cre, id);
			let faults = qwc_lir::verify_symbol(cre, id, self.opts.typed);
			assert!(
				faults.is_empty(),
				"faults in LIR after `{pass}`:\n{}",
				faults.join("\n")
			);
		}
	}
}

/// Whether a call of `callee` with `args` gives an address where only a whole variable may go.
fn has_to_be_inlined(cre: &Krate, fun: &Fun, callee: &Fun, args: &[Value]) -> bool {
	let space = |ty: TypeId| match cre.get(ty).kind {
		TypeKind::Ptr { space, .. } => GpuAddrSpace::from_u16(space),
		_ => None,
	};
	let is_buffer = |ty| {
		matches!(
			space(ty),
			Some(GpuAddrSpace::Uniform | GpuAddrSpace::StorageBuffer)
		)
	};
	if is_buffer(callee.ret) || callee.params.iter().any(|&ty| is_buffer(ty)) {
		return true;
	}
	args.iter().zip(&callee.params).any(|(arg, &ty)| {
		space(ty) == Some(GpuAddrSpace::Function)
			&& match *arg {
				Value::SSA(ssa) => !(fun.blocks[0].insts.iter())
					.any(|inst| inst.dest == Some(ssa) && matches!(inst.kind, Expr::StackAlloca { .. })),
				_ => false,
			}
	})
}

fn callees_first(funs: &FxHashMap<SymbId, Fun>) -> Vec<SymbId> {
	let mut ids: Vec<SymbId> = funs.keys().copied().collect();
	ids.sort_by_key(|id| id.idx());
	let mut seen = FxHashSet::default();
	let mut order = vec![];
	let mut stack: Vec<_> = ids.into_iter().rev().map(|id| (id, false)).collect();
	while let Some((id, done)) = stack.pop() {
		if done {
			order.push(id);
		} else if seen.insert(id) {
			stack.push((id, true));
			stack.extend(
				inline::callees(&funs[&id])
					.filter(|id| funs.contains_key(id))
					.map(|id| (id, false)),
			);
		}
	}
	order
}
