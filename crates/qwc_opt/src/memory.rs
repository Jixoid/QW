// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir::{ExplicitLayout, Expr, Inst, Krate, SSA, StructRule, TypeId, TypeKind, Value};
use rustc_hash::FxHashMap;

use crate::{
	dead::defs,
	fun::{Fun, parts},
};


/// Reads only the parts of a struct or matrix that are used.
pub fn narrow(cre: &mut Krate, fun: &mut Fun) -> bool {
	// The parts that are taken from each value, until one is used in another way.
	let mut used: FxHashMap<SSA, Vec<(u32, TypeId)>> = (fun.blocks.iter().flat_map(|blk| &blk.insts))
		.filter_map(|inst| match inst.kind {
			Expr::HeapLoad {
				kind,
				volatile: false,
				..
			} if matches!(
				cre.get(kind).kind,
				TypeKind::Struct(..) | TypeKind::Matrix { .. } | TypeKind::Array(..)
			) =>
			{
				Some((inst.dest?, vec![]))
			}
			_ => None,
		})
		.collect();
	let whole = |val: Value, used: &mut FxHashMap<SSA, Vec<(u32, TypeId)>>| {
		if let Value::SSA(ssa) = val {
			used.remove(&ssa);
		}
	};
	for blk in &fun.blocks {
		(blk.phis.iter().flat_map(|phi| &phi.args)).for_each(|it| whole(it.1, &mut used));
		blk
			.term
			.value()
			.into_iter()
			.for_each(|val| whole(val, &mut used));
		for inst in &blk.insts {
			match inst.kind {
				Expr::Extract {
					kind,
					val: Value::SSA(ssa),
					idx,
				} => {
					if let Some(parts) = used.get_mut(&ssa)
						&& !parts.iter().any(|it| it.0 == idx)
					{
						parts.push((idx, kind));
					}
				}
				other => other.for_each_value(cre, |val| whole(val, &mut used)),
			}
		}
	}

	let defs = defs(fun);
	let mut read: FxHashMap<(SSA, u32), SSA> = FxHashMap::default();
	for at in 0..fun.blocks.len() {
		let mut out = vec![];
		for inst in std::mem::take(&mut fun.blocks[at].insts) {
			let Expr::HeapLoad { target, kind, .. } = inst.kind else {
				out.push(inst);
				continue;
			};
			let dest = inst.dest.unwrap();
			let Some(taken) = used.get(&dest) else {
				out.push(inst);
				continue;
			};
			if taken.is_empty() || taken.len() * 2 > parts(cre, kind).unwrap().len() {
				out.push(inst);
				continue;
			}
			// The numbers of a column of such a matrix are not next to each other.
			if matches!(cre.get(kind).kind, TypeKind::Matrix { .. })
				&& layout_at(cre, fun, &defs, target).is_none_or(|rule| rule.row_major)
			{
				out.push(inst);
				continue;
			}
			for &(idx, part) in taken {
				let (place, val) = (fun.fresh(), fun.fresh());
				out.push(Inst {
					kind: Expr::Gep { target, kind, idx },
					dest: Some(place),
				});
				out.push(Inst {
					kind: Expr::HeapLoad {
						target: place.into(),
						kind: part,
						volatile: false,
					},
					dest: Some(val),
				});
				read.insert((dest, idx), val);
			}
		}
		fun.blocks[at].insts = out;
	}
	if read.is_empty() {
		return false;
	}
	let mut subst = crate::fun::Subst::default();
	for inst in fun.blocks.iter().flat_map(|blk| &blk.insts) {
		if let Expr::Extract {
			val: Value::SSA(ssa),
			idx,
			..
		} = inst.kind
			&& let Some(&val) = read.get(&(ssa, idx))
		{
			subst.0.insert(inst.dest.unwrap(), val.into());
		}
	}
	for blk in &mut fun.blocks {
		(blk.insts).retain(|inst| inst.dest.is_none_or(|dest| !subst.0.contains_key(&dest)));
	}
	fun.replace(cre, &subst);
	true
}

/// How the memory at `val` is laid out, if it is known.
fn layout_at(
	cre: &Krate,
	fun: &Fun,
	defs: &FxHashMap<SSA, Expr>,
	val: Value,
) -> Option<StructRule> {
	let kind = match val {
		Value::GlobalRef(_) => return Some(StructRule::NATURAL),
		Value::Param(idx) => fun.params[idx as usize],
		Value::SSA(ssa) => match *defs.get(&ssa)? {
			Expr::StackAlloca { .. } => return Some(StructRule::NATURAL),
			Expr::Gep { target, kind, idx } => {
				let rule = layout_at(cre, fun, defs, target)?;
				let part = parts(cre, kind).map(|parts| parts[idx as usize]);
				return Some(ExplicitLayout { cre }.part(rule, kind, part?));
			}
			Expr::GepDyn { target, kind, .. } => {
				let rule = layout_at(cre, fun, defs, target)?;
				return Some(ExplicitLayout { cre }.part(rule, kind, kind));
			}
			Expr::HeapLoad { kind, .. }
			| Expr::Extract { kind, .. }
			| Expr::IntToPtr { kind, .. }
			| Expr::Math { kind, .. } => kind,
			_ => return None,
		},
		Value::Const(_) => return None,
	};
	match cre.get(kind).kind {
		TypeKind::Ptr { rule, .. } => Some(rule),
		_ => None,
	}
}
