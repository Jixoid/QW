// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::{
	env, fs,
	io::Write,
	path::{Path, PathBuf},
	time::{Duration, Instant},
};
use owo_colors::OwoColorize;
use qwc_diagnostic::Summary;
use qwc_arena::Files;
use qwc_ast as ast;
use qwc_cgen::{self as cgen, GenOptions, IBackend, ICodeGen, ILinkObj, IRun, LinkOptions};
use qwc_hir as hir;
use qwc_lir as lir;
use qwc_mir as mir;
use qwc_parse::Parse;
use qwc_hir_gen::HGen;
use qwc_intrinsic::CoreKrate;
use qwc_lir_gen::LGen;
use qwc_mir_gen::MirGen;
use qwc_borrow::BorrowChecker;
use qwc_resolve::{ExportMap, Imod, ImplFor, ScopeCollector, ScopeMap};
use qwc_string_interner::StrInterner;
use qwc_target::{Arch, DialectOption, Triple};
use qwc_unit::Unit;
use rustc_hash::FxHashMap;

use crate::{
	BuildStartRoutine, BuildVariant, CodeModel, DumpStage, Error, LinkMode, OptLevel, RelocMode,
};


#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum BuildKind {
	Exec,
	Lib,
}

#[derive(Clone, Debug)]
pub struct DepArtifact {
	pub name: String,
	pub path: PathBuf,
}

#[derive(Clone)]
pub struct CompileInfo<'a> {
	pub path: &'a Path,
	pub outdir: PathBuf,
	pub outfile: Option<PathBuf>,
	pub opt_level: OptLevel,
	pub variant: BuildVariant,
	pub dialect: DialectOption,
	pub start_routine: BuildStartRoutine,
	pub triple: Triple,
	pub rtl: Option<String>,
	pub reloc: RelocMode,
	pub mcmodel: CodeModel,
	pub link: LinkMode,
	pub verbose: u8,
	pub timings: bool,
	pub usages: bool,
	pub dump: Vec<DumpStage>,
	pub check_only: bool,
	pub execute: bool,
	pub dolink: bool,
	pub deps: Vec<DepArtifact>,
	pub krate_name: Option<String>,
}


pub fn build_ast_krate(
	fpath: &Path,
	far: &mut Files,
	krate_name: &str,
	cfg: &ast::CfgCtx,
) -> Result<(ast::Krate, StrInterner, BuildKind, Duration), Error> {
	let mut cre = ast::Krate::default();
	let mut sin = StrInterner::default();

	let main_cwd = env::current_dir()?;

	let (raw_entry, bldkind) = if fpath.is_file() {
		(fpath.to_path_buf(), BuildKind::Exec)
	} else {
		let path1 = fpath.join("src/main.qw");
		let path2 = fpath.join("src/lib.qw");

		match () {
			_ if path1.exists() => (path1, BuildKind::Exec),
			_ if path2.exists() => (path2, BuildKind::Lib),
			_ => {
				return Err(
					Error::New | format!("could not find entry file (`{:?}` or `{:?}`)", path1, path2),
				);
			}
		}
	};

	// Convert entry file path to be relative to main execution directory (main_cwd)
	let entry_file = if let Ok(abs) = raw_entry.canonicalize() {
		if let Ok(rel) = abs.strip_prefix(&main_cwd) {
			rel.to_path_buf()
		} else {
			raw_entry
		}
	} else if let Ok(rel) = raw_entry.strip_prefix(&main_cwd) {
		rel.to_path_buf()
	} else {
		raw_entry
	};

	let crate_sid = sin.sid(krate_name);
	let root_path = cre.push(ast::DefPath::Root(crate_sid));

	let now = Instant::now();
	let (root, sum) = {
		let (root, sum) = Parse::read_tree(&entry_file, root_path, &mut cre, &mut sin, far, cfg);

		let id = cre.push(root);

		(id, sum)
	};
	let time = now.elapsed();

	if !sum.is_empty() {
		for emsg in &sum {
			eprintln!("{}", emsg.display_human(far))
		}

		eprint!("{}", sum);

		if sum.sumerr() > 0 {
			return Err(Error::New | "");
		}
	}

	cre.set_root(root);

	Ok((cre, sin, bldkind, time))
}

pub fn build_ast_scope(
	ast_cre: &ast::Krate,
	sin: &mut StrInterner,
	far: &Files,
	imods: &[Imod<'_>],
) -> Result<(ScopeMap, Vec<ImplFor>, Duration), Error> {
	let now = Instant::now();
	let ret = ScopeCollector::collect(ast_cre, sin, imods);
	let time = now.elapsed();

	match ret {
		Ok((v1, v2)) => Ok((v1, v2, time)),
		Err(sum) => {
			for emsg in &sum {
				eprintln!("{}", emsg.display_human(far))
			}

			eprint!("{}", sum);

			Err(Error::New | "")
		}
	}
}

#[allow(clippy::too_many_arguments)]
pub fn build_hir_krate(
	ast_cre: &ast::Krate,
	sin: &StrInterner,
	far: &Files,
	ast_scp: &ScopeMap,
	implst: Vec<ImplFor>,
	imods: &[hir::CID],
	ideps: &mut hir::Deps,
	dialect: DialectOption,
) -> Result<(hir::CID, Duration), Error> {
	let now = Instant::now();
	let (cid, sum) = HGen::low(ast_cre, sin, far, ast_scp, implst, imods, ideps, dialect);
	let time = now.elapsed();

	if !sum.is_empty() {
		for emsg in &sum {
			eprintln!("{}", emsg.display_human(far))
		}

		eprintln!("{}", sum);

		if sum.sumerr() > 0 {
			return Err(Error::New | "");
		}
	}

	cid.map(|cid| (cid, time)).ok_or(Error::New | "unknown")
}

pub fn build_hir_export(
	hir_cre: &hir::Krate,
	deps: &hir::Deps,
	sin: &StrInterner,
	far: &Files,
) -> Result<(ExportMap, Duration), Error> {
	let now = Instant::now();
	let ret = ExportMap::visit(hir_cre, deps, sin);
	let time = now.elapsed();

	match ret {
		Ok(v) => Ok((v, time)),
		Err(sum) => {
			for emsg in &sum {
				eprintln!("{}", emsg.display_human(far))
			}

			eprint!("{}", sum);

			Err(Error::New | "")
		}
	}
}

pub fn build_mir_krate(
	hir_cre: &hir::Krate,
	deps: &hir::Deps,
	sin: &StrInterner,
	far: &Files,
) -> Result<(mir::Krate, Duration), Error> {
	let now = Instant::now();
	let (mut mir_cre, ty_info) = MirGen::lower(hir_cre, deps, sin);
	let mut sum = Summary::default();
	BorrowChecker::check(hir_cre, deps, &mut mir_cre, &ty_info, sin, &mut sum);
	let time = now.elapsed();

	if !sum.is_empty() {
		for emsg in &sum {
			eprintln!("{}", emsg.display_human(far))
		}

		eprint!("{}", sum);

		if sum.sumerr() > 0 {
			return Err(Error::New | "");
		}
	}

	Ok((mir_cre, time))
}

#[allow(clippy::too_many_arguments)]
pub fn build_lir_krate(
	hir_cre: &hir::Krate,
	deps: &hir::Deps,
	mir_cre: Option<&mir::Krate>,
	sin: &StrInterner,
	far: &Files,
	layinfo: &lir::LayoutInfo,
	expmaps: &[ExportMap],
	dialect: DialectOption,
) -> Result<(lir::Krate, Duration), Error> {
	let now = Instant::now();
	let (lir_cre, sum) = LGen::low(hir_cre, deps, mir_cre, sin, layinfo, expmaps, dialect);
	let time = now.elapsed();

	if !sum.is_empty() {
		for emsg in &sum {
			eprintln!("{}", emsg.display_human(far))
		}

		eprint!("{}", sum);

		if sum.sumerr() > 0 {
			return Err(Error::New | "");
		}
	}

	Ok((lir_cre.unwrap(), time))
}

#[allow(clippy::too_many_arguments)]
pub fn build_cgen(
	info: &CompileInfo,
	backend: &dyn ICodeGen,
	lir_cre: &lir::Krate,
	sin: &StrInterner,
	outdir: &Path,
	emit_ir: bool,
	function_sections: bool,
	dll_export: bool,
) -> Result<(Vec<u8>, Option<String>, Duration), Error> {
	let now = Instant::now();

	let options = GenOptions {
		triple: Some(info.triple.llvm_triple()),
		emit_ir,
		function_sections,
		dll_export,
		opt_level: match info.opt_level {
			OptLevel::O0 => cgen::Optimization::None,
			OptLevel::O1 => cgen::Optimization::Less,
			OptLevel::O2 => cgen::Optimization::Default,
			OptLevel::O3 => cgen::Optimization::Aggressive,
		},
		code_model: Some(match info.mcmodel {
			CodeModel::Small => cgen::CodeModel::Small,
			CodeModel::Medium => cgen::CodeModel::Medium,
			CodeModel::Large => cgen::CodeModel::Large,
			CodeModel::Kernel => cgen::CodeModel::Kernel,
		}),
		reloc_mode: Some(match info.reloc {
			RelocMode::PIC => cgen::RelocMode::PIC,
			RelocMode::Static => cgen::RelocMode::Static,
		}),
	};

	let out = backend
		.generate(lir_cre, sin, outdir, &options)
		.map_err(Error::Str)?;

	let time = now.elapsed();

	Ok((out.binary, out.text_ir, time))
}

pub fn build_run(
	info: &CompileInfo,
	backend: &dyn IRun,
	target: &Path,
	args: &[&str],
) -> Result<(), Error> {
	if info.verbose > 0 {
		eprintln!("{}", "Running".green().bold());
	}

	let exitcode = backend.run(target, args)?;

	if exitcode != 0 {
		eprintln!(
			"{}{} {}",
			"Exit Code".green().bold(),
			":".bright_black(),
			exitcode
		);
	}

	Ok(())
}

pub fn build_link(
	info: &CompileInfo,
	backend: &dyn ILinkObj,
	outdir: &Path,
	bld_kind: BuildKind,
	extra: &[PathBuf],
) -> Result<(), Error> {
	if info.triple.0.is_circt() || info.triple.0.is_gpu() {
		if let Some(custom) = &info.outfile {
			let artifact_name = if info.triple.0.is_spirv() {
				"out.spv"
			} else if info.triple.0.is_hlsl() {
				if outdir.join("out.dxil").exists() {
					"out.dxil"
				} else {
					"out.hlsl"
				}
			} else {
				"out.mlir"
			};
			let src = outdir.join(artifact_name);
			if src.exists() {
				if let Some(parent) = custom.parent()
					&& !parent.as_os_str().is_empty()
					&& !parent.exists()
				{
					fs::create_dir_all(parent)?;
				}
				fs::copy(&src, custom)?;
			}
		}
		return Ok(());
	}

	if info.verbose > 0 {
		eprintln!("{}", "Linking".green().bold());
	}

	fn get_rtl(rtl: &Option<String>, triple: &str) -> Result<String, Error> {
		let resolve_base = |base: &Path| -> String {
			let normalize = |p: &Path| -> String {
				let s = p.to_string_lossy();
				s.strip_prefix(r"\\?\").unwrap_or(&s).to_owned()
			};
			let short = triple.replace("-unknown-", "-");
			let cand = base.join(&short);
			if cand.exists() {
				return normalize(&cand);
			}
			let cand_full = base.join(triple);
			if cand_full.exists() {
				return normalize(&cand_full);
			}
			normalize(base)
		};

		match rtl {
			Some(s) => Ok(resolve_base(Path::new(s))),
			None => {
				if let Ok(env_rtl) = std::env::var("QW_RTL")
					&& !env_rtl.is_empty()
				{
					let p = Path::new(&env_rtl);
					if p.exists() {
						return Ok(resolve_base(p));
					}
				}
				let sys_path = Path::new("/usr/lib/qwc/rtl");
				if sys_path.exists() {
					return Ok(resolve_base(sys_path));
				}
				if let Some(rtl) = qwc_deps::DefaultDep::beside_exe("rtl") {
					return Ok(resolve_base(&rtl));
				}
				Err(Error::New | "rtl sources not found")
			}
		}
	}

	fn find_android_ndk_lib_dirs(triple: Triple) -> Result<Vec<PathBuf>, Error> {
		let ndk_triple = triple.ndk_triple().ok_or_else(|| {
			Error::New
				| format!(
					"unsupported Android architecture: {}",
					triple.0.as_cfg_str()
				)
		})?;

		let ndk_root = env::var("ANDROID_NDK_HOME")
			.ok()
			.filter(|s| !s.is_empty())
			.or_else(|| env::var("ANDROID_NDK_ROOT").ok().filter(|s| !s.is_empty()))
			.map(PathBuf::from)
			.or_else(|| {
				let sdk = env::var("ANDROID_HOME")
					.ok()
					.filter(|s| !s.is_empty())
					.or_else(|| env::var("ANDROID_SDK_ROOT").ok().filter(|s| !s.is_empty()))?;
				let ndk_dir = Path::new(&sdk).join("ndk");
				let mut versions: Vec<PathBuf> = fs::read_dir(&ndk_dir)
					.ok()?
					.filter_map(|e| e.ok().map(|e| e.path()))
					.filter(|p| p.is_dir())
					.collect();
				versions.sort();
				versions.pop()
			})
			.ok_or_else(|| {
				Error::New
					| "Android NDK not found: set ANDROID_NDK_HOME (or ANDROID_HOME), or link with `--start-routine qrt --reloc static`"
			})?;

		let prebuilt_base = ndk_root.join("toolchains/llvm/prebuilt");
		let prebuilt = if prebuilt_base.join("linux-x86_64").is_dir() {
			prebuilt_base.join("linux-x86_64")
		} else {
			fs::read_dir(&prebuilt_base)
				.ok()
				.and_then(|mut it| {
					it.find_map(|e| {
						let p = e.ok()?.path();
						p.is_dir().then_some(p)
					})
				})
				.ok_or_else(|| {
					Error::New
						| format!(
							"Android NDK prebuilt toolchain not found in {}",
							prebuilt_base.display()
						)
				})?
		};

		let triple_lib_dir = prebuilt.join("sysroot/usr/lib").join(ndk_triple);
		if !triple_lib_dir.is_dir() {
			return Err(
				Error::New
					| format!(
						"Android NDK sysroot lib dir not found: {}",
						triple_lib_dir.display()
					),
			);
		}

		let api = env::var("ANDROID_API")
			.ok()
			.filter(|s| !s.is_empty())
			.unwrap_or_else(|| "30".to_string());
		let api_lib_dir = triple_lib_dir.join(&api);

		let mut dirs = Vec::new();
		if api_lib_dir.is_dir() {
			dirs.push(api_lib_dir);
		}
		dirs.push(triple_lib_dir);
		Ok(dirs)
	}

	let mut deps = vec![];
	let mut owned_args: Vec<String> = vec![];

	let needs_libc = info.link == LinkMode::Exec
		&& bld_kind == BuildKind::Exec
		&& matches!(
			info.start_routine,
			BuildStartRoutine::CQRT | BuildStartRoutine::CRT
		);

	let windows = info.triple.is_windows();
	let rtl_dir = || get_rtl(&info.rtl, &info.triple.rtl_triple());

	if windows {
		owned_args.push(format!("-L{}/obj", rtl_dir()?));
	} else if info.triple.is_android() {
		owned_args.push("-z".to_string());
		owned_args.push("max-page-size=16384".to_string());
		owned_args.push("-z".to_string());
		owned_args.push("common-page-size=16384".to_string());
		if needs_libc {
			for dir in find_android_ndk_lib_dirs(info.triple)? {
				owned_args.push(format!("-L{}", dir.display()));
			}
		}
	} else {
		let multiarch = format!("/usr/lib/{}", info.triple.rtl_triple());
		if Path::new(&multiarch).is_dir() {
			owned_args.push(format!("-L{multiarch}"));
		}
		if Path::new("/usr/lib64").is_dir() {
			owned_args.push("-L/usr/lib64".to_string());
		}
		owned_args.push("-L/usr/lib".to_string());
	}

	let libc = if windows { "-lmsvcrt" } else { "-lc" };

	let src = if info.link == LinkMode::Exec && bld_kind == BuildKind::Exec {
		let rt = match info.start_routine {
			BuildStartRoutine::CQRT => {
				owned_args.push(libc.to_string());
				"cqrt"
			}
			BuildStartRoutine::CRT => {
				owned_args.push(libc.to_string());
				"crt"
			}
			BuildStartRoutine::QRT => "qrt",
		};
		if windows {
			owned_args.push("-lkernel32".to_string());
			owned_args.push("-e".to_string());
			owned_args.push(
				if rt == "crt" {
					"main"
				} else {
					"mainCRTStartup"
				}
				.to_string(),
			);
		}

		Some(format!("{}/obj/{}.o", rtl_dir()?, rt))
	} else if info.link == LinkMode::Shared && windows {
		owned_args.push("-lkernel32".to_string());
		Some(format!("{}/obj/dllmain.o", rtl_dir()?))
	} else {
		None
	};

	if let Some(str) = &src {
		owned_args.push(str.clone());
	}
	// What the processor cannot do itself, such as 128-bit division.
	if let Ok(rtl) = rtl_dir() {
		let builtins = format!("{rtl}/obj/libclang_rt.builtins.a");
		if Path::new(&builtins).is_file() {
			owned_args.push(builtins);
		}
	}
	if !extra.is_empty() {
		owned_args.push("--gc-sections".to_string());
	}

	let args: Vec<&str> = owned_args.iter().map(|s| s.as_str()).collect();

	for dep in &info.deps {
		deps.push(dep.path.clone());
	}
	deps.extend(extra.iter().cloned());

	let deps: Vec<&Path> = deps.iter().map(|it| it.as_path()).collect();

	let link_target = match info.link {
		LinkMode::Shared => cgen::LinkTarget::Shared,
		LinkMode::Exec => cgen::LinkTarget::Exec,
	};

	let options = LinkOptions {
		target: Some(link_target),
		triple: Some(info.triple.llvm_triple()),
		flavor: if windows {
			cgen::LinkFlavor::MinGW
		} else {
			cgen::LinkFlavor::Elf
		},
		dynamic_linker: info.triple.dynamic_linker().map(String::from),
		is_dynamic: matches!(info.reloc, RelocMode::PIC),
		lto: false,
		strip: matches!(info.variant, BuildVariant::Release),
		reloc_mode: Some(match info.reloc {
			RelocMode::PIC => cgen::RelocMode::PIC,
			RelocMode::Static => cgen::RelocMode::Static,
		}),
		code_model: Some(match info.mcmodel {
			CodeModel::Kernel => cgen::CodeModel::Kernel,
			CodeModel::Small => cgen::CodeModel::Small,
			CodeModel::Medium => cgen::CodeModel::Medium,
			CodeModel::Large => cgen::CodeModel::Large,
		}),
		output: info.outfile.clone(),
	};

	let out = backend.link(
		outdir.canonicalize().unwrap().as_path(),
		outdir.canonicalize().unwrap().as_path(),
		&deps,
		&args,
		&options,
	);

	if let Err(err) = out {
		eprintln!(
			"{}{} {}",
			"Linker Error".green().bold(),
			":".bright_black(),
			err
		);
		return Err(Error::New | err);
	}

	Ok(())
}


pub fn compile(info: CompileInfo) -> Result<(), Error> {
	if let Some(outfile) = &info.outfile {
		validate_outfile(outfile, info.link, info.triple)?;
	}

	let crate_name = if let Some(name) = &info.krate_name {
		name.to_string()
	} else if info.path.is_file() {
		info
			.path
			.file_stem()
			.and_then(|s| s.to_str())
			.unwrap_or("main")
			.to_string()
	} else {
		info
			.path
			.file_name()
			.and_then(|s| s.to_str())
			.unwrap_or("main")
			.to_string()
	};


	if info.verbose > 0 {
		eprintln!(
			"{}{} {}",
			"Compiling".green().bold(),
			":".bright_black(),
			crate_name
		);
	}


	// Layout

	let lir_layinfo = lir::LayoutInfo {
		fun: 0,
		ptr: {
			let mut map = FxHashMap::default();
			map.insert(0, qwc_lir::Layout::new_sst(8, 8));
			if info.triple.0.is_gpu() {
				// Only `PhysicalStorageBuffer` pointers have a size in memory. Logical pointers can
				// never be stored, so their nominal layout is never observed.
				let bytes = u64::from(info.triple.0.pointer_bits() / 8);
				for space in qwc_target::GpuAddrSpace::ALL {
					map.insert(
						space.as_u16(),
						qwc_lir::Layout::new_sst(bytes, bytes as u32),
					);
				}
			}
			map
		},
		int: {
			let mut map = FxHashMap::default();
			map.insert(128, qwc_lir::Layout::new_sst(16, 16));
			map.insert(64, qwc_lir::Layout::new_sst(8, 8));
			map.insert(32, qwc_lir::Layout::new_sst(4, 4));
			map.insert(16, qwc_lir::Layout::new_sst(2, 2));
			map.insert(8, qwc_lir::Layout::new_sst(1, 1));
			map
		},
		float: {
			let mut map = FxHashMap::default();
			map.insert(lir::FloatKind::F128, qwc_lir::Layout::new_sst(16, 16));
			map.insert(lir::FloatKind::F64, qwc_lir::Layout::new_sst(8, 8));
			map.insert(lir::FloatKind::F32, qwc_lir::Layout::new_sst(4, 4));
			map.insert(lir::FloatKind::F16, qwc_lir::Layout::new_sst(2, 2));
			map.insert(lir::FloatKind::BF16, qwc_lir::Layout::new_sst(2, 2));
			map
		},
		nint: Some(64),
	};


	let outdir = &info.outdir;
	if !outdir.exists() {
		fs::create_dir_all(outdir)?;
	}

	let mut far = Files::default();

	// PASS 1 (parse)
	if info.verbose > 1 {
		eprintln!("{}", "PASS 1 (parse)".red().bold())
	}
	let cfg = ast::CfgCtx::new(info.triple);
	let (ast_cre, mut sin, bld_kind, time_pass1_parse) =
		build_ast_krate(info.path, &mut far, &crate_name, &cfg)?;
	if info.dump.contains(&DumpStage::Ast) {
		eprintln!(
			"{}",
			ast::Dump {
				cre: &ast_cre,
				sin: &sin,
				far: &far
			}
		)
	}

	// Core setup
	let mut deps = hir::Deps::default();
	let core =
		CoreKrate::build(&mut deps, &mut sin, &mut far, &cfg, info.dialect).map_err(|sum| {
			for emsg in &sum {
				eprintln!("{}", emsg.display_human(&far))
			}
			eprint!("{}", sum);
			Error::New | "could not build `core`"
		})?;
	let core_cid = core.cid;
	let core_exp = core.exp;
	let core_name = sin.sid_core();

	// Load external dependency units (.qwu)
	let mut dep_exps = Vec::with_capacity(info.deps.len());
	let mut imod_cids = Vec::with_capacity(1 + info.deps.len());
	imod_cids.push(core_cid);

	for dep in &info.deps {
		let mut file = fs::File::open(dep.path.join("out.qwu")).map_err(|e| {
			Error::New
				| format!(
					"cannot open dependency '{}' at {:?}: {}",
					dep.name,
					dep.path.join("out.qwu"),
					e
				)
		})?;
		let target_cid = deps.get_next_id();
		let (dep_hir, dep_exp) = Unit::deserialize_with_cid(&mut file, &mut sin, Some(target_cid))
			.map_err(|e| {
				Error::New
					| format!(
						"cannot deserialize dependency '{}' at {:?}: {}",
						dep.name,
						dep.path.join("out.qwu"),
						e
					)
			})?;
		let dep_cid = deps.add(dep_hir);
		imod_cids.push(dep_cid);
		dep_exps.push(dep_exp);
	}

	let mut all_exps = Vec::with_capacity(1 + info.deps.len());
	all_exps.push(core_exp);
	all_exps.extend(dep_exps);

	let mut imods = Vec::with_capacity(all_exps.len());
	imods.push(Imod::new(core_name, &all_exps[0]));
	for (dep, exp) in info.deps.iter().zip(all_exps[1..].iter()) {
		let name_sid = sin.sid(&dep.name);
		imods.push(Imod::new(name_sid, exp));
	}

	// PASS 1 (scope)
	if info.verbose > 1 {
		eprintln!("{}", "PASS 1 (scope)".red().bold())
	}
	let (scp, implst, time_pass1_scope) = build_ast_scope(&ast_cre, &mut sin, &far, &imods)?;
	if info.dump.contains(&DumpStage::Scope) {
		eprintln!(
			"{}",
			qwc_resolve::dump_scp::Dump {
				scp: &scp,
				sin: &sin,
				root: ast_cre.root().unwrap().to_any()
			}
		)
	}

	// PASS 2 (hgen)
	if info.verbose > 1 {
		eprintln!("{}", "PASS 2 (hgen)".red().bold())
	}
	let (hir_cid, time_pass2_hgen) = build_hir_krate(
		&ast_cre,
		&sin,
		&far,
		&scp,
		implst,
		&imod_cids,
		&mut deps,
		info.dialect,
	)?;
	let hir_cre = deps.get(hir_cid);
	if info.dump.contains(&DumpStage::Hir) {
		eprintln!(
			"{}",
			hir::Dump {
				cre: hir_cre,
				deps: &deps,
				sin: &sin
			}
		)
	}

	// PASS 3 (mgen)
	if info.verbose > 1 {
		eprintln!("{}", "PASS 3 (mgen)".red().bold())
	}
	let (mir_cre, time_pass3_mgen) = build_mir_krate(hir_cre, &deps, &sin, &far)?;
	if info.dump.contains(&DumpStage::Mir) {
		eprint!(
			"{}",
			mir::Dump {
				cre: &mir_cre,
				sin: &sin,
			}
		)
	}

	if info.check_only {
		return Ok(());
	}

	// DROP scp
	drop(scp);

	// PASS 2 (export)
	if info.verbose > 1 {
		eprintln!("{}", "PASS 2 (export)".red().bold())
	}
	let (exp, time_pass2_export) = build_hir_export(hir_cre, &deps, &sin, &far)?;
	if info.dump.contains(&DumpStage::Export) {
		eprintln!(
			"{}",
			qwc_resolve::dump_exp::Dump {
				exp: &exp,
				cre: hir_cre,
				deps: Some(&deps),
				sin: &sin,
				root: hir_cre.root().unwrap().to_any()
			}
		)
	}

	// QWU save
	let mut qwu = fs::File::create(outdir.join("out.qwu"))?;
	Unit::serialize(&mut qwu, hir_cre, &exp, &sin)?;
	qwu.flush()?;

	// PASS 4 (lgen)
	if info.verbose > 1 {
		eprintln!("{}", "PASS 4 (lgen)".red().bold())
	}
	let (lir_cre, time_pass4_lgen) = build_lir_krate(
		hir_cre,
		&deps,
		Some(&mir_cre),
		&sin,
		&far,
		&lir_layinfo,
		&all_exps,
		info.dialect,
	)?;
	if info.dump.contains(&DumpStage::Lir) {
		eprint!(
			"{}",
			lir::Dump {
				cre: &lir_cre,
				sin: &sin
			}
		)
	}

	// Choose Backend
	let backend: Box<dyn IBackend> = match info.triple.0 {
		Arch::X86_64 | Arch::I686 | Arch::ARM | Arch::AArch64 | Arch::RiscV32 | Arch::RiscV64 => {
			Box::new(qwc_cgen_llvm::Gen)
		}

		Arch::SpirV32 | Arch::SpirV64 => Box::new(qwc_cgen_spirv::Gen),

		Arch::HLSL | Arch::DXIL => Box::new(qwc_cgen_hlsl::Gen),

		Arch::CIRCT => Box::new(qwc_cgen_circt::Gen),
	};


	// PASS 5 (cgen)
	if info.verbose > 1 {
		eprintln!("{}", "PASS 5 (cgen)".red().bold())
	}
	let (_out, target_ir, time_pass5_cgen) = build_cgen(
		&info,
		backend.code_gen().as_ref(),
		&lir_cre,
		&sin,
		outdir,
		info.dump.contains(&DumpStage::Target),
		false,
		info.link == LinkMode::Shared && info.triple.is_windows(),
	)?;

	if info.dump.contains(&DumpStage::Target) {
		eprintln!("{}", target_ir.unwrap());
	}

	let mut extra = vec![];
	let should_link = info.dolink && (bld_kind == BuildKind::Exec || info.link == LinkMode::Shared);
	if should_link && !info.triple.0.is_gpu() && !info.triple.0.is_circt() {
		let core_dir = outdir.join("core");
		fs::create_dir_all(&core_dir)?;
		let (core_mir, _) = build_mir_krate(deps.get(core_cid), &deps, &sin, &far)?;
		let (core_lir, _) = build_lir_krate(
			deps.get(core_cid),
			&deps,
			Some(&core_mir),
			&sin,
			&far,
			&lir_layinfo,
			&[],
			info.dialect,
		)?;
		build_cgen(
			&info,
			backend.code_gen().as_ref(),
			&core_lir,
			&sin,
			&core_dir,
			false,
			true,
			false,
		)?;
		extra.push(core_dir);
	}

	if should_link {
		build_link(&info, backend.link_obj().as_ref(), outdir, bld_kind, &extra)?;
	}

	if info.verbose > 0 {
		eprintln!(
			"{}{} {}",
			"Compiled".green().bold(),
			":".bright_black(),
			crate_name
		);
	}

	if info.execute {
		if info.link == LinkMode::Shared {
			eprintln!(
				"{}{} cannot execute a shared library; --exec is ignored",
				"warning".yellow().bold(),
				":".bright_black()
			);
		} else if let Some(link) = backend.run() {
			let run_target = if let Some(outfile) = &info.outfile {
				outfile.as_path()
			} else {
				outdir
			};
			build_run(&info, link.as_ref(), run_target, &[])?;
		} else {
			return Err(Error::New | "this target not have a run feature".to_string());
		}
	}

	// Timings
	if info.timings {
		let pass1 = time_pass1_parse + time_pass1_scope;
		let pass2 = time_pass2_hgen + time_pass2_export;
		let pass3 = time_pass3_mgen;
		let pass4 = time_pass4_lgen;
		let pass5 = time_pass5_cgen;

		eprintln!(
			"{}{} {:?}",
			"timings".yellow().bold(),
			":".bright_black(),
			(pass1 + pass2 + pass3 + pass4 + pass5)
		);

		if info.verbose > 1 {
			eprintln!("  {}{} {:?}", "pass 1".yellow(), ":".bright_black(), pass1);
			if info.verbose > 2 {
				eprintln!(
					"    {}{} {:?}",
					"parse".cyan(),
					":".bright_black(),
					time_pass1_parse
				);
				eprintln!(
					"    {}{} {:?}",
					"scope".cyan(),
					":".bright_black(),
					time_pass1_scope
				);
			}

			eprintln!("  {}{} {:?}", "pass 2".yellow(), ":".bright_black(), pass2);
			if info.verbose > 2 {
				eprintln!(
					"    {}{} {:?}",
					"hgen".cyan(),
					":".bright_black(),
					time_pass2_hgen
				);
				eprintln!(
					"    {}{} {:?}",
					"export".cyan(),
					":".bright_black(),
					time_pass2_export
				);
			}

			eprintln!("  {}{} {:?}", "pass 3".yellow(), ":".bright_black(), pass3);
			if info.verbose > 2 {
				eprintln!(
					"    {}{} {:?}",
					"mgen".cyan(),
					":".bright_black(),
					time_pass3_mgen
				);
			}

			eprintln!("  {}{} {:?}", "pass 4".yellow(), ":".bright_black(), pass4);
			if info.verbose > 2 {
				eprintln!(
					"    {}{} {:?}",
					"lgen".cyan(),
					":".bright_black(),
					time_pass4_lgen
				);
			}

			eprintln!("  {}{} {:?}", "pass 5".yellow(), ":".bright_black(), pass5);
			if info.verbose > 2 {
				eprintln!(
					"    {}{} {:?}",
					"cgen".cyan(),
					":".bright_black(),
					time_pass5_cgen
				);
			}

			eprintln!()
		}
	}

	// Usages
	if info.usages {
		let (ast_used, ast_alloc) = (ast_cre.size_all_used(), ast_cre.size_all_alloc());
		let (hir_used, hir_alloc) = (hir_cre.size_all_used(), hir_cre.size_all_alloc());
		let (lir_used, lir_alloc) = (lir_cre.size_all_used(), lir_cre.size_all_alloc());

		eprintln!(
			"{}: {} {} {}",
			"usages".yellow().bold(),
			humanize_size(ast_used + hir_used + lir_used),
			"/".bright_black(),
			humanize_size(ast_alloc + hir_alloc + lir_alloc)
		);

		if info.verbose > 1 {
			eprintln!(
				"  {}: {} {} {}",
				"ast".yellow(),
				humanize_size(ast_used),
				"/".bright_black(),
				humanize_size(ast_alloc)
			);
			if info.verbose > 2 {
				eprintln!(
					"    {}: {}",
					"type".cyan(),
					humanize_size(ast_cre.size_used::<ast::Type>())
				);
				eprintln!(
					"    {}: {}",
					"expr".cyan(),
					humanize_size(ast_cre.size_used::<ast::Expr>())
				);
				eprintln!(
					"    {}: {}",
					"item".cyan(),
					humanize_size(ast_cre.size_used::<ast::Item>())
				);
				eprintln!(
					"    {}: {}",
					"patt".cyan(),
					humanize_size(ast_cre.size_used::<ast::Patt>())
				);
				eprintln!(
					"    {}: {}",
					"field".cyan(),
					humanize_size(ast_cre.size_used::<ast::Field>())
				);
				eprintln!(
					"    {}: {}",
					"thing".cyan(),
					humanize_size(ast_cre.size_used::<ast::Thing>())
				);
				eprintln!(
					"    {}: {}",
					"extra".cyan(),
					humanize_size(ast_cre.size_used::<ast::AnyId>())
				);
			}

			eprintln!(
				"  {}: {} {} {}",
				"hir".yellow(),
				humanize_size(hir_used),
				"/".bright_black(),
				humanize_size(hir_alloc)
			);
			if info.verbose > 2 {
				eprintln!(
					"    {}: {}",
					"type".cyan(),
					humanize_size(hir_cre.size_used::<hir::Type>())
				);
				eprintln!(
					"    {}: {}",
					"expr".cyan(),
					humanize_size(hir_cre.size_used::<hir::Expr>())
				);
				eprintln!(
					"    {}: {}",
					"item".cyan(),
					humanize_size(hir_cre.size_used::<hir::Item>())
				);
				eprintln!(
					"    {}: {}",
					"thing".cyan(),
					humanize_size(hir_cre.size_used::<hir::Thing>())
				);
				eprintln!(
					"    {}: {}",
					"dpath".cyan(),
					humanize_size(hir_cre.size_used::<hir::DefPath>())
				);
				eprintln!(
					"    {}: {}",
					"extra".cyan(),
					humanize_size(hir_cre.size_used::<hir::AnyId>())
				);
			}

			eprintln!(
				"  {}: {} {} {}",
				"lir".yellow(),
				humanize_size(lir_used),
				"/".bright_black(),
				humanize_size(lir_alloc)
			);
			if info.verbose > 2 {
				eprintln!(
					"    {}: {}",
					"type".cyan(),
					humanize_size(lir_cre.size_used::<lir::Type>())
				);
				eprintln!(
					"    {}: {}",
					"symb".cyan(),
					humanize_size(lir_cre.size_used::<lir::Symbol>())
				);
				eprintln!(
					"    {}: {}",
					"blok".cyan(),
					humanize_size(lir_cre.size_used::<lir::Block>())
				);
				eprintln!(
					"    {}: {}",
					"inst".cyan(),
					humanize_size(lir_cre.size_used::<lir::Inst>())
				);
				eprintln!(
					"    {}: {}",
					"value".cyan(),
					humanize_size(lir_cre.size_used::<lir::Value>())
				);
				eprintln!(
					"    {}: {}",
					"extra".cyan(),
					humanize_size(lir_cre.size_used::<lir::AnyId>())
				);
			}

			eprintln!()
		}
	}

	Ok(())
}

fn humanize_size(size: usize) -> String {
	let (val, set) = 'a: {
		let mut i = 0;
		let mut size = size as f64;

		loop {
			if size > 1024.0 && i < 5 {
				size /= 1024.0;
				i += 1;
			} else {
				break 'a (size, i);
			}
		}
	};

	let letter = match set {
		0 => "b",
		1 => "kb",
		2 => "mb",
		3 => "gb",
		4 => "tb",
		_ => "pb",
	};

	format!("{:.2}{}", val, letter)
}

pub fn validate_outfile(outfile: &Path, link: LinkMode, triple: Triple) -> Result<(), Error> {
	let file_name = outfile.file_name().and_then(|s| s.to_str()).unwrap_or("");
	let ext = outfile.extension().and_then(|s| s.to_str());
	let is_so = ext == Some("so") || file_name.contains(".so.");

	match link {
		LinkMode::Shared => {
			let want = triple.shared_lib_ext();
			let ok = if want == "so" {
				is_so
			} else {
				ext == Some(want)
			};
			if !ok {
				return Err(
					Error::New
						| format!(
							"shared library output file must have a '.{want}' extension: '{}'",
							outfile.display()
						),
				);
			}
		}
		LinkMode::Exec => {
			if let Some(lib_ext) = ext
				.filter(|e| matches!(*e, "dll" | "dylib"))
				.or(is_so.then_some("so"))
			{
				return Err(
					Error::New
						| format!(
							"output file '{}' has a '.{lib_ext}' extension, but --link exec was specified (did you mean '--link shared'?)",
							outfile.display()
						),
				);
			}

			if let Some(e) = ext {
				if e.chars().all(|c| c.is_ascii_digit()) {
					return Ok(());
				}

				match e {
					"qw" | "qwu" => {
						return Err(
							Error::New
								| format!(
									"cannot use QW source/unit file extension '.{}' for executable output: '{}'",
									e,
									outfile.display()
								),
						);
					}
					"o" | "obj" | "a" | "lib" | "ll" | "bc" | "s" | "asm" | "c" | "h" | "cpp" | "hpp" => {
						return Err(
							Error::New
								| format!(
									"invalid output file extension '.{}' for executable: '{}'",
									e,
									outfile.display()
								),
						);
					}
					"elf" | "bin" | "exe" | "out" | "run" | "spv" | "hlsl" | "dxil" | "mlir" => {}
					_ => {
						return Err(
							Error::New
								| format!(
									"invalid output file extension '.{}' for executable '{}'; expected no extension or one of: .elf, .bin, .exe, .out, .run, .spv, .hlsl, .dxil, .mlir",
									e,
									outfile.display()
								),
						);
					}
				}
			}
		}
	}

	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::path::Path;

	fn linux() -> Triple {
		Triple::parse("x86_64-linux-gnu").unwrap()
	}

	fn windows() -> Triple {
		Triple::parse("x86_64-windows-gnu").unwrap()
	}

	#[test]
	fn test_validate_outfile_shared() {
		assert!(validate_outfile(Path::new("libtest.so"), LinkMode::Shared, linux()).is_ok());
		assert!(validate_outfile(Path::new("libtest.so.1"), LinkMode::Shared, linux()).is_ok());
		assert!(validate_outfile(Path::new("path/to/libtest.so"), LinkMode::Shared, linux()).is_ok());

		assert!(validate_outfile(Path::new("libtest"), LinkMode::Shared, linux()).is_err());
		assert!(validate_outfile(Path::new("libtest.a"), LinkMode::Shared, linux()).is_err());
		assert!(validate_outfile(Path::new("libtest.dll"), LinkMode::Shared, linux()).is_err());

		assert!(validate_outfile(Path::new("test.dll"), LinkMode::Shared, windows()).is_ok());
		assert!(validate_outfile(Path::new("path/to/test.dll"), LinkMode::Shared, windows()).is_ok());
		assert!(validate_outfile(Path::new("libtest.so"), LinkMode::Shared, windows()).is_err());
		assert!(validate_outfile(Path::new("test"), LinkMode::Shared, windows()).is_err());
		assert!(validate_outfile(Path::new("libtest.qw"), LinkMode::Shared, linux()).is_err());
	}

	#[test]
	fn test_validate_outfile_exec() {
		assert!(validate_outfile(Path::new("myapp"), LinkMode::Exec, linux()).is_ok());
		assert!(validate_outfile(Path::new("path/to/myapp"), LinkMode::Exec, linux()).is_ok());
		assert!(validate_outfile(Path::new("myapp.elf"), LinkMode::Exec, linux()).is_ok());
		assert!(validate_outfile(Path::new("myapp.bin"), LinkMode::Exec, linux()).is_ok());
		assert!(validate_outfile(Path::new("myapp.exe"), LinkMode::Exec, linux()).is_ok());
		assert!(validate_outfile(Path::new("myapp.out"), LinkMode::Exec, linux()).is_ok());
		assert!(validate_outfile(Path::new("myapp.run"), LinkMode::Exec, linux()).is_ok());
		assert!(validate_outfile(Path::new("myapp.spv"), LinkMode::Exec, linux()).is_ok());
		assert!(validate_outfile(Path::new("app-1.0"), LinkMode::Exec, linux()).is_ok());

		assert!(validate_outfile(Path::new("myapp.so"), LinkMode::Exec, linux()).is_err());
		assert!(validate_outfile(Path::new("myapp.dll"), LinkMode::Exec, windows()).is_err());
		assert!(validate_outfile(Path::new("myapp.exe"), LinkMode::Exec, windows()).is_ok());
		assert!(validate_outfile(Path::new("myapp.qw"), LinkMode::Exec, linux()).is_err());
		assert!(validate_outfile(Path::new("myapp.qwu"), LinkMode::Exec, linux()).is_err());
		assert!(validate_outfile(Path::new("myapp.o"), LinkMode::Exec, linux()).is_err());
		assert!(validate_outfile(Path::new("myapp.a"), LinkMode::Exec, linux()).is_err());
		assert!(validate_outfile(Path::new("myapp.txt"), LinkMode::Exec, linux()).is_err());
	}
}
