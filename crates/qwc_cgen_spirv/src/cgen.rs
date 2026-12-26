// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::{fs, path::Path};

use qwc_cgen::{GenOptions, GenOutput, IBackend, ICodeGen, ILinkObj, IRun, LinkOptions};
use qwc_lir as lir;
use qwc_string_interner::StrInterner;
use rspirv::binary::{Assemble, Disassemble};
use rspirv::dr::{self, Builder};
use rspirv::spirv::{AddressingModel, Capability, MemoryModel, Op, StorageClass};

use crate::{entry_p::EntryLow, inline_p::InlineLow, symb_p::SymbLow, type_p::TypeLow, value_p::ModCtx};


pub struct GenSpirV;

impl IBackend for GenSpirV {
	fn code_gen(&self) -> Box<dyn ICodeGen> {
		Box::new(Self)
	}
	fn link_obj(&self) -> Box<dyn ILinkObj> {
		Box::new(Self)
	}
	fn run(&self) -> Option<Box<dyn IRun>> {
		None
	}
}

impl ILinkObj for GenSpirV {
	fn link(
		&self,
		_target: &Path,
		_out: &Path,
		_deps: &[&Path],
		_args: &[&str],
		_options: &LinkOptions,
	) -> Result<(), String> {
		Ok(())
	}
}

impl ICodeGen for GenSpirV {
	fn generate(
		&self,
		mir: &lir::Krate,
		_sin: &StrInterner,
		outdir: &Path,
		options: &GenOptions,
	) -> Result<GenOutput, String> {
		let mut b = Builder::new();
		b.set_version(1, 6);

		b.capability(Capability::Shader);
		b.memory_model(AddressingModel::Logical, MemoryModel::GLSL450);

		let mut ty_low = TypeLow::new();
		let mut m = ModCtx::new();

		// Pass 1: ids for every symbol, so functions can refer to each other in any order
		SymbLow::declare_symbols(&mut b, mir, &mut m)?;
		InlineLow::find(mir, &mut m)?;
		m.nonuniform = lir::NonUniform::find(mir);

		// Pass 2: module-level variables, then function bodies
		SymbLow::define_globals(&mut b, mir, &mut ty_low, &mut m)?;
		EntryLow::declare_builtins(&mut b, mir, &mut ty_low, &mut m)?;
		EntryLow::declare_io(&mut b, mir, &mut ty_low, &mut m)?;
		SymbLow::define_functions(&mut b, mir, &mut ty_low, &mut m)?;

		EntryLow::register_all(&mut b, mir, &m)?;

		// Capabilities for the scalar types the module ended up using
		for cap in m
			.capabilities
			.iter()
			.copied()
			.chain(used_capabilities(b.module_ref()))
		{
			b.capability(cap);
		}
		if uses_physical_storage(b.module_ref()) {
			b.capability(Capability::PhysicalStorageBufferAddresses);
			b.memory_model(
				AddressingModel::PhysicalStorageBuffer64,
				MemoryModel::GLSL450,
			);
		}

		// Assemble and Disassemble
		let module = b.module();
		let text_ir = options.emit_ir.then(|| module.disassemble());
		let words = module.assemble();
		let binary: Vec<u8> = words.into_iter().flat_map(|w| w.to_le_bytes()).collect();

		// Write binary out.spv
		fs::write(outdir.join("out.spv"), &binary).map_err(|err| format!("io: {err}"))?;

		// Optionally write text disassembly out.spvasm
		let spvasm_path = outdir.join("out.spvasm");
		if let Some(text) = &text_ir {
			fs::write(&spvasm_path, text).map_err(|err| format!("io: {err}"))?;
		} else if spvasm_path.exists() {
			let _ = fs::remove_file(spvasm_path);
		}

		Ok(GenOutput { binary, text_ir })
	}
}


fn uses_physical_storage(module: &dr::Module) -> bool {
	module.types_global_values.iter().any(|inst| {
		inst.class.opcode == Op::TypePointer
			&& matches!(
				inst.operands.first(),
				Some(dr::Operand::StorageClass(
					StorageClass::PhysicalStorageBuffer
				))
			)
	})
}

fn used_capabilities(module: &dr::Module) -> Vec<Capability> {
	let mut caps = Vec::new();
	let mut add = |cap: Capability| {
		if !caps.contains(&cap) {
			caps.push(cap);
		}
	};

	for inst in &module.types_global_values {
		let width = match inst.operands.first() {
			Some(dr::Operand::LiteralBit32(w)) => *w,
			_ => continue,
		};
		match (inst.class.opcode, width) {
			(Op::TypeInt, 8) => add(Capability::Int8),
			(Op::TypeInt, 16) => add(Capability::Int16),
			(Op::TypeInt, 64) => add(Capability::Int64),
			(Op::TypeFloat, 16) => add(Capability::Float16),
			(Op::TypeFloat, 64) => add(Capability::Float64),
			_ => {}
		}
	}

	caps
}
