// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir::{self as lir, SymbolKind, TypeKind, Value};
use rspirv::dr::{Builder, Operand};
use rspirv::spirv::{FunctionControl, Op, StorageClass, Word};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
	inst_p::{InstLow, ptr_info_of_type},
	type_p::TypeLow,
	value_p::{FunCtx, ModCtx, PtrInfo, ValueLow},
};


pub struct SymbLow;

impl SymbLow {
	fn symbol_ids(cre: &lir::Krate) -> impl Iterator<Item = lir::SymbId> {
		(0..cre.symbols_len())
			.map(|idx| lir::SymbId::from_any(lir::AnyId::new(idx as u32, lir::id::NodeKind::Symb)))
	}

	pub fn declare_symbols(b: &mut Builder, cre: &lir::Krate, m: &mut ModCtx) -> Result<(), String> {
		for sym_id in Self::symbol_ids(cre) {
			let sym = cre.get(sym_id);

			match sym.kind {
				SymbolKind::Function { .. } => {
					m.symbols.insert(sym_id, b.id());
				}

				SymbolKind::Variable { .. } => {
					m.symbols.insert(sym_id, b.id());
				}

				SymbolKind::Vmt { .. } | SymbolKind::Dropped => {}
			}
		}

		Ok(())
	}

	/// Module-level variables become `Private` variables, or `Workgroup` ones without a value.
	pub fn define_globals(
		b: &mut Builder,
		cre: &lir::Krate,
		ty_low: &mut TypeLow,
		m: &mut ModCtx,
	) -> Result<(), String> {
		for sym_id in Self::symbol_ids(cre) {
			let sym = cre.get(sym_id);
			let SymbolKind::Variable { value, space, .. } = sym.kind else {
				continue;
			};
			let name = cre.sym_str(sym.name);

			if matches!(sym.stat, lir::SymbolStat::Import) {
				return Err(format!(
					"SPIR-V: external variable `{name}` is not supported"
				));
			}

			let class = if space == qwc_target::GpuAddrSpace::Workgroup as u16 {
				StorageClass::Workgroup
			} else {
				StorageClass::Private
			};
			let init = match value {
				Some(Value::Const(c)) => Some(ValueLow::low_const(b, cre, ty_low, &c, Some(sym.ety))?),
				None if class == StorageClass::Workgroup => None,
				_ => {
					return Err(format!(
						"SPIR-V: variable `{name}` must be initialized with a constant"
					));
				}
			};

			let var_id = m.symbols[&sym_id];
			let ptr_ty = ty_low.pointer_type(b, cre, sym.ety, class, lir::StructRule::NATURAL)?;
			b.variable(ptr_ty, Some(var_id), class, init);
			m.globals.insert(sym_id, PtrInfo::new(sym.ety, class));
			m.interface.push(var_id);
		}

		Ok(())
	}

	pub fn define_functions(
		b: &mut Builder,
		cre: &lir::Krate,
		ty_low: &mut TypeLow,
		m: &mut ModCtx,
	) -> Result<(), String> {
		for sym_id in Self::symbol_ids(cre) {
			let sym = cre.get(sym_id);
			let SymbolKind::Function { entry, blocks } = sym.kind else {
				continue;
			};
			let name = cre.sym_str(sym.name);

			if matches!(sym.stat, lir::SymbolStat::Import) {
				return Err(format!(
					"SPIR-V: external function `{name}` is not supported (every function needs a body)"
				));
			}

			Self::define_function(b, cre, ty_low, m, sym_id, entry, blocks)
				.map_err(|e| format!("{e} (in function `{name}`)"))?;
		}

		Ok(())
	}

	#[allow(clippy::too_many_arguments)]
	fn define_function(
		b: &mut Builder,
		cre: &lir::Krate,
		ty_low: &mut TypeLow,
		m: &mut ModCtx,
		sym_id: lir::SymbId,
		entry: lir::BlokId,
		blocks: lir::BlokRng,
	) -> Result<(), String> {
		let err = |e: rspirv::dr::Error| e.to_string();
		let sym = cre.get(sym_id);
		let fn_id = m.symbols[&sym_id];
		let TypeKind::Fun { args, ret } = cre.get(sym.ety).kind else {
			return Err(format!("expected function type for symbol {:?}", sym_id));
		};

		// An entry point takes and returns nothing; its prologue reads the parameters
		let is_entry = m.entries.contains_key(&sym_id);
		let (ret_w, fn_ty_w) = if is_entry {
			let void = b.type_void();
			(void, b.type_function(void, []))
		} else {
			(ty_low.low(b, cre, ret)?, ty_low.low(b, cre, sym.ety)?)
		};

		b.begin_function(ret_w, Some(fn_id), FunctionControl::NONE, fn_ty_w)
			.map_err(err)?;

		let is_void = matches!(cre.get(ret).kind, TypeKind::Unit);
		let mut fctx = FunCtx::new(sym_id, (!is_void).then_some(ret));
		fctx.entry = is_entry.then_some(sym_id);

		// Parameters. `()` parameters are dropped from the signature but keep their index.
		for arg_id in cre.extra_get(args) {
			if is_entry {
				// Bound in the prologue
				fctx.param_map.push(0);
				fctx.param_ty.push(0);
				fctx.param_ptr.push(ptr_info_of_type(cre, arg_id)?);
				continue;
			}
			if matches!(cre.get(arg_id).kind, TypeKind::Unit) {
				fctx.param_map.push(0);
				fctx.param_ty.push(0);
				fctx.param_ptr.push(None);
				continue;
			}
			let arg_w = ty_low.low(b, cre, arg_id)?;
			let param_w = b.function_parameter(arg_w).map_err(err)?;
			let param = lir::Value::Param(fctx.param_map.len() as u32);
			if m.nonuniform.has(sym_id, param) {
				InstLow::mark_nonuniform(b, m, &mut fctx, param_w);
			}
			fctx.param_map.push(param_w);
			fctx.param_ty.push(arg_w);
			fctx.param_ptr.push(ptr_info_of_type(cre, arg_id)?);
		}

		// Labels
		let mut block_map = FxHashMap::default();
		block_map.insert(entry, b.id());
		for blk_id in cre.extra_get(blocks) {
			block_map.entry(blk_id).or_insert_with(|| b.id());
		}

		// Reachable blocks in reverse post-order: every block comes after its dominators.
		// Unreachable blocks follow; they may still be named as merge or continue targets.
		let reachable = compute_rpo(cre, entry);
		let reachable_set: FxHashSet<_> = reachable.iter().copied().collect();
		let unreachable: Vec<_> = cre
			.extra_get(blocks)
			.filter(|blk| !reachable_set.contains(blk))
			.collect();

		for (i, &blk_id) in reachable.iter().enumerate() {
			let blk = cre.get(blk_id);
			if i == 0 {
				b.begin_block(Some(block_map[&blk_id])).map_err(err)?;
			}

			// All function variables go at the start of the first block.
			if i == 0 {
				for &blk in &reachable {
					for inst_id in cre.extra_get(cre.get(blk).insts) {
						InstLow::low_alloca(b, cre, ty_low, &mut fctx, inst_id)?;
					}
				}
				if is_entry {
					let io = &m.entries[&sym_id];
					for (idx, arg_id) in cre.extra_get(args).enumerate() {
						if matches!(cre.get(arg_id).kind, TypeKind::Unit) {
							continue;
						}
						let word = crate::entry_p::EntryLow::param(b, cre, ty_low, io, idx as u32, arg_id)?;
						fctx.param_map[idx] = word;
						fctx.param_ty[idx] = ty_low.low(b, cre, arg_id)?;
					}
				}
			}

			if i > 0 {
				b.begin_block(Some(block_map[&blk_id])).map_err(err)?;
			}
			for inst_id in cre.extra_get(blk.insts) {
				InstLow::low_inst(b, cre, ty_low, m, &mut fctx, inst_id)?;
			}

			InstLow::low_term(b, cre, ty_low, m, &fctx, &block_map, blk)?;
		}

		for blk_id in unreachable {
			b.begin_block(Some(block_map[&blk_id])).map_err(err)?;
			b.unreachable().map_err(err)?;
		}

		Self::fill_phis(b, cre, ty_low, m, &mut fctx, &block_map)?;
		b.end_function().map_err(err)?;
		Ok(())
	}

	fn fill_phis(
		b: &mut Builder,
		cre: &lir::Krate,
		ty_low: &mut TypeLow,
		m: &ModCtx,
		fctx: &mut FunCtx,
		block_map: &FxHashMap<lir::BlokId, Word>,
	) -> Result<(), String> {
		let mut filled = FxHashMap::default();
		for (word, expr) in std::mem::take(&mut fctx.phis) {
			let lir::Expr::Phi { kind, from, args } = expr else {
				unreachable!()
			};
			let mut operands = vec![];
			for (from, arg) in cre.extra_get(from).zip(cre.extra_get(args)) {
				let arg = ValueLow::low(b, cre, ty_low, m, fctx, cre.get(arg), Some(kind))?;
				operands.push(Operand::IdRef(arg));
				operands.push(Operand::IdRef(block_map[&from]));
			}
			filled.insert(word, operands);
		}
		let at = b.selected_function().unwrap();
		for inst in (b.module_mut().functions[at].blocks.iter_mut()).flat_map(|blk| &mut blk.instructions) {
			if inst.class.opcode == Op::Phi
				&& let Some(operands) = inst.result_id.and_then(|id| filled.remove(&id))
			{
				inst.operands = operands;
			}
		}
		Ok(())
	}
}

pub(crate) fn compute_rpo(cre: &lir::Krate, entry: lir::BlokId) -> Vec<lir::BlokId> {
	// Iterative DFS, so deeply nested code does not overflow the stack.
	let mut visited = FxHashSet::default();
	let mut post_order = Vec::new();
	let mut stack = vec![(entry, false)];

	while let Some((blk_id, expanded)) = stack.pop() {
		if expanded {
			post_order.push(blk_id);
			continue;
		}
		if !visited.insert(blk_id) {
			continue;
		}
		stack.push((blk_id, true));

		// Successors are pushed in reverse so they are visited in order.
		let mut succs: Vec<lir::BlokId> = match &cre.get(blk_id).term {
			lir::Terminator::Jump(to) => vec![*to],
			lir::Terminator::Branch {
				then_bb, else_bb, ..
			} => vec![*then_bb, *else_bb],
			lir::Terminator::Return(..) | lir::Terminator::Unreachable | lir::Terminator::Trap => vec![],
		};
		// The way back to the head of a loop has to be there even if no round ends.
		if let Some(lir::Merge::Loop { continue_bb, .. }) = cre.get(blk_id).merge {
			succs.push(continue_bb);
		}
		for succ in succs.into_iter().rev() {
			if !visited.contains(&succ) {
				stack.push((succ, false));
			}
		}
	}

	post_order.reverse();
	post_order
}
