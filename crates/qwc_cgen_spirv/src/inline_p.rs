// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir::{self as lir, SymbolKind, Terminator, TypeKind, Value};
use rspirv::dr::Builder;
use rspirv::spirv::{LoopControl, StorageClass, Word};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
	inst_p::{InstLow, ptr_info_of_type},
	symb_p::compute_rpo,
	type_p::{TypeLow, storage_class},
	value_p::{FunCtx, ModCtx, PtrInfo, ValueLow},
};


/// SPIR-V's logical addressing cannot pass a pointer to a uniform or storage buffer to a call,
/// so a function that takes or returns one is not emitted: each call is replaced by its body.
/// The same goes for one called with a pointer into a variable, as `f(s.x.&)`.
pub struct InlineLow;

/// The value an inlined call results in.
pub struct Inlined {
	pub word: Word,
	pub ty: Word,
	pub ptr: Option<PtrInfo>,
}

impl InlineLow {
	/// Marks every function to inline; entry points get their buffers from variables.
	pub fn find(cre: &lir::Krate, m: &mut ModCtx) -> Result<(), String> {
		for sym_id in m.symbols.keys().copied().collect::<Vec<_>>() {
			let sym = cre.get(sym_id);
			if !matches!(sym.kind, SymbolKind::Function { .. })
				|| cre.entries().iter().any(|ep| ep.fun == sym_id)
			{
				continue;
			}
			let TypeKind::Fun { args, ret } = cre.get(sym.ety).kind else {
				continue;
			};
			let mut buffer = false;
			for ty in cre.extra_get(args).chain([ret]) {
				if let TypeKind::Ptr { space, .. } = cre.get(ty).kind {
					let sc = storage_class(space)?;
					buffer |= matches!(sc, StorageClass::Uniform | StorageClass::StorageBuffer);
				}
			}
			if buffer {
				m.inline.insert(sym_id);
			}
		}
		loop {
			let found = Self::with_inner_pointers(cre, m)?;
			if found.is_empty() {
				return Ok(());
			}
			m.inline.extend(found);
		}
	}

	/// The functions called with a pointer to a part of a variable and not marked yet. What an
	/// inlined function passes on from its own parameters may be one as well.
	fn with_inner_pointers(cre: &lir::Krate, m: &ModCtx) -> Result<Vec<lir::SymbId>, String> {
		let mut found = vec![];
		for &sym in m.symbols.keys() {
			let Some((_, blocks)) = Self::blocks_of(cre, sym) else {
				continue;
			};
			let insts = || {
				blocks
					.iter()
					.flat_map(|&blk| cre.extra_get(cre.get(blk).insts))
					.map(|inst| cre.get(inst))
			};
			let vars: FxHashSet<_> = insts()
				.filter(|it| matches!(it.kind, lir::Expr::StackAlloca { .. }))
				.filter_map(|it| it.dest)
				.collect();

			for it in insts() {
				let lir::Expr::Call {
					callee: Value::GlobalRef(callee),
					args,
				} = it.kind
				else {
					continue;
				};
				let TypeKind::Fun { args: tys, .. } = cre.get(cre.get(callee).ety).kind else {
					continue;
				};
				if m.inline.contains(&callee) || Self::blocks_of(cre, callee).is_none() {
					continue;
				}
				for (arg, ty) in cre.extra_get(args).zip(cre.extra_get(tys)) {
					let TypeKind::Ptr { space, .. } = cre.get(ty).kind else {
						continue;
					};
					let inner = match *cre.get(arg) {
						Value::SSA(ssa) => !vars.contains(&ssa),
						Value::Param(_) => m.inline.contains(&sym),
						_ => false,
					};
					if inner && storage_class(space)? == StorageClass::Function {
						found.push(callee);
						break;
					}
				}
			}
		}
		Ok(found)
	}

	/// Whether `blk` calls a function to inline.
	pub fn calls_inlined(cre: &lir::Krate, m: &ModCtx, blk: &lir::Block) -> bool {
		!Self::callees(cre, m, std::slice::from_ref(blk)).is_empty()
	}

	fn callees(cre: &lir::Krate, m: &ModCtx, blocks: &[lir::Block]) -> Vec<lir::SymbId> {
		let mut out = vec![];
		for blk in blocks {
			for inst in cre.extra_get(blk.insts) {
				if let lir::Expr::Call {
					callee: Value::GlobalRef(sym),
					..
				} = cre.get(inst).kind
					&& m.inline.contains(&sym)
				{
					out.push(sym);
				}
			}
		}
		out
	}

	fn blocks_of(cre: &lir::Krate, sym: lir::SymbId) -> Option<(lir::BlokId, Vec<lir::BlokId>)> {
		let SymbolKind::Function { entry, blocks } = cre.get(sym).kind else {
			return None;
		};
		Some((entry, cre.extra_get(blocks).collect()))
	}

	/// The variables of every function inlined into one made of `blocks`; at the start of its
	/// first block, as SPIR-V requires.
	pub fn prepare(
		b: &mut Builder,
		cre: &lir::Krate,
		ty_low: &mut TypeLow,
		m: &ModCtx,
		fctx: &mut FunCtx,
		blocks: &[lir::BlokId],
	) -> Result<(), String> {
		let of = |ids: &[lir::BlokId]| ids.iter().map(|&id| *cre.get(id)).collect::<Vec<_>>();
		let mut stack = Self::callees(cre, m, &of(blocks));
		while let Some(callee) = stack.pop() {
			if fctx.inlined.contains_key(&callee) {
				continue;
			}
			let (_, cblocks) =
				Self::blocks_of(cre, callee).ok_or("SPIR-V: call of a function without a body")?;
			let TypeKind::Fun { ret, .. } = cre.get(cre.get(callee).ety).kind else {
				unreachable!()
			};
			let unit = matches!(cre.get(ret).kind, TypeKind::Unit);
			let mut cctx = FunCtx::new(callee, (!unit).then_some(ret));
			for &blk in &cblocks {
				for inst in cre.extra_get(cre.get(blk).insts) {
					InstLow::low_alloca(b, cre, ty_low, &mut cctx, inst)?;
				}
			}
			fctx.inlined.insert(callee, cctx);
			stack.extend(Self::callees(cre, m, &of(&cblocks)));
		}
		Ok(())
	}

	/// The body of `callee` in place of a call of it with `args`. Several `return`s branch out of
	/// a loop that runs once, which structured control flow allows.
	pub fn call(
		b: &mut Builder,
		cre: &lir::Krate,
		ty_low: &mut TypeLow,
		m: &mut ModCtx,
		fctx: &mut FunCtx,
		callee: lir::SymbId,
		args: &[(Value, lir::TypeId)],
	) -> Result<Option<Inlined>, String> {
		let err = |e: rspirv::dr::Error| e.to_string();
		let (entry, blocks) =
			Self::blocks_of(cre, callee).ok_or("SPIR-V: call of a function without a body")?;
		let TypeKind::Fun { ret, .. } = cre.get(cre.get(callee).ety).kind else {
			unreachable!()
		};
		let mut cctx = fctx
			.inlined
			.remove(&callee)
			.ok_or("SPIR-V: a function that takes a buffer cannot call itself")?;

		cctx.param_map.clear();
		cctx.param_ty.clear();
		cctx.param_ptr.clear();
		for &(val, ty) in args {
			if matches!(cre.get(ty).kind, TypeKind::Unit) {
				cctx.param_map.push(0);
				cctx.param_ty.push(0);
				cctx.param_ptr.push(None);
				continue;
			}
			cctx
				.param_map
				.push(ValueLow::low(b, cre, ty_low, m, fctx, &val, Some(ty))?);
			cctx.param_ty.push(match val {
				Value::SSA(_) | Value::Param(_) => fctx.value_ty(&val).unwrap_or(0),
				_ => ty_low.low(b, cre, ty)?,
			});
			cctx
				.param_ptr
				.push(fctx.ptr_info(m, &val).or(ptr_info_of_type(cre, ty)?));
		}
		cctx.inlined = std::mem::take(&mut fctx.inlined);
		cctx.nonuniform = std::mem::take(&mut fctx.nonuniform);

		let reachable = compute_rpo(cre, entry);
		let returns = reachable
			.iter()
			.filter(|&&blk| matches!(cre.get(blk).term, Terminator::Return(_)))
			.count();
		let mut block_map = FxHashMap::default();
		for &blk in &blocks {
			block_map.insert(blk, b.id());
		}
		let cont = b.id();

		let wrap = (returns > 1).then(|| (b.id(), b.id()));
		match wrap {
			Some((header, back)) => {
				b.branch(header).map_err(err)?;
				b.begin_block(Some(header)).map_err(err)?;
				b.loop_merge(cont, back, LoopControl::NONE, [])
					.map_err(err)?;
				b.branch(block_map[&entry]).map_err(err)?;
			}
			None => b.branch(block_map[&entry]).map_err(err)?,
		}

		let mut results = vec![];
		for &blk_id in &reachable {
			let blk = cre.get(blk_id);
			Self::begin(b, cre, m, &block_map, block_map[&blk_id], blk)?;
			for inst in cre.extra_get(blk.insts) {
				InstLow::low_inst(b, cre, ty_low, m, &mut cctx, inst)?;
			}
			match blk.term {
				Terminator::Return(val) => {
					if let Some(val) = val
						&& !matches!(cre.get(ret).kind, TypeKind::Unit)
					{
						let word = ValueLow::low(b, cre, ty_low, m, &cctx, &val, Some(ret))?;
						results.push((word, Self::label(b), cctx.ptr_info(m, &val)));
					}
					b.branch(cont).map_err(err)?;
				}
				_ => {
					let split = Self::splits(cre, m, blk);
					InstLow::low_term(b, cre, ty_low, m, &cctx, &block_map, blk, !split)?;
				}
			}
		}
		for &blk_id in &blocks {
			if !reachable.contains(&blk_id) {
				b.begin_block(Some(block_map[&blk_id])).map_err(err)?;
				b.unreachable().map_err(err)?;
			}
		}
		if let Some((header, back)) = wrap {
			b.begin_block(Some(back)).map_err(err)?;
			b.branch(header).map_err(err)?;
		}
		b.begin_block(Some(cont)).map_err(err)?;

		fctx.inlined = std::mem::take(&mut cctx.inlined);
		fctx.nonuniform = std::mem::take(&mut cctx.nonuniform);
		fctx.inlined.insert(callee, cctx);

		if matches!(cre.get(ret).kind, TypeKind::Unit) || results.is_empty() {
			return Ok(None);
		}
		let ty = ty_low.low(b, cre, ret)?;
		let ptr = results[0].2;
		let word = if results.len() == 1 {
			results[0].0
		} else {
			let pairs = results.iter().map(|&(w, label, _)| (w, label));
			b.phi(ty, None, pairs).map_err(err)?
		};
		Ok(Some(Inlined { word, ty, ptr }))
	}

	/// A loop header that inlines a call: the loop starts in a block of its own, before the call
	/// splits the header.
	pub fn splits(cre: &lir::Krate, m: &ModCtx, blk: &lir::Block) -> bool {
		matches!(blk.merge, Some(lir::Merge::Loop { .. })) && Self::calls_inlined(cre, m, blk)
	}

	/// Starts the block `label` of `blk`.
	pub fn begin(
		b: &mut Builder,
		cre: &lir::Krate,
		m: &ModCtx,
		block_map: &FxHashMap<lir::BlokId, Word>,
		label: Word,
		blk: &lir::Block,
	) -> Result<(), String> {
		let err = |e: rspirv::dr::Error| e.to_string();
		b.begin_block(Some(label)).map_err(err)?;
		if Self::splits(cre, m, blk)
			&& let Some(lir::Merge::Loop {
				merge_bb,
				continue_bb,
			}) = blk.merge
		{
			b.loop_merge(
				block_map[&merge_bb],
				block_map[&continue_bb],
				LoopControl::NONE,
				[],
			)
			.map_err(err)?;
			let body = b.id();
			b.branch(body).map_err(err)?;
			b.begin_block(Some(body)).map_err(err)?;
		}
		Ok(())
	}

	/// The label of the block being built.
	fn label(b: &Builder) -> Word {
		let module = b.module_ref();
		let f = &module.functions[b.selected_function().unwrap()];
		f.blocks[b.selected_block().unwrap()]
			.label
			.as_ref()
			.and_then(|l| l.result_id)
			.unwrap()
	}
}
