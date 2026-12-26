// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::{
	fs,
	path::{Path, PathBuf},
	process::Command,
};

use inkwell::{
	builder::Builder,
	context::Context,
	module::Module,
	passes::PassBuilderOptions,
	types::BasicTypeEnum,
	values::{FunctionValue, GlobalValue},
};
use inkwell::targets::{InitializationConfig, Target, TargetData, TargetMachine, TargetTriple};
use qwc_cgen::{
	CodeModel, GenOptions, GenOutput, IBackend, ICodeGen, ILinkObj, IRun, LinkFlavor, LinkOptions,
	LinkTarget, Optimization, RelocMode,
};
use qwc_lir::{Krate, SymbId, TypeId};
use qwc_string_interner::StrInterner;
use rustc_hash::FxHashMap;

use crate::SymbLow;


pub struct GenLLVM;

impl IBackend for GenLLVM {
	fn code_gen(&self) -> Box<dyn ICodeGen> {
		Box::new(Self)
	}
	fn link_obj(&self) -> Box<dyn ILinkObj> {
		Box::new(Self)
	}
	fn run(&self) -> Option<Box<dyn IRun>> {
		Some(Box::new(Self))
	}
}


impl ICodeGen for GenLLVM {
	fn generate(
		&self,
		cre: &Krate,
		sin: &StrInterner,
		outdir: &Path,
		options: &GenOptions,
	) -> Result<GenOutput, String> {
		// Out
		Target::initialize_all(&InitializationConfig::default());
		let triple = options
			.triple
			.clone()
			.map(|str| TargetTriple::create(&str))
			.unwrap_or_else(TargetMachine::get_default_triple);

		let ctx = Context::create();
		let machine = Target::from_triple(&triple)
			.map_err(|err| format!("{} for {}", err.to_string(), triple))?
			.create_target_machine(
				&triple,
				"generic",
				"",
				opt_into(options.opt_level),
				reloc_into(options.reloc_mode.unwrap_or(RelocMode::PIC)),
				mcmodel_into(options.code_model.unwrap_or(CodeModel::Small)),
			)
			.ok_or_else(|| String::from("target machine cannot created"))?;

		let mol = Self::compile_to_module(&ctx, "main", cre, sin, Some(&machine));

		if options.dll_export {
			SymbLow::mark_dll_exports(&mol, cre);
		}

		mol.verify().map_err(|err| err.to_string())?;

		if options.function_sections {
			for fun in mol.get_functions().filter(|f| f.count_basic_blocks() > 0) {
				let section = format!(".text.{}", fun.get_name().to_string_lossy());
				fun.set_section(Some(&section));
			}
		}

		if let Some(passes) = passes_of(options.opt_level) {
			mol
				.run_passes(passes, &machine, PassBuilderOptions::create())
				.map_err(|err| err.to_string())?;
		}

		let binary = machine
			.write_to_memory_buffer(&mol, inkwell::targets::FileType::Object)
			.map_err(|err| err.to_string())?
			.as_slice()
			.to_vec();

		let text_ir = options.emit_ir.then(|| mol.print_to_string().to_string());

		fs::write(outdir.join("out.o"), &binary).map_err(|err| format!("io: {err}"))?;

		let ll = outdir.join("out.ll");

		if let Some(text_ir) = &text_ir {
			fs::write(ll, text_ir).map_err(|err| format!("io: {err}"))?;
		} else if text_ir.is_none() && ll.exists() {
			fs::remove_file(ll).map_err(|err| format!("io: {err}"))?;
		}

		Ok(GenOutput { binary, text_ir })
	}
}

impl ILinkObj for GenLLVM {
	fn link(
		&self,
		target: &Path,
		out: &Path,
		deps: &[&Path],
		args: &[&str],
		options: &LinkOptions,
	) -> Result<(), String> {
		let mut cmd = Command::new(if cfg!(windows) { "ld.lld.exe" } else { "ld.lld" });
		let target_kind = options.target.unwrap_or(LinkTarget::Exec);

		let out_path = if let Some(custom) = &options.output {
			custom.clone()
		} else {
			match (options.flavor, target_kind) {
				(LinkFlavor::Elf, LinkTarget::Shared) => out.join("out.so"),
				(LinkFlavor::Elf, LinkTarget::Exec) => out.join("out"),
				
				(LinkFlavor::MinGW, LinkTarget::Shared) => out.join("out.dll"),
				(LinkFlavor::MinGW, LinkTarget::Exec) => out.join("out.exe"),
			}
		};

		if options.flavor == LinkFlavor::MinGW {
			let is_32 = options
				.triple
				.as_deref()
				.is_some_and(|t| t.starts_with("i686"));
			cmd.arg("-m").arg(if is_32 { "i386pe" } else { "i386pep" });

			match target_kind {
				LinkTarget::Shared => {
					let mut implib = out_path.clone().into_os_string();
					implib.push(".a");
					cmd.arg("--shared").arg("--out-implib").arg(implib);
				}
				LinkTarget::Exec => {
					cmd.arg("--subsystem").arg("console");
					if matches!(options.reloc_mode, Some(RelocMode::Static)) {
						cmd.arg("--disable-dynamicbase");
					}
				}
			}
		} else {
			if let Some(triple) = options.triple.as_deref() {
				let emul = if triple.starts_with("aarch64") {
					Some("aarch64linux")
				} else if triple.starts_with("x86_64") {
					Some("elf_x86_64")
				} else if triple.starts_with("i686") || triple.starts_with("i386") {
					Some("elf_i386")
				} else if triple.starts_with("riscv64") {
					Some("elf64lriscv")
				} else if triple.starts_with("arm") {
					Some("armelf_linux_eabi")
				} else {
					None
				};
				if let Some(m) = emul {
					cmd.arg("-m").arg(m);
				}
			}

			match target_kind {
				LinkTarget::Shared => {
					cmd.arg("-shared");
				}
				LinkTarget::Exec => {
					if let Some(reloc_mode) = &options.reloc_mode {
						cmd.arg(match reloc_mode {
							RelocMode::PIC => "--pie",
							RelocMode::Static => "--static",
						});
					}

					if options.is_dynamic {
						let dyn_linker = options
							.dynamic_linker
							.as_deref()
							.unwrap_or("/lib64/ld-linux-x86-64.so.2");
						cmd.arg("-dynamic-linker").arg(dyn_linker);
					}
				}
			}

			// code model
			if let Some(code_model) = &options.code_model {
				cmd.arg("-mllvm").arg(format!(
					"-code-model={}",
					match code_model {
						CodeModel::Kernel => "kernel",
						CodeModel::Small => "small",
						CodeModel::Medium => "medium",
						CodeModel::Large => "large",
					}
				));
			}
		}

		// lto
		if options.lto {
			cmd.arg("--lto-O2");
		}

		// strip
		if options.strip {
			cmd.arg("--strip-debug");
		}

		// main
		cmd.arg(target.join("out.o"));

		if let Some(parent) = out_path.parent()
			&& !parent.as_os_str().is_empty()
			&& !parent.exists()
		{
			fs::create_dir_all(parent).map_err(|err| format!("io: {err}"))?;
		}

		cmd.arg("-o").arg(&out_path);

		// deps
		for &dep in deps {
			cmd.arg(PathBuf::from(dep).join("out.o"));
		}

		for &arg in args {
			cmd.arg(arg);
		}


		// Linker
		let out = cmd.output().map_err(|err| format!("linker: {err}"))?;

		if !out.status.success() {
			eprint!("{}", String::from_utf8_lossy(&out.stderr));
			eprint!("{}", String::from_utf8_lossy(&out.stdout));

			return Err("linker return error".to_string());
		}

		Ok(())
	}
}

impl IRun for GenLLVM {
	fn run(&self, target: &Path, args: &[&str]) -> Result<i32, String> {
		let exe = if target.is_file() {
			target
				.canonicalize()
				.unwrap_or_else(|_| target.to_path_buf())
		} else {
			target
				.join("out")
				.canonicalize()
				.unwrap_or_else(|_| target.join("out"))
		};

		let mut cmd = Command::new(exe);
		cmd.args(args);

		let status = cmd.status().map_err(|err| format!("program: {err}"))?;

		Ok(status.code().unwrap_or(0))
	}
}


#[derive(Clone, Copy, Debug)]
pub enum SymbolVal<'ctx> {
	Global(GlobalValue<'ctx>),
	Function(FunctionValue<'ctx>),
}

pub struct CtxI<'ctx, 'a> {
	pub ctx: &'ctx Context,
	pub mol: &'a Module<'ctx>,
	pub sin: &'a StrInterner,
	pub builder: &'a Builder<'ctx>,
	pub cre: &'a Krate,
	pub data: Option<TargetData>,
}

pub struct CtxM<'ctx> {
	pub type_cache: FxHashMap<TypeId, BasicTypeEnum<'ctx>>,
	pub symbols: FxHashMap<SymbId, SymbolVal<'ctx>>,
}

impl GenLLVM {
	pub fn compile_to_module<'ctx>(
		ctx: &'ctx Context,
		module_name: &str,
		cre: &Krate,
		sin: &StrInterner,
		machine: Option<&TargetMachine>,
	) -> Module<'ctx> {
		let mol = ctx.create_module(module_name);
		if let Some(machine) = machine {
			mol.set_triple(&machine.get_triple());
			mol.set_data_layout(&machine.get_target_data().get_data_layout());
		}
		let builder = ctx.create_builder();

		let ictx = CtxI {
			ctx,
			mol: &mol,
			builder: &builder,
			cre,
			sin,
			data: machine.map(TargetMachine::get_target_data),
		};
		let mut uctx = CtxM {
			type_cache: FxHashMap::default(),
			symbols: FxHashMap::default(),
		};

		// Pass 1: Declare all symbols (prototypes & globals)
		SymbLow::declare_symbols(&mut uctx, &ictx);

		// Pass 2: Define all symbols (initializers & function bodies)
		SymbLow::define_symbols(&mut uctx, &ictx);

		mol
	}

	pub fn generate_to_string(cre: &Krate, sin: &StrInterner) -> Result<String, String> {
		let ctx = Context::create();
		let mol = Self::compile_to_module(&ctx, "main", cre, sin, None);

		mol.verify().map_err(|e| e.to_string())?;
		Ok(mol.print_to_string().to_string())
	}

	pub fn generate_to_file(cre: &Krate, sin: &StrInterner, path: &Path) -> Result<(), String> {
		let ctx = Context::create();
		let mol = Self::compile_to_module(&ctx, "main", cre, sin, None);

		mol.verify().map_err(|e| e.to_string())?;
		mol.print_to_file(path).map_err(|e| e.to_string())?;
		Ok(())
	}
}


fn mcmodel_into(it: CodeModel) -> inkwell::targets::CodeModel {
	match it {
		CodeModel::Small => inkwell::targets::CodeModel::Small,
		CodeModel::Medium => inkwell::targets::CodeModel::Medium,
		CodeModel::Large => inkwell::targets::CodeModel::Large,
		CodeModel::Kernel => inkwell::targets::CodeModel::Kernel,
	}
}

fn reloc_into(it: RelocMode) -> inkwell::targets::RelocMode {
	match it {
		RelocMode::PIC => inkwell::targets::RelocMode::PIC,
		RelocMode::Static => inkwell::targets::RelocMode::Static,
	}
}

/// The passes LLVM runs over the whole module; the level of the target machine is only for the
/// choice of instructions.
fn passes_of(it: Optimization) -> Option<&'static str> {
	match it {
		Optimization::None => None,
		Optimization::Less => Some("default<O1>"),
		Optimization::Default => Some("default<O2>"),
		Optimization::Aggressive => Some("default<O3>"),
	}
}

fn opt_into(it: Optimization) -> inkwell::OptimizationLevel {
	match it {
		Optimization::None => inkwell::OptimizationLevel::None,
		Optimization::Less => inkwell::OptimizationLevel::Less,
		Optimization::Default => inkwell::OptimizationLevel::Default,
		Optimization::Aggressive => inkwell::OptimizationLevel::Aggressive,
	}
}
