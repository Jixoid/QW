// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir::{Const, Expr, Inst, Krate, SSA, SymbId, TypeKind, Value};

use crate::fun::{Blk, Fun, Merge, Phi, Subst, Term, list};


/// Puts the bodies of functions in place of their calls: of each call `body` gives one for. It must
/// not do so without end.
pub fn inline<'a>(
	cre: &mut Krate,
	fun: &mut Fun,
	body: impl Fn(&Krate, &Fun, SymbId, &[Value]) -> Option<&'a Fun>,
) -> bool {
	let mut subst = Subst::default();
	let mut work: Vec<usize> = (0..fun.blocks.len()).collect();
	let mut changed = false;
	while let Some(at) = work.pop() {
		let call = (fun.blocks[at].insts.iter().enumerate()).find_map(|(pos, inst)| match inst.kind {
			Expr::Call {
				callee: Value::GlobalRef(id),
				args,
			} => {
				let args = list(cre, args);
				body(cre, fun, id, &args).map(|callee| (pos, inst.dest, callee, args))
			}
			_ => None,
		});
		let Some((pos, dest, callee, args)) = call else {
			continue;
		};
		let from = fun.blocks.len();
		// The arguments may be what other calls gave.
		let args: Vec<_> = args.into_iter().map(|arg| subst.of(arg)).collect();
		splice(cre, fun, at, pos, dest, callee, &args, &mut subst);
		work.push(at);
		work.extend(from..fun.blocks.len());
		changed = true;
	}
	if changed {
		fun.replace(cre, &subst);
		fun.compact();
	}
	changed
}

#[allow(clippy::too_many_arguments)]
fn splice(
	cre: &mut Krate,
	fun: &mut Fun,
	at: usize,
	pos: usize,
	dest: Option<SSA>,
	callee: &Fun,
	args: &[Value],
	subst: &mut Subst,
) {
	let rest = fun.split(at, pos + 1);
	fun.blocks[at].insts.pop();

	let first = fun.next;
	fun.next += callee.next;
	let ssa = |ssa: SSA| SSA::new(ssa.get() + first);
	let value = |val: Value| match val {
		Value::SSA(it) => Value::SSA(ssa(it)),
		Value::Param(idx) => args[idx as usize],
		val => val,
	};

	let start = fun.blocks.len();
	let mut vars = vec![];
	let mut results = vec![];
	for (idx, blk) in callee.blocks.iter().enumerate() {
		let mut blk = blk.clone();
		for phi in &mut blk.phis {
			phi.dest = ssa(phi.dest);
			for arg in &mut phi.args {
				*arg = (arg.0 + start, value(arg.1));
			}
		}
		for inst in &mut blk.insts {
			inst.dest = inst.dest.map(ssa);
			inst.kind.map_values(cre, value);
		}
		vars.extend(
			blk
				.insts
				.extract_if(.., |it| matches!(it.kind, Expr::StackAlloca { .. })),
		);
		blk.term.map_next(|to| to + start);
		blk.term.map_value(value);
		if let Term::Return(val) = blk.term {
			results.push((idx + start, val.unwrap_or(Value::Const(Const::Unit))));
			blk.term = Term::Jump(rest);
		}
		if let Some(merge) = &mut blk.merge {
			merge.map(|to| to + start);
		}
		fun.blocks.push(blk);
	}
	fun.blocks[at].term = Term::Jump(start);

	// Several ways out of a construct are allowed only out of a loop, so the body becomes one that
	// runs once.
	if results.len() > 1 {
		let (head, back) = (fun.blocks.len(), fun.blocks.len() + 1);
		let mut blk = Blk::new(Term::Jump(start));
		blk.merge = Some(Merge::Loop {
			merge: rest,
			cont: back,
		});
		fun.blocks.push(blk);
		fun.blocks.push(Blk::new(Term::Jump(head)));
		fun.blocks[at].term = Term::Jump(head);
	}
	fun.blocks[0].insts.splice(0..0, vars);

	if let Some(dest) = dest {
		let val = match results[..] {
			[] => Value::Const(Const::Zero(callee.ret)),
			[(_, val)] => val,
			_ if matches!(cre.get(callee.ret).kind, TypeKind::Unit) => Value::Const(Const::Unit),
			_ => {
				fun.blocks[rest].phis.push(Phi {
					dest,
					kind: callee.ret,
					args: results,
				});
				return;
			}
		};
		subst.0.insert(dest, val);
	}
}


pub fn callees(fun: &Fun) -> impl Iterator<Item = SymbId> {
	(fun.blocks.iter().flat_map(|blk| &blk.insts)).filter_map(|inst| match inst {
		Inst {
			kind: Expr::Call {
				callee: Value::GlobalRef(id),
				..
			},
			..
		} => Some(*id),
		_ => None,
	})
}
