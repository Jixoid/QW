// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_mir::{self as mir, TypeKind};
use rspirv::dr::{self, Builder, Operand};
use rspirv::spirv::{
	BuiltIn, Capability, Decoration, ExecutionMode, ExecutionModel, FunctionControl, Op,
	StorageClass, Word,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{type_p::TypeLow, value_p::ModCtx};


/// A shader entry point becomes a `void()` function that reads the pipeline inputs from
/// `Input`/`PushConstant` variables, calls the QW function and writes its result to `Output`
/// variables.
pub struct EntryLow;

impl EntryLow {
	pub fn low_all(
		b: &mut Builder,
		cre: &mir::Krate,
		ty_low: &mut TypeLow,
		m: &mut ModCtx,
	) -> Result<(), String> {
		let calls = Self::call_graph(b.module_ref(), m);
		for ep in cre.entries() {
			let name = cre.sym_str(cre.get(ep.fun).name).to_string();
			Self::low(b, cre, ty_low, m, &calls, ep, &name)
				.map_err(|e| format!("{e} (in entry point `{name}`)"))?;
		}
		Ok(())
	}

	fn low(
		b: &mut Builder,
		cre: &mir::Krate,
		ty_low: &mut TypeLow,
		m: &mut ModCtx,
		calls: &FxHashMap<Word, (Vec<Word>, Vec<Word>)>,
		ep: &mir::EntryPoint,
		name: &str,
	) -> Result<(), String> {
		let err = |e: dr::Error| e.to_string();
		let TypeKind::Fun { args, ret } = cre.get(cre.get(ep.fun).ety).kind else {
			return Err("not a function".to_string());
		};
		let args: Vec<mir::TypeId> = cre.extra_get(args).collect();

		// Variables
		let mut interface = vec![];
		let mut ins = Vec::with_capacity(ep.inputs.len());
		for io in &ep.inputs {
			let (var, pc) = Self::variable(b, cre, ty_low, m, io, StorageClass::Input)?;
			interface.push(var);
			ins.push((io, var, pc));
		}
		let mut outs = Vec::with_capacity(ep.outputs.len());
		for io in &ep.outputs {
			let (var, _) = Self::variable(b, cre, ty_low, m, io, StorageClass::Output)?;
			interface.push(var);
			outs.push((io, var));
		}

		// Body
		let void = b.type_void();
		let fn_ty = b.type_function(void, []);
		let wrapper = b
			.begin_function(void, None, FunctionControl::NONE, fn_ty)
			.map_err(err)?;
		b.begin_block(None).map_err(err)?;

		let mut call_args = vec![];
		for (idx, &arg) in args.iter().enumerate() {
			if matches!(cre.get(arg).kind, TypeKind::Unit) {
				continue;
			}
			let Some(&(_, var, pc)) = ins
				.iter()
				.find(|(io, ..)| io.slot == mir::IoSlot::Param(idx as u32))
			else {
				return Err(format!("parameter {idx} is not a pipeline value"));
			};
			let ty_w = ty_low.low(b, cre, arg)?;
			let val = match pc {
				Some(explicit) => {
					let loaded = b.load(explicit, None, var, None, []).map_err(err)?;
					b.copy_logical(ty_w, None, loaded).map_err(err)?
				}
				None => b.load(ty_w, None, var, None, []).map_err(err)?,
			};
			call_args.push(val);
		}

		let ret_w = ty_low.low(b, cre, ret)?;
		let res = b
			.function_call(ret_w, None, m.symbols[&ep.fun], call_args)
			.map_err(err)?;
		for (io, var) in outs {
			let val = match io.slot {
				mir::IoSlot::RetField(idx) => {
					let ty_w = ty_low.low(b, cre, io.ty)?;
					b.composite_extract(ty_w, None, res, [idx]).map_err(err)?
				}
				_ => res,
			};
			b.store(var, val, None, []).map_err(err)?;
		}
		b.ret().map_err(err)?;
		b.end_function().map_err(err)?;

		// SPIR-V 1.4+ lists every module-level variable the entry point reaches
		let mut seen = FxHashSet::default();
		let mut stack = vec![m.symbols[&ep.fun]];
		while let Some(f) = stack.pop() {
			if !seen.insert(f) {
				continue;
			}
			if let Some((vars, callees)) = calls.get(&f) {
				for v in vars {
					if !interface.contains(v) {
						interface.push(*v);
					}
				}
				stack.extend(callees);
			}
		}

		let model = match ep.stage {
			mir::ShaderStage::Vertex => ExecutionModel::Vertex,
			mir::ShaderStage::Fragment => ExecutionModel::Fragment,
			mir::ShaderStage::Compute => ExecutionModel::GLCompute,
		};
		b.entry_point(model, wrapper, name, interface);
		match ep.stage {
			mir::ShaderStage::Fragment => {
				b.execution_mode(wrapper, ExecutionMode::OriginUpperLeft, []);
				let depth = ep
					.outputs
					.iter()
					.any(|io| io.kind == mir::IoKind::Builtin(mir::Builtin::FragDepth));
				if depth {
					b.execution_mode(wrapper, ExecutionMode::DepthReplacing, []);
				}
			}
			mir::ShaderStage::Compute => {
				b.execution_mode(wrapper, ExecutionMode::LocalSize, ep.workgroup);
			}
			mir::ShaderStage::Vertex => {}
		}
		Ok(())
	}

	/// The variable of one pipeline value; for a push constant, also the explicitly laid out type
	/// it holds.
	fn variable(
		b: &mut Builder,
		cre: &mir::Krate,
		ty_low: &mut TypeLow,
		m: &mut ModCtx,
		io: &mir::IoValue,
		sc: StorageClass,
	) -> Result<(Word, Option<Word>), String> {
		match io.kind {
			mir::IoKind::PushConstant => {
				if !matches!(cre.get(io.ty).kind, TypeKind::Struct(..)) {
					return Err("a push constant must be a struct".to_string());
				}
				let explicit = ty_low.explicit(b, cre, io.ty, mir::LayoutRule::Natural, false)?;
				b.decorate(explicit, Decoration::Block, []);
				let ptr = b.type_pointer(None, StorageClass::PushConstant, explicit);
				let var = b.variable(ptr, None, StorageClass::PushConstant, None);
				Ok((var, Some(explicit)))
			}
			mir::IoKind::Resource { .. } => {
				Err("SPIR-V: resource parameters are not supported yet".to_string())
			}
			mir::IoKind::Location(loc) => {
				if matches!(cre.get(io.ty).kind, TypeKind::Bool) {
					return Err("SPIR-V: `bool` cannot cross the pipeline interface".to_string());
				}
				let var = Self::plain(b, cre, ty_low, io, sc)?;
				b.decorate(var, Decoration::Location, [loc.into()]);
				match io.interp {
					mir::Interpolation::Flat => b.decorate(var, Decoration::Flat, []),
					mir::Interpolation::NoPerspective => b.decorate(var, Decoration::NoPerspective, []),
					mir::Interpolation::Smooth => {}
				}
				Ok((var, None))
			}
			mir::IoKind::Builtin(builtin) => {
				let var = match m.builtins.get(&builtin) {
					Some(&var) if sc == StorageClass::Input => var,
					_ => Self::builtin_var(b, cre, ty_low, m, builtin, io.ty, sc)?,
				};
				if io.invariant {
					b.decorate(var, Decoration::Invariant, []);
				}
				if matches!(io.interp, mir::Interpolation::Flat) && sc == StorageClass::Input {
					b.decorate(var, Decoration::Flat, []);
				}
				Ok((var, None))
			}
		}
	}

	/// The `Input` variable of every built-in a function reads, made before the functions so they
	/// can load from it.
	pub fn declare_builtins(
		b: &mut Builder,
		cre: &mir::Krate,
		ty_low: &mut TypeLow,
		m: &mut ModCtx,
	) -> Result<(), String> {
		for idx in 0..cre.symbols_len() {
			let sym = cre.get(mir::SymbId::from_any(mir::AnyId::new(
				idx as u32,
				mir::id::NodeKind::Symb,
			)));
			let mir::SymbolKind::Function { blocks, .. } = sym.kind else {
				continue;
			};
			for blk in cre.extra_get(blocks) {
				for inst in cre.extra_get(cre.get(blk).insts) {
					if let mir::Expr::ReadBuiltin { builtin, kind } = cre.get(inst).kind
						&& !m.builtins.contains_key(&builtin)
					{
						Self::builtin_var(b, cre, ty_low, m, builtin, kind, StorageClass::Input)?;
					}
				}
			}
		}
		Ok(())
	}

	fn builtin_var(
		b: &mut Builder,
		cre: &mir::Krate,
		ty_low: &mut TypeLow,
		m: &mut ModCtx,
		builtin: mir::Builtin,
		ty: mir::TypeId,
		sc: StorageClass,
	) -> Result<Word, String> {
		let ptr = ty_low.pointer_type(b, cre, ty, sc)?;
		let var = b.variable(ptr, None, sc, None);
		if sc == StorageClass::Input {
			m.builtins.insert(builtin, var);
		}
		let builtin = match builtin {
			mir::Builtin::Position => BuiltIn::Position,
			mir::Builtin::PointSize => BuiltIn::PointSize,
			mir::Builtin::VertexIndex => BuiltIn::VertexIndex,
			mir::Builtin::InstanceIndex => BuiltIn::InstanceIndex,
			mir::Builtin::FragCoord => BuiltIn::FragCoord,
			mir::Builtin::FrontFacing => BuiltIn::FrontFacing,
			mir::Builtin::FragDepth => BuiltIn::FragDepth,
			mir::Builtin::SampleIndex => {
				m.capability(Capability::SampleRateShading);
				BuiltIn::SampleId
			}
			mir::Builtin::GlobalInvocationId => BuiltIn::GlobalInvocationId,
			mir::Builtin::LocalInvocationId => BuiltIn::LocalInvocationId,
			mir::Builtin::LocalInvocationIndex => BuiltIn::LocalInvocationIndex,
			mir::Builtin::WorkgroupId => BuiltIn::WorkgroupId,
			mir::Builtin::NumWorkgroups => BuiltIn::NumWorkgroups,
		};
		b.decorate(var, Decoration::BuiltIn, [Operand::BuiltIn(builtin)]);
		Ok(var)
	}

	fn plain(
		b: &mut Builder,
		cre: &mir::Krate,
		ty_low: &mut TypeLow,
		io: &mir::IoValue,
		sc: StorageClass,
	) -> Result<Word, String> {
		let ptr = ty_low.pointer_type(b, cre, io.ty, sc)?;
		let var = b.variable(ptr, None, sc, None);
		if io.invariant {
			b.decorate(var, Decoration::Invariant, []);
		}
		Ok(var)
	}

	/// For each function: the module-level variables it names and the functions it calls.
	fn call_graph(module: &dr::Module, m: &ModCtx) -> FxHashMap<Word, (Vec<Word>, Vec<Word>)> {
		let globals: FxHashSet<Word> = m
			.interface
			.iter()
			.chain(m.builtins.values())
			.copied()
			.collect();
		let mut graph = FxHashMap::default();
		for f in &module.functions {
			let Some(id) = f.def.as_ref().and_then(|d| d.result_id) else {
				continue;
			};
			let mut vars = vec![];
			let mut callees = vec![];
			for inst in f.blocks.iter().flat_map(|blk| &blk.instructions) {
				for (idx, op) in inst.operands.iter().enumerate() {
					let Operand::IdRef(r) = *op else {
						continue;
					};
					if inst.class.opcode == Op::FunctionCall && idx == 0 {
						callees.push(r);
					} else if globals.contains(&r) && !vars.contains(&r) {
						vars.push(r);
					}
				}
			}
			graph.insert(id, (vars, callees));
		}
		graph
	}
}
