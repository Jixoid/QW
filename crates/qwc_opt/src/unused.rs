// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir::{AnyId, Const, Krate, SymbId, SymbolKind, SymbolStat, Terminator, Value, id::NodeKind};
use rustc_hash::FxHashSet;


pub fn functions(cre: &Krate) -> Vec<SymbId> {
	(symbols(cre).filter(|&id| matches!(cre.get(id).kind, SymbolKind::Function { .. }))).collect()
}

fn symbols(cre: &Krate) -> impl Iterator<Item = SymbId> {
	(0..cre.symbols_len() as u32).map(|idx| SymbId::from_any(AnyId::new(idx, NodeKind::Symb)))
}

/// Takes out what neither the entry points of a shader use, nor what other crates may.
pub fn remove(cre: &mut Krate) {
	let entries: Vec<_> = cre.entries().iter().map(|entry| entry.fun).collect();
	let mut work = match entries.is_empty() {
		true => (symbols(cre))
			.filter(|&id| {
				use SymbolStat::*;
				!matches!(cre.get(id).stat, Private | Import | Copy)
			})
			.collect(),
		false => entries,
	};
	let mut used = FxHashSet::default();
	while let Some(id) = work.pop() {
		if used.insert(id) {
			uses(cre, id, &mut work);
		}
	}
	for id in symbols(cre).collect::<Vec<_>>() {
		if !used.contains(&id) {
			cre.get_mut(id).kind = SymbolKind::Dropped;
		}
	}
}

fn uses(cre: &Krate, id: SymbId, out: &mut Vec<SymbId>) {
	match cre.get(id).kind {
		SymbolKind::Variable { value, .. } => value.into_iter().for_each(|val| in_value(cre, val, out)),
		SymbolKind::Vmt { table, .. } => out.extend(cre.extra_get(table)),
		SymbolKind::Function { blocks, .. } => {
			if let Some((a, b, c)) = cre.simd_dispatch(id) {
				out.extend([a, b, c]);
			}
			for blk in cre.extra_get(blocks).map(|id| cre.get(id)) {
				for inst in cre.extra_get(blk.insts).map(|id| cre.get(id)) {
					inst.kind.for_each_value(cre, |val| in_value(cre, val, out));
				}
				if let Terminator::Return(Some(val)) | Terminator::Branch { cond: val, .. } = blk.term {
					in_value(cre, val, out);
				}
			}
		}
		SymbolKind::Dropped => {}
	}
}

fn in_value(cre: &Krate, val: Value, out: &mut Vec<SymbId>) {
	match val {
		Value::GlobalRef(id) => out.push(id),
		Value::Const(Const::Array { rng, .. } | Const::Struct { rng, .. }) => {
			cre
				.extra_get(rng)
				.for_each(|id| in_value(cre, *cre.get(id), out));
		}
		_ => {}
	}
}
