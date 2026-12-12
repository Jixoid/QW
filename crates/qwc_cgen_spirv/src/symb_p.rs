// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_mir::{self as mir, SymbolKind, TypeKind, Value};
use rspirv::dr::Builder;
use rspirv::spirv::{ExecutionMode, ExecutionModel, FunctionControl, StorageClass, Word};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
	inst_p::{InstLow, ptr_info_of_type},
	type_p::TypeLow,
	value_p::{FunCtx, ModCtx, PtrInfo, ValueLow},
};


pub struct EntryPointInfo {
	pub id: Word,
	pub sym: mir::SymbId,
	pub name: String,
	pub model: ExecutionModel,
}

pub struct SymbLow;

impl SymbLow {
	fn symbol_ids(cre: &mir::Krate) -> impl Iterator<Item = mir::SymbId> {
		(0..cre.symbols_len())
			.map(|idx| mir::SymbId::from_any(mir::AnyId::new(idx as u32, mir::id::NodeKind::Symb)))
	}

	pub fn declare_symbols(
		b: &mut Builder,
		cre: &mir::Krate,
		m: &mut ModCtx,
		entry_points: &mut Vec<EntryPointInfo>,
	) -> Result<(), String> {
		for sym_id in Self::symbol_ids(cre) {
			let sym = cre.get(sym_id);

			match sym.kind {
				SymbolKind::Function { .. } => {
					let fn_id = b.id();
					m.symbols.insert(sym_id, fn_id);

					if let Some(stage) = sym.shader {
						let model = match stage {
							mir::ShaderStage::Vertex => ExecutionModel::Vertex,
							mir::ShaderStage::Fragment => ExecutionModel::Fragment,
							mir::ShaderStage::Compute => ExecutionModel::GLCompute,
						};
						entry_points.push(EntryPointInfo {
							id: fn_id,
							sym: sym_id,
							name: cre.sym_str(sym.name).to_string(),
							model,
						});
					}
				}

				SymbolKind::Variable { .. } => {
					m.symbols.insert(sym_id, b.id());
				}

				SymbolKind::Vmt { .. } => {}
			}
		}

		Ok(())
	}

	/// Module-level variables become `Private` variables.
	pub fn define_globals(
		b: &mut Builder,
		cre: &mir::Krate,
		ty_low: &mut TypeLow,
		m: &mut ModCtx,
	) -> Result<(), String> {
		for sym_id in Self::symbol_ids(cre) {
			let sym = cre.get(sym_id);
			let SymbolKind::Variable { value, .. } = sym.kind else {
				continue;
			};
			let name = cre.sym_str(sym.name);

			if matches!(sym.stat, mir::SymbolStat::Import) {
				return Err(format!(
					"SPIR-V: external variable `{name}` is not supported"
				));
			}

			let init = match value {
				Value::Const(c) => Some(ValueLow::low_const(b, cre, ty_low, &c, Some(sym.ety))?),
				_ => {
					return Err(format!(
						"SPIR-V: variable `{name}` must be initialized with a constant"
					));
				}
			};

			let var_id = m.symbols[&sym_id];
			let ptr_ty = ty_low.pointer_type(b, cre, sym.ety, StorageClass::Private)?;
			b.variable(ptr_ty, Some(var_id), StorageClass::Private, init);
			m.globals.insert(
				sym_id,
				PtrInfo {
					pointee: sym.ety,
					sc: StorageClass::Private,
				},
			);
			m.interface.push(var_id);
		}

		Ok(())
	}

	pub fn define_functions(
		b: &mut Builder,
		cre: &mir::Krate,
		ty_low: &mut TypeLow,
		m: &mut ModCtx,
	) -> Result<(), String> {
		for sym_id in Self::symbol_ids(cre) {
			let sym = cre.get(sym_id);
			let SymbolKind::Function { entry, blocks } = sym.kind else {
				continue;
			};
			let name = cre.sym_str(sym.name);

			if matches!(sym.stat, mir::SymbolStat::Import) {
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
		cre: &mir::Krate,
		ty_low: &mut TypeLow,
		m: &mut ModCtx,
		sym_id: mir::SymbId,
		entry: mir::BlokId,
		blocks: mir::BlokRng,
	) -> Result<(), String> {
		let err = |e: rspirv::dr::Error| e.to_string();
		let sym = cre.get(sym_id);
		let fn_id = m.symbols[&sym_id];
		let TypeKind::Fun { args, ret } = cre.get(sym.ety).kind else {
			return Err(format!("expected function type for symbol {:?}", sym_id));
		};

		let ret_w = ty_low.low(b, cre, ret)?;
		let fn_ty_w = ty_low.low(b, cre, sym.ety)?;

		b.begin_function(ret_w, Some(fn_id), FunctionControl::NONE, fn_ty_w)
			.map_err(err)?;

		let is_void = matches!(cre.get(ret).kind, TypeKind::Unit);
		let mut fctx = FunCtx::new((!is_void).then_some(ret));

		// Parameters. `()` parameters are dropped from the signature but keep their index.
		for arg_id in cre.extra_get(args) {
			if matches!(cre.get(arg_id).kind, TypeKind::Unit) {
				fctx.param_map.push(0);
				fctx.param_ty.push(0);
				fctx.param_ptr.push(None);
				continue;
			}
			let arg_w = ty_low.low(b, cre, arg_id)?;
			let param_w = b.function_parameter(arg_w).map_err(err)?;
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
			b.begin_block(Some(block_map[&blk_id])).map_err(err)?;

			// All function variables go at the start of the first block.
			if i == 0 {
				for &blk in &reachable {
					for inst_id in cre.extra_get(cre.get(blk).insts) {
						InstLow::low_alloca(b, cre, ty_low, &mut fctx, inst_id)?;
					}
				}
			}

			let blk = cre.get(blk_id);
			for inst_id in cre.extra_get(blk.insts) {
				InstLow::low_inst(b, cre, ty_low, m, &mut fctx, inst_id)?;
			}

			InstLow::low_term(b, cre, ty_low, m, &fctx, &block_map, blk)?;
		}

		for blk_id in unreachable {
			b.begin_block(Some(block_map[&blk_id])).map_err(err)?;
			b.unreachable().map_err(err)?;
		}

		b.end_function().map_err(err)?;
		Ok(())
	}

	pub fn register_entry_points(
		b: &mut Builder,
		cre: &mir::Krate,
		m: &ModCtx,
		entry_points: &[EntryPointInfo],
	) -> Result<(), String> {
		for ep in entry_points {
			let TypeKind::Fun { args, ret } = cre.get(cre.get(ep.sym).ety).kind else {
				return Err(format!(
					"SPIR-V: entry point `{}` is not a function",
					ep.name
				));
			};
			if args.count() != 0 || !matches!(cre.get(ret).kind, TypeKind::Unit) {
				return Err(format!(
					"SPIR-V: entry point `{}` must take no parameters and return nothing",
					ep.name
				));
			}

			// SPIR-V 1.4+ lists every module-level variable the entry point uses.
			b.entry_point(ep.model, ep.id, &ep.name, m.interface.clone());
			match ep.model {
				ExecutionModel::Fragment => {
					b.execution_mode(ep.id, ExecutionMode::OriginUpperLeft, vec![]);
				}
				ExecutionModel::GLCompute => {
					b.execution_mode(ep.id, ExecutionMode::LocalSize, vec![1, 1, 1]);
				}
				_ => {}
			}
		}

		Ok(())
	}
}

fn compute_rpo(cre: &mir::Krate, entry: mir::BlokId) -> Vec<mir::BlokId> {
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
		let succs: Vec<mir::BlokId> = match &cre.get(blk_id).term {
			mir::Terminator::Jump(to) => vec![*to],
			mir::Terminator::Branch {
				then_bb, else_bb, ..
			} => vec![*then_bb, *else_bb],
			mir::Terminator::Return(..) | mir::Terminator::Unreachable | mir::Terminator::Trap => vec![],
		};
		for succ in succs.into_iter().rev() {
			if !visited.contains(&succ) {
				stack.push((succ, false));
			}
		}
	}

	post_order.reverse();
	post_order
}
