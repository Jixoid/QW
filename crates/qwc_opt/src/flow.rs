// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir::{Const, Expr, Inst, IntArithmeticOp, Krate, TypeKind, Value};

use crate::fun::{Fun, Merge, Phi, Subst, Term};


/// How many cheap instructions of the arms of an `if` may run for both answers.
const MAX_BOTH: usize = 4;

/// Takes out branches whose answer is known, small `if`s and blocks that only lead on.
pub fn simplify(cre: &mut Krate, fun: &mut Fun) -> bool {
	let mut changed = false;
	loop {
		let known = known_branches(fun);
		if known {
			fun.compact();
		}
		let chosen = choose(cre, fun);
		if chosen {
			fun.compact();
		}
		let mut once = known || chosen;
		once |= skip_empty(fun);
		once |= fuse(cre, fun);
		if !once {
			return changed;
		}
		fun.compact();
		changed = true;
	}
}

fn known_branches(fun: &mut Fun) -> bool {
	let mut changed = false;
	for at in 0..fun.blocks.len() {
		let Term::Branch { cond, yes, no } = fun.blocks[at].term else {
			continue;
		};
		let (to, other) = match cond {
			Value::Const(Const::Bool(true)) => (yes, no),
			Value::Const(Const::Bool(false) | Const::Zero(_)) => (no, yes),
			_ if yes == no => (yes, no),
			_ => continue,
		};
		fun.blocks[at].term = Term::Jump(to);
		if other != to {
			for phi in &mut fun.blocks[other].phis {
				phi.args.retain(|it| it.0 != at);
			}
		}
		match fun.blocks[at].merge {
			Some(Merge::Loop { merge, .. }) if to != merge => {}
			_ => fun.blocks[at].merge = None,
		}
		changed = true;
	}
	changed
}

fn is_cheap(expr: &Expr) -> bool {
	match expr {
		Expr::IntArithmetic { op, .. } => !matches!(op, IntArithmeticOp::Div | IntArithmeticOp::Rem),
		Expr::Select { .. }
		| Expr::IntCondition { .. }
		| Expr::IntLogic { .. }
		| Expr::IntUnary { .. }
		| Expr::IntCast { .. }
		| Expr::FloatArithmetic { .. }
		| Expr::FloatCondition { .. }
		| Expr::FloatCast { .. }
		| Expr::IntToFloatCast { .. }
		| Expr::Construct { .. }
		| Expr::Extract { .. }
		| Expr::Shuffle { .. } => true,
		_ => false,
	}
}

/// Turns an `if` that only chooses between values into the choice.
fn choose(cre: &mut Krate, fun: &mut Fun) -> bool {
	let before = fun.before();
	for at in 0..fun.blocks.len() {
		let Some(Merge::Selection(merge)) = fun.blocks[at].merge else {
			continue;
		};
		let Term::Branch { cond, yes, no } = fun.blocks[at].term else {
			continue;
		};
		let plain = |arm: usize| {
			let blk = &fun.blocks[arm];
			arm == merge
				|| blk.phis.is_empty()
					&& blk.merge.is_none()
					&& blk.term == Term::Jump(merge)
					&& before[arm].len() == 1
					&& blk.insts.len() <= MAX_BOTH
					&& blk.insts.iter().all(|inst| is_cheap(&inst.kind))
		};
		let kinds = (fun.blocks[merge].phis.iter()).all(|phi| {
			matches!(
				cre.get(phi.kind).kind,
				TypeKind::Int(..) | TypeKind::Float(_) | TypeKind::Bool | TypeKind::Vector(..)
			)
		});
		if !plain(yes)
			|| !plain(no)
			|| !kinds
			|| fun.blocks[merge].phis.len() > MAX_BOTH
			|| before[merge].len() > 2
		{
			continue;
		}
		for arm in [yes, no] {
			if arm != merge {
				let insts = std::mem::take(&mut fun.blocks[arm].insts);
				fun.blocks[at].insts.extend(insts);
			}
		}
		for phi in std::mem::take(&mut fun.blocks[merge].phis) {
			let of = |arm: usize| {
				let from = if arm == merge { at } else { arm };
				phi.args.iter().find(|it| it.0 == from).unwrap().1
			};
			fun.blocks[at].insts.push(Inst {
				kind: Expr::Select {
					cond,
					then_val: of(yes),
					else_val: of(no),
					kind: phi.kind,
				},
				dest: Some(phi.dest),
			});
		}
		fun.blocks[at].term = Term::Jump(merge);
		fun.blocks[at].merge = None;
		return true;
	}
	false
}

/// The blocks that structured flow gives a part to.
fn has_role(fun: &Fun) -> Vec<bool> {
	let mut role = vec![false; fun.blocks.len()];
	for to in fun
		.blocks
		.iter()
		.filter_map(|blk| blk.merge)
		.flat_map(|merge| merge.targets())
	{
		role[to] = true;
	}
	role
}

/// Leads an arm of an `if` that does nothing straight to the end of it.
fn skip_empty(fun: &mut Fun) -> bool {
	let (role, before) = (has_role(fun), fun.before());
	let mut changed = false;
	for at in 0..fun.blocks.len() {
		let Some(Merge::Selection(merge)) = fun.blocks[at].merge else {
			continue;
		};
		let Term::Branch { yes, no, .. } = fun.blocks[at].term else {
			continue;
		};
		for (arm, other) in [(yes, no), (no, yes)] {
			let blk = &fun.blocks[arm];
			if arm == merge
				|| other == merge
				|| role[arm]
				|| !blk.phis.is_empty()
				|| !blk.insts.is_empty()
				|| blk.term != Term::Jump(merge)
				|| before[arm].len() != 1
			{
				continue;
			}
			fun.blocks[at]
				.term
				.map_next(|to| if to == arm { merge } else { to });
			fun.blocks[arm].term = Term::Unreachable;
			for phi in &mut fun.blocks[merge].phis {
				phi
					.args
					.iter_mut()
					.filter(|it| it.0 == arm)
					.for_each(|it| it.0 = at);
			}
			changed = true;
			break;
		}
	}
	changed
}

/// Puts a block and the only one it leads to together, if nothing else leads there.
fn fuse(cre: &mut Krate, fun: &mut Fun) -> bool {
	let (role, before) = (has_role(fun), fun.before());
	let mut subst = Subst::default();
	let mut changed = false;
	let mut gone = vec![false; fun.blocks.len()];
	for at in 0..fun.blocks.len() {
		if gone[at] {
			continue;
		}
		while let Term::Jump(to) = fun.blocks[at].term
			&& fun.blocks[at].merge.is_none()
			&& to != at
			&& to != 0
			&& !role[to]
			&& before[to].len() == 1
		{
			for Phi { dest, args, .. } in std::mem::take(&mut fun.blocks[to].phis) {
				subst.0.insert(dest, args[0].1);
			}
			// A loop starts at its head; the way back must not lead to what comes before it.
			let blk = std::mem::replace(&mut fun.blocks[to], crate::fun::Blk::new(Term::Unreachable));
			for next in blk.term.next() {
				for phi in &mut fun.blocks[next].phis {
					phi
						.args
						.iter_mut()
						.filter(|it| it.0 == to)
						.for_each(|it| it.0 = at);
				}
			}
			let into = &mut fun.blocks[at];
			into.insts.extend(blk.insts);
			into.term = blk.term;
			into.merge = blk.merge;
			gone[to] = true;
			changed = true;
		}
	}
	fun.replace(cre, &subst);
	changed
}
