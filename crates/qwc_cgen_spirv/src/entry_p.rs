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
	BuiltIn, Capability, Decoration, ExecutionMode, ExecutionModel, Op, StorageClass, Word,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{type_p::TypeLow, value_p::ModCtx};


/// A shader entry point is emitted as a `void()` function: its prologue reads the pipeline inputs
/// from `Input`/`PushConstant` variables and binds them to its parameters, and each `return`
/// writes the result to `Output` variables. Resources stay pointers to their variables, which
/// never cross a call.
pub struct EntryLow;

/// The variables of one entry point, made before the functions.
pub struct EntryIo {
	/// Per input: the value, its variable, and for a push constant its explicitly laid out type.
	pub inputs: Vec<(mir::IoValue, Word, Option<Word>)>,
	pub outputs: Vec<(mir::IoValue, Word)>,
}

impl EntryLow {
	/// The pipeline variables of every entry point.
	pub fn declare_io(
		b: &mut Builder,
		cre: &mir::Krate,
		ty_low: &mut TypeLow,
		m: &mut ModCtx,
	) -> Result<(), String> {
		for ep in cre.entries() {
			let mut io = EntryIo {
				inputs: vec![],
				outputs: vec![],
			};
			for value in &ep.inputs {
				let (var, pc) = Self::variable(b, cre, ty_low, m, value, StorageClass::Input)?;
				io.inputs.push((*value, var, pc));
			}
			for value in &ep.outputs {
				let (var, _) = Self::variable(b, cre, ty_low, m, value, StorageClass::Output)?;
				io.outputs.push((*value, var));
			}
			m.entries.insert(ep.fun, io);
		}
		Ok(())
	}

	/// The value of the parameter `idx` of the entry point `io`: the loaded input, or the
	/// resource's variable.
	pub fn param(
		b: &mut Builder,
		cre: &mir::Krate,
		ty_low: &mut TypeLow,
		io: &EntryIo,
		idx: u32,
		ty: mir::TypeId,
	) -> Result<Word, String> {
		let err = |e: dr::Error| e.to_string();
		let Some(&(value, var, pc)) = io
			.inputs
			.iter()
			.find(|(v, ..)| v.slot == mir::IoSlot::Param(idx))
		else {
			return Err(format!("parameter {idx} is not a pipeline value"));
		};
		if let mir::IoKind::Resource { .. } = value.kind
			&& matches!(cre.get(ty).kind, TypeKind::Ptr { .. })
		{
			return Ok(var);
		}
		let ty_w = ty_low.low(b, cre, ty)?;
		Ok(match pc {
			Some(explicit) if explicit != ty_w => {
				let loaded = b.load(explicit, None, var, None, []).map_err(err)?;
				b.copy_logical(ty_w, None, loaded).map_err(err)?
			}
			_ => b.load(ty_w, None, var, None, []).map_err(err)?,
		})
	}

	/// Writes `res`, the value the entry point `io` returns, to its outputs.
	pub fn write_outputs(
		b: &mut Builder,
		cre: &mir::Krate,
		ty_low: &mut TypeLow,
		io: &EntryIo,
		res: Option<Word>,
	) -> Result<(), String> {
		let err = |e: dr::Error| e.to_string();
		for &(value, var) in &io.outputs {
			let Some(res) = res else {
				continue;
			};
			let val = match value.slot {
				mir::IoSlot::RetField(idx) => {
					let ty_w = ty_low.low(b, cre, value.ty)?;
					b.composite_extract(ty_w, None, res, [idx]).map_err(err)?
				}
				_ => res,
			};
			b.store(var, val, None, []).map_err(err)?;
		}
		Ok(())
	}

	/// `OpEntryPoint` and the execution modes of every entry point.
	pub fn register_all(b: &mut Builder, cre: &mir::Krate, m: &ModCtx) -> Result<(), String> {
		let calls = Self::call_graph(b.module_ref(), m);
		for ep in cre.entries() {
			let name = cre.sym_str(cre.get(ep.fun).name).to_string();
			Self::register(b, m, &calls, ep, &name);
		}
		Ok(())
	}

	fn register(
		b: &mut Builder,
		m: &ModCtx,
		calls: &FxHashMap<Word, (Vec<Word>, Vec<Word>)>,
		ep: &mir::EntryPoint,
		name: &str,
	) {
		let wrapper = m.symbols[&ep.fun];

		// SPIR-V 1.4+ lists every module-level variable the entry point reaches
		let mut interface = vec![];
		let mut seen = FxHashSet::default();
		let mut stack = vec![wrapper];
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
				if m.blocks.insert(explicit) {
					b.decorate(explicit, Decoration::Block, []);
				}
				let ptr = b.type_pointer(None, StorageClass::PushConstant, explicit);
				let var = b.variable(ptr, None, StorageClass::PushConstant, None);
				Ok((var, Some(explicit)))
			}
			mir::IoKind::Resource {
				group,
				binding,
				writable,
			} => {
				let TypeKind::Ptr {
					space,
					pointee: Some(pointee),
				} = cre.get(io.ty).kind
				else {
					// A texture or sampler, read by value
					let ty = ty_low.low(b, cre, io.ty)?;
					let ptr = b.type_pointer(None, StorageClass::UniformConstant, ty);
					let var = b.variable(ptr, None, StorageClass::UniformConstant, None);
					b.decorate(var, Decoration::DescriptorSet, [group.into()]);
					b.decorate(var, Decoration::Binding, [binding.into()]);
					return Ok((var, None));
				};
				let sc = crate::type_p::storage_class(space)?;
				let ptr = ty_low.pointer_type(b, cre, pointee, sc)?;
				// A runtime array's block is decorated when it is made
				if TypeLow::is_explicit(sc) && !matches!(cre.get(pointee).kind, TypeKind::RuntimeArray(_)) {
					let rule = TypeLow::root_rule(sc);
					let block = ty_low.explicit(b, cre, pointee, rule.rule, rule.row_major)?;
					if m.blocks.insert(block) {
						b.decorate(block, Decoration::Block, []);
					}
				}
				if sc == StorageClass::UniformConstant
					&& matches!(cre.get(pointee).kind, TypeKind::RuntimeArray(_))
				{
					m.capability(Capability::RuntimeDescriptorArray);
				}
				let var = b.variable(ptr, None, sc, None);
				b.decorate(var, Decoration::DescriptorSet, [group.into()]);
				b.decorate(var, Decoration::Binding, [binding.into()]);
				if !writable && sc == StorageClass::StorageBuffer {
					b.decorate(var, Decoration::NonWritable, []);
				}
				Ok((var, None))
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
			mir::Builtin::SubgroupSize => {
				m.capability(Capability::GroupNonUniform);
				BuiltIn::SubgroupSize
			}
			mir::Builtin::SubgroupInvocationId => {
				m.capability(Capability::GroupNonUniform);
				BuiltIn::SubgroupLocalInvocationId
			}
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
		let io_vars = m.entries.values().flat_map(|io| {
			io.inputs
				.iter()
				.map(|i| i.1)
				.chain(io.outputs.iter().map(|o| o.1))
		});
		let globals: FxHashSet<Word> = m
			.interface
			.iter()
			.chain(m.builtins.values())
			.copied()
			.chain(io_vars)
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
