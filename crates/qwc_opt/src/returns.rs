// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir::{Const, Doms, Expr, Inst, Krate, SSA, TypeId, TypeKind, Value};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::fun::{Blk, Fun, Merge, Phi, Term, bool_type, result_type};


/// Leaves `fun` with one `return` if structured flow allows it, so its body can take the place of a
/// call without a loop around it.
pub fn join(cre: &mut Krate, fun: &mut Fun) {
	let count = |fun: &Fun| {
		fun
			.blocks
			.iter()
			.filter(|blk| matches!(blk.term, Term::Return(_)))
			.count()
	};
	if count(fun) < 2 {
		return;
	}
	let mut tried = fun.clone();
	while let Some(head) = inner_loop(&tried) {
		if leave(cre, &mut tried, head).is_none() {
			return;
		}
	}
	*fun = tried.clone();
	let Some(joined) = nest(cre, &mut tried, 0).filter(|joined| !joined.is_empty()) else {
		return;
	};
	let end = tried.blocks.len() - 1;
	let val = join_phi(cre, &mut tried, end, joined);
	tried.blocks[end].term = Term::Return(Some(val));
	tried.compact();
	*fun = tried;
}

fn join_phi(cre: &Krate, fun: &mut Fun, at: usize, args: Vec<(usize, Value)>) -> Value {
	if matches!(cre.get(fun.ret).kind, TypeKind::Unit) {
		return Value::Const(Const::Unit);
	}
	if let [(_, val)] = args[..] {
		return val;
	}
	let (dest, kind) = (fun.fresh(), fun.ret);
	fun.blocks[at].phis.push(Phi { dest, kind, args });
	dest.into()
}

/// The blocks from `start` on that come before `end`.
fn region(fun: &Fun, start: usize, end: usize) -> FxHashSet<usize> {
	let mut seen = FxHashSet::default();
	let mut stack = vec![start];
	while let Some(at) = stack.pop() {
		if at != end && seen.insert(at) {
			stack.extend(fun.blocks[at].term.next());
		}
	}
	seen
}

fn returns(fun: &Fun, region: &FxHashSet<usize>) -> bool {
	region
		.iter()
		.any(|&at| matches!(fun.blocks[at].term, Term::Return(_)))
}

/// The head of a loop that is left by a `return`, while none in it is.
fn inner_loop(fun: &Fun) -> Option<usize> {
	let loops: Vec<_> = (fun.blocks.iter().enumerate())
		.filter_map(|(at, blk)| match blk.merge {
			Some(Merge::Loop { merge, .. }) => Some((at, region(fun, at, merge))),
			_ => None,
		})
		.filter(|(_, body)| returns(fun, body))
		.collect();
	(loops.iter())
		.find(|(at, body)| {
			loops
				.iter()
				.all(|(other, _)| other == at || !body.contains(other))
		})
		.map(|it| it.0)
}

/// Turns the `return`s in the loop of `head` into ways to its end, after which it is checked whether
/// one was taken.
fn leave(cre: &mut Krate, fun: &mut Fun, head: usize) -> Option<()> {
	let Some(Merge::Loop { merge, .. }) = fun.blocks[head].merge else {
		return None;
	};
	let bool_ty = bool_type(cre)?;
	let before = fun.before();
	let mut body: Vec<_> = region(fun, head, merge).into_iter().collect();
	body.sort();

	let (rest, out) = (fun.blocks.len(), fun.blocks.len() + 1);
	let mut old = Blk::new(fun.blocks[merge].term);
	old.insts = std::mem::take(&mut fun.blocks[merge].insts);
	old.merge = fun.blocks[merge].merge.take();
	for to in old.term.next() {
		for phi in &mut fun.blocks[to].phis {
			(phi.args.iter_mut().filter(|it| it.0 == merge)).for_each(|it| it.0 = rest);
		}
	}
	fun.blocks.push(old);
	fun.blocks.push(Blk::new(Term::Unreachable));

	let mut left: Vec<_> = (before[merge].iter())
		.map(|&at| (at, false, Value::Const(Const::Zero(fun.ret))))
		.collect();
	for at in body {
		if let Term::Return(val) = fun.blocks[at].term {
			left.push((at, true, val.unwrap_or(Value::Const(Const::Unit))));
			fun.blocks[at].term = Term::Jump(merge);
			for phi in &mut fun.blocks[merge].phis {
				phi.args.push((at, Value::Const(Const::Zero(phi.kind))));
			}
		}
	}
	let val = join_phi(
		cre,
		fun,
		merge,
		left.iter().map(|it| (it.0, it.2)).collect(),
	);
	let flag = fun.fresh();
	fun.blocks[merge].phis.push(Phi {
		dest: flag,
		kind: bool_ty,
		args: (left.iter())
			.map(|it| (it.0, Value::Const(Const::Bool(it.1))))
			.collect(),
	});
	fun.blocks[merge].term = Term::Branch {
		cond: flag.into(),
		yes: out,
		no: rest,
	};
	fun.blocks[merge].merge = Some(Merge::Selection(rest));
	fun.blocks[out].term = Term::Return(Some(val));
	repair(cre, fun)
}

/// Keeps in memory what is read where the program may come without having made it.
fn repair(cre: &mut Krate, fun: &mut Fun) -> Option<()> {
	let doms = Doms::new(&fun.next());
	let mut made: FxHashMap<SSA, usize> = FxHashMap::default();
	for (at, blk) in fun.blocks.iter().enumerate() {
		made.extend(blk.phis.iter().map(|phi| (phi.dest, at)));
		made.extend(
			blk
				.insts
				.iter()
				.filter_map(|inst| inst.dest)
				.map(|ssa| (ssa, at)),
		);
	}
	let mut lost: Vec<SSA> = vec![];
	let mut read = |val: Value, at: usize| {
		if let Value::SSA(ssa) = val
			&& doms.above[at].is_some()
			&& !doms.dominates(made[&ssa], at)
			&& !lost.contains(&ssa)
		{
			lost.push(ssa);
		}
	};
	for (at, blk) in fun.blocks.iter().enumerate() {
		blk
			.phis
			.iter()
			.flat_map(|phi| &phi.args)
			.for_each(|it| read(it.1, it.0));
		blk
			.insts
			.iter()
			.for_each(|inst| inst.kind.for_each_value(cre, |val| read(val, at)));
		blk.term.value().into_iter().for_each(|val| read(val, at));
	}
	for ssa in lost {
		let at = made[&ssa];
		let kind = match fun.blocks[at].phis.iter().find(|phi| phi.dest == ssa) {
			Some(phi) => phi.kind,
			None => {
				let expr = fun.blocks[at]
					.insts
					.iter()
					.find(|it| it.dest == Some(ssa))
					.unwrap()
					.kind;
				result_type(cre, &expr)?
			}
		};
		if matches!(
			cre.get(kind).kind,
			TypeKind::Ptr { .. } | TypeKind::Image(_) | TypeKind::Sampler
		) {
			return None;
		}
		keep_in_memory(cre, fun, ssa, kind);
	}
	Some(())
}

fn keep_in_memory(cre: &mut Krate, fun: &mut Fun, ssa: SSA, kind: TypeId) {
	let slot = fun.fresh();
	let store = Inst {
		kind: Expr::HeapStore {
			target: slot.into(),
			kind,
			value: ssa.into(),
			volatile: false,
		},
		dest: None,
	};
	let load = |dest: SSA| Inst {
		kind: Expr::HeapLoad {
			target: slot.into(),
			kind,
			volatile: false,
		},
		dest: Some(dest),
	};
	let mut at_end = vec![];
	for (at, blk) in fun.blocks.iter().enumerate() {
		for (nth, phi) in blk.phis.iter().enumerate() {
			for (arg, it) in phi.args.iter().enumerate() {
				if it.1 == ssa.into() {
					at_end.push((at, nth, arg, it.0));
				}
			}
		}
	}
	for at in 0..fun.blocks.len() {
		let mut insts = vec![];
		if fun.blocks[at].phis.iter().any(|phi| phi.dest == ssa) {
			insts.push(store);
		}
		for mut inst in std::mem::take(&mut fun.blocks[at].insts) {
			let mut reads = false;
			inst
				.kind
				.for_each_value(cre, |val| reads |= val == ssa.into());
			if reads {
				let dest = fun.fresh();
				insts.push(load(dest));
				inst
					.kind
					.map_values(cre, |val| if val == ssa.into() { dest.into() } else { val });
			}
			insts.push(inst);
			if inst.dest == Some(ssa) {
				insts.push(store);
			}
		}
		if fun.blocks[at].term.value() == Some(ssa.into()) {
			let dest = fun.fresh();
			insts.push(load(dest));
			fun.blocks[at].term.map_value(|_| dest.into());
		}
		fun.blocks[at].insts = insts;
	}
	for (at, nth, arg, from) in at_end {
		let dest = fun.fresh();
		fun.blocks[from].insts.push(load(dest));
		fun.blocks[at].phis[nth].args[arg].1 = dest.into();
	}
	fun.blocks[0].insts.insert(
		0,
		Inst {
			kind: Expr::StackAlloca { kind },
			dest: Some(slot),
		},
	);
}

/// Makes every `return` from `start` on lead to one new block at the end, by moving what comes after
/// an `if` into the arm that goes on. Gives where it is come from with what, or nothing if both arms
/// of one go on and either may return.
fn nest(cre: &Krate, fun: &mut Fun, start: usize) -> Option<Vec<(usize, Value)>> {
	let mut at = start;
	loop {
		match fun.blocks[at].merge {
			Some(Merge::Loop { merge, .. }) => {
				if returns(fun, &region(fun, at, merge)) {
					return None;
				}
				at = merge;
				continue;
			}
			Some(Merge::Selection(merge)) => {
				let arms = region(fun, at, merge);
				if !returns(fun, &arms) {
					at = merge;
					continue;
				}
				let Term::Branch { yes, no, .. } = fun.blocks[at].term else {
					return None;
				};
				let goes_on = |arm: usize| arm == merge || reaches(fun, arm, merge);
				if goes_on(yes) && goes_on(no) {
					return None;
				}
				let mut ends = vec![];
				for arm in [yes, no] {
					let sub = nest(cre, fun, arm)?;
					let end = fun.blocks.len() - 1;
					if !sub.is_empty() {
						ends.push((end, sub));
					}
				}
				let end = fun.blocks.len();
				fun.blocks.push(Blk::new(Term::Unreachable));
				fun.blocks[at].merge = Some(Merge::Selection(end));
				let mut joined = vec![];
				for (arm, sub) in ends {
					fun.blocks[arm].term = Term::Jump(end);
					let val = join_phi(cre, fun, arm, sub);
					joined.push((arm, val));
				}
				return Some(joined);
			}
			None => {}
		}
		match fun.blocks[at].term {
			Term::Jump(to) => at = to,
			Term::Branch { .. } => return None,
			Term::Return(val) => {
				let end = fun.blocks.len();
				fun.blocks.push(Blk::new(Term::Unreachable));
				fun.blocks[at].term = Term::Jump(end);
				return Some(vec![(at, val.unwrap_or(Value::Const(Const::Unit)))]);
			}
			Term::Unreachable | Term::Trap => {
				fun.blocks.push(Blk::new(Term::Unreachable));
				return Some(vec![]);
			}
		}
	}
}

fn reaches(fun: &Fun, start: usize, end: usize) -> bool {
	region(fun, start, end)
		.iter()
		.any(|&at| fun.blocks[at].term.next().contains(&end))
}
