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
};
use owo_colors::OwoColorize;
use qwc_arena::Files;
use qwc_diagnostic::Summary;
use qwc_target::Arch;

use crate::{
	BuildStartRoutine, BuildVariant, CodeModel, DumpStage, Error, OptLevel, RelocMode, exec,
	stamp::{Digest, Output, Stamp},
};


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
	/// Build the program that runs the tests of the package.
	pub test: bool,
}


/// Gives the directory with what was built.
pub fn build(info: BuildInfo) -> Result<PathBuf, Error> {
	let mut builder = Builder {
		info: &info,
		done: vec![],
		active: vec![],
		core: None,
	};
	let root = builder.build(info.path)?;
	Ok(builder.done.swap_remove(root).outdir)
}


struct Built {
	dir: PathBuf,
	/// The name in its `qw.conf`, which its symbols carry.
	name: String,
	outdir: PathBuf,
	/// All crates this one needs, each after its own.
	needs: Vec<usize>,
}


/// Builds a package after the packages it depends on, each once, and only those that changed.
struct Builder<'a> {
	info: &'a BuildInfo<'a>,
	done: Vec<Built>,
	active: Vec<PathBuf>,
	core: Option<u64>,
}

impl Builder<'_> {
	fn build(&mut self, path: &Path) -> Result<usize, Error> {
		let dir = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
		if let Some(idx) = self.done.iter().position(|it| it.dir == dir) {
			return Ok(idx);
		}
		if let Some(at) = self.active.iter().position(|it| *it == dir) {
			let round = self.active[at..].iter().chain([&dir]);
			let round: Vec<_> = round.map(|dir| dir.display().to_string()).collect();
			return Err(Error::New | format!("packages depend on each other: {}", round.join(" -> ")));
		}
		let root = self.active.is_empty();
		self.active.push(dir.clone());

		let mut far = Files::default();
		let conf = qwc_config::read_conf(&dir, &mut far)?;
		let direct = self.build_deps(path, &conf, &far)?;
		let mut needs: Vec<usize> = vec![];
		for &(_, idx) in &direct {
			for &need in self.done[idx].needs.iter().chain([&idx]) {
				if !needs.contains(&need) {
					needs.push(need);
				}
			}
		}
		for &idx in &needs {
			let twin = needs
				.iter()
				.find(|&&at| at > idx && self.done[at].name == self.done[idx].name);
			if let Some(&twin) = twin {
				let (one, two) = (&self.done[idx], &self.done[twin]);
				return Err(
					Error::New
						| format!(
							"two packages are named `{}`: {} and {}",
							one.name,
							one.dir.display(),
							two.dir.display()
						),
				);
			}
		}

		let mut outdir = dir.join("build");
		if let Some(target) = &self.info.target {
			outdir.push(target);
		}
		outdir.push(match self.info.variant {
			_ if root && self.info.test => "test",
			BuildVariant::Debug => "debug",
			BuildVariant::Release => "release",
			BuildVariant::RelWithDebInfo => "relwithdebinfo",
		});

		let this = Built {
			dir,
			name: conf.name.clone(),
			outdir,
			needs,
		};
		let args = self.args(&conf, &this, &direct, root);
		if root && self.info.check_only {
			let shown = self.shown_args(path, root);
			let args = [args, shown, vec!["--check-only".into()]].concat();
			exec::run_external("qw-compiler", exec::compiler_candidates(), &args)?;
		} else {
			self.compile(&this, path, args, root)?;
		}
		if root && self.info.execute {
			self.run(&this)?;
		}

		self.active.pop();
		self.done.push(this);
		Ok(self.done.len() - 1)
	}

	fn build_deps(
		&mut self,
		path: &Path,
		conf: &qwc_config::Config,
		far: &Files,
	) -> Result<Vec<(String, usize)>, Error> {
		if conf.deps.is_empty() {
			return Ok(vec![]);
		}
		let mut sum = Summary::new();
		let deps = qwc_deps::find_deps(&mut sum, path, &conf.deps);
		for msg in sum {
			eprintln!("{}", msg.display_human(far));
		}
		let deps = deps.ok_or_else(|| Error::New | "dependencies not resolved")?;

		deps
			.into_iter()
			.map(|(name, dir)| Ok((name, self.build(&dir)?)))
			.collect()
	}

	/// Compiles `this` unless what it was built from is still the same.
	fn compile(
		&mut self,
		this: &Built,
		path: &Path,
		args: Vec<String>,
		root: bool,
	) -> Result<(), Error> {
		let info = self.info;
		fs::create_dir_all(&this.outdir)?;
		// Held while the crate is built: another `qw` may want it too.
		let lock = fs::File::create(this.outdir.join(Stamp::LOCK));
		if let Ok(lock) = &lock {
			lock.lock()?;
		}

		let stamp = self.stamp(this, &args, root)?;
		let asked = root && (info.timings || info.usages || !info.dump.is_empty());
		let stale = stamp.stale(&this.outdir);
		if stale.is_none() && !asked {
			if info.verbose > 0 {
				self.say("Fresh", &this.name);
			}
			if let Ok(diag) = fs::read_to_string(this.outdir.join("out.diag")) {
				eprint!("{diag}");
			}
			return Ok(());
		}
		if info.verbose > 1
			&& let Some(why) = stale
		{
			self.say("Stale", &format!("{} ({why})", this.name));
		}

		let args = [args, self.shown_args(path, root)].concat();
		Stamp::forget(&this.outdir)?;
		exec::run_external("qw-compiler", exec::compiler_candidates(), &args)?;
		stamp.save(&this.outdir)?;
		Ok(())
	}

	fn say(&self, what: &str, text: &str) {
		eprintln!("{}{} {text}", what.green().bold(), ":".bright_black());
	}

	fn run(&self, this: &Built) -> Result<(), Error> {
		let exe = exec::program_in(&this.outdir);
		if !self.links(this, true) || !exe.is_file() {
			return Err(Error::New | "the package has no program to run");
		}
		if self.info.verbose > 0 {
			eprintln!("{}", "Running".green().bold());
		}
		let status = std::process::Command::new(&exe)
			.status()
			.map_err(|err| Error::New | format!("program: {err}"))?;
		if let Some(code) = status.code()
			&& code != 0
		{
			self.say("Exit Code", &code.to_string());
		}
		Ok(())
	}

	fn links(&self, this: &Built, root: bool) -> bool {
		let has_program = self.info.test || this.dir.join("src/main.qw").exists();
		root && self.info.dolink && has_program
	}

	fn stamp(&mut self, this: &Built, args: &[String], root: bool) -> Result<Stamp, Error> {
		let links = self.links(this, root);
		let mut stamp = Stamp::default();

		let compiler = exec::find_binary(exec::compiler_candidates());
		let version = compiler.as_deref().and_then(|path| Output::of(path).ok());
		stamp.input("the compiler", Digest::default().add(compiler).add(version));
		stamp.input("options", Digest::default().add(args));
		stamp.input(
			"the sources",
			Digest::default()
				.add(fs::read(this.dir.join("qw.conf")).ok())
				.tree(&this.dir.join("src"))?,
		);

		let core = match self.core {
			Some(core) => core,
			None => {
				let mut digest = Digest::default();
				if let Ok(dir) = qwc_deps::DefaultDep::find("core") {
					digest = digest.tree(&dir.join("src"))?;
				}
				*self.core.insert(digest.finish())
			}
		};
		stamp.input("`core`", Digest::default().add(core));

		for &idx in &this.needs {
			let dep = &self.done[idx];
			let mut digest = Digest::default().add(fs::read(dep.outdir.join("out.qwu")).ok());
			if links {
				digest = digest.add(fs::read(dep.outdir.join("out.o")).ok());
			}
			stamp.input(&format!("`{}`", dep.name), digest);
		}

		if links {
			let rtl = self.info.rtl.as_ref().map(PathBuf::from);
			let mut digest = Digest::default();
			for var in [
				"ANDROID_NDK_HOME",
				"ANDROID_NDK_ROOT",
				"ANDROID_HOME",
				"ANDROID_SDK_ROOT",
				"ANDROID_API",
			] {
				digest = digest.add(std::env::var_os(var));
			}
			if let Some(dir) = rtl.or_else(qwc_deps::DefaultDep::rtl) {
				digest = digest.add(&dir);
				if dir.is_dir() {
					digest = digest.listing(&dir)?;
				}
			}
			stamp.input("the runtime", digest);
		}
		Ok(stamp)
	}

	/// The arguments that decide what is built.
	fn args(
		&self,
		conf: &qwc_config::Config,
		this: &Built,
		direct: &[(String, usize)],
		root: bool,
	) -> Vec<String> {
		let info = self.info;
		let mut args: Vec<String> = vec![
			"--outdir".into(),
			this.outdir.to_string_lossy().into_owned(),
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

		if root && info.test {
			args.push("--test".into());
		}
		if self.links(this, root) {
			args.push("--start-routine".into());
			let routine = match info.start_routine {
				BuildStartRoutine::CRT => "crt",
				BuildStartRoutine::QRT => "qrt",
				BuildStartRoutine::CQRT => "cqrt",
			};
			args.push(routine.into());
			if let Some(rtl) = &info.rtl {
				args.push("--rtl".into());
				args.push(rtl.clone());
			}
		} else {
			args.push("--no-link".into());
		}

		let mut dep = |flag: &str, name: &str, idx: usize| {
			args.push(flag.into());
			args.push(format!("{name}={}", self.done[idx].outdir.display()));
		};
		for (name, idx) in direct {
			dep("--dep", name, *idx);
		}
		for &idx in &this.needs {
			if direct.iter().all(|(_, it)| *it != idx) {
				dep("--indirect-dep", &self.done[idx].name, idx);
			}
		}
		args
	}

	/// The arguments that only decide what is printed; `path` is how diagnostics name the files.
	fn shown_args(&self, path: &Path, root: bool) -> Vec<String> {
		let info = self.info;
		let mut args = vec!["--path".into(), path.to_string_lossy().into_owned()];
		if info.timings {
			args.push("--timings".into());
		}
		if info.usages {
			args.push("--usages".into());
		}
		for _ in 0..info.verbose {
			args.push("-v".into());
		}
		if !root {
			return args;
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
		args
	}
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
