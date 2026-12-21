// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::path::{Path, PathBuf};
use qwc_arena::Files;
use qwc_diagnostic::Summary;
use qwc_target::Arch;

use crate::{BuildStartRoutine, BuildVariant, CodeModel, DumpStage, Error, OptLevel, RelocMode, exec};


#[derive(Clone)]
pub struct BuildInfo<'a> {
	pub path: &'a Path,
	pub opt_level: OptLevel,
	pub variant: BuildVariant,
	pub start_routine: BuildStartRoutine,
	pub target: Option<String>,
	pub rtl: Option<String>,
	pub reloc: RelocMode,
	pub mcmodel: CodeModel,
	pub verbose: u8,
	pub timings: bool,
	pub usages: bool,
	pub dump: Vec<DumpStage>,
	pub check_only: bool,
	pub execute: bool,
	pub dolink: bool,
}


pub fn build(info: BuildInfo) -> Result<(), Error> {
	let variant_dir = match info.variant {
		BuildVariant::Debug => "debug",
		BuildVariant::Release => "release",
		BuildVariant::RelWithDebInfo => "relwithdebinfo",
	};

	let canonical_root = info
		.path
		.canonicalize()
		.unwrap_or_else(|_| info.path.to_path_buf());
	let outdir: PathBuf = match &info.target {
		Some(t) => canonical_root.join("build").join(t).join(variant_dir),
		None => canonical_root.join("build").join(variant_dir),
	};

	let mut far = Files::default();

	// Config
	let conf = qwc_config::read_conf(&canonical_root, &mut far)?;

	let mut dep_args: Vec<String> = Vec::new();

	if !conf.deps.is_empty() {
		let mut sum = Summary::new();
		let deps = qwc_deps::find_deps(&mut sum, info.path, &conf.deps);

		for msg in sum {
			eprintln!("{}", msg.display_human(&far));
		}

		let deps = deps.ok_or_else(|| Error::New | "dependencies not resolved")?;

		for (name, path) in &deps {
			let mut sub_info = info.clone();
			sub_info.path = path;
			sub_info.dump = vec![];
			sub_info.execute = false;
			sub_info.dolink = false;

			build(sub_info)?;

			let dep_base = path
				.canonicalize()
				.unwrap_or_else(|_| path.clone())
				.join("build");
			let dep_outdir = match &info.target {
				Some(t) => dep_base.join(t).join(variant_dir),
				None => dep_base.join(variant_dir),
			};

			dep_args.push(format!("{name}={}", dep_outdir.display()));
		}
	}

	let mut args: Vec<String> = vec![
		"--path".into(),
		info.path.to_string_lossy().into_owned(),
		"--outdir".into(),
		outdir.to_string_lossy().into_owned(),
		"--krate-name".into(),
		conf.name.clone(),
	];
	if let Some(target) = &info.target {
		args.push("--target".into());
		args.push(target.clone());
	} else {
		args.push("--arch".into());
		args.push(arch_arg(conf.arch).into());
	}
	args.extend([
		"-O".into(),
		match info.opt_level {
			OptLevel::O0 => "O0",
			OptLevel::O1 => "O1",
			OptLevel::O2 => "O2",
			OptLevel::O3 => "O3",
		}
		.into(),
		"--variant".into(),
		match info.variant {
			BuildVariant::Debug => "debug",
			BuildVariant::Release => "release",
			BuildVariant::RelWithDebInfo => "rel-with-deb-info",
		}
		.into(),
		"--start-routine".into(),
		match info.start_routine {
			BuildStartRoutine::CRT => "crt",
			BuildStartRoutine::QRT => "qrt",
			BuildStartRoutine::CQRT => "cqrt",
		}
		.into(),
		"--reloc".into(),
		match info.reloc {
			RelocMode::PIC => "pic",
			RelocMode::Static => "static",
		}
		.into(),
		"--mcmodel".into(),
		match info.mcmodel {
			CodeModel::Small => "small",
			CodeModel::Medium => "medium",
			CodeModel::Large => "large",
			CodeModel::Kernel => "kernel",
		}
		.into(),
	]);

	if let Some(rtl) = &info.rtl {
		args.push("--rtl".into());
		args.push(rtl.clone());
	}

	for dep in dep_args {
		args.push("--dep".into());
		args.push(dep);
	}

	if info.check_only {
		args.push("--check-only".into());
	}
	if !info.dolink {
		args.push("--no-link".into());
	}
	if info.execute {
		args.push("--exec".into());
	}
	if info.timings {
		args.push("--timings".into());
	}
	if info.usages {
		args.push("--usages".into());
	}
	for _ in 0..info.verbose {
		args.push("-v".into());
	}
	for stage in &info.dump {
		args.push("--dump".into());
		args.push(
			match stage {
				DumpStage::Ast => "ast",
				DumpStage::Scope => "scope",
				DumpStage::Hir => "hir",
				DumpStage::Export => "export",
				DumpStage::Mir => "mir",
				DumpStage::Lir => "lir",
				DumpStage::Target => "target",
			}
			.into(),
		);
	}

	exec::run_external("qw-compiler", exec::compiler_candidates(), &args)
}

fn arch_arg(arch: Arch) -> &'static str {
	match arch {
		Arch::CIRCT => "circt",
		Arch::SpirV32 => "spirv32",
		Arch::SpirV64 => "spirv64",
		Arch::HLSL => "hlsl",
		Arch::DXIL => "dxil",
		Arch::X86_64 => "x86_64",
		Arch::I686 => "i686",
		Arch::ARM => "arm",
		Arch::AArch64 => "aarch64",
		Arch::RiscV32 => "riscv32",
		Arch::RiscV64 => "riscv64",
	}
}
