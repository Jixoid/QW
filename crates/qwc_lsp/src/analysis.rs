// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use qwc_target::{Triple, get_dialect};
use tower_lsp::lsp_types::{Diagnostic, Url};

use qwc_arena::Files;
use qwc_ast as ast;
use qwc_hir as hir;
use qwc_borrow::BorrowChecker;
use qwc_diagnostic::Summary;
use qwc_hir_gen::HGen;
use qwc_mir_gen::MirGen;
use qwc_intrinsic::CoreKrate;
use qwc_parse::{ModuleLoader, SourceFiles};
use qwc_resolve::{ExportMap, Imod, ImplFor, ScopeCollector, ScopeMap};
use qwc_string_interner::StrInterner;
use qwc_vfs::Vfs;
use rustc_hash::FxHashMap;

use crate::names::Names;


#[derive(Clone)]
pub struct CoreUnit {
	pub base_interner: StrInterner,
	pub base_files: Files,
	pub core_exp: ExportMap,
	pub core_name_sid: qwc_string_interner::Sid,
	pub core_cid: hir::CID,
	pub core_cre: hir::Krate,
	pub core_prims: hir::PrimTypes,
	triple: Triple,
	/// The core of code for the GPU, once a file needs it.
	gpu: OnceLock<Option<Box<CoreUnit>>>,
}

impl CoreUnit {
	pub fn new() -> std::result::Result<Self, String> {
		Self::of(Triple::host())
	}

	/// The core for a crate with the entry file `text`: `core::gpu` is only there for a GPU.
	fn fitting(&self, text: &[u8]) -> &Self {
		let name = b"core::gpu";
		if text.windows(name.len()).any(|it| it == name) { self.gpu() } else { self }
	}

	fn gpu(&self) -> &Self {
		let make = || Triple::parse("spirv-unknown-vulkan").and_then(|it| Self::of(it).ok());
		let gpu = self.gpu.get_or_init(|| make().map(Box::new));
		gpu.as_deref().unwrap_or(self)
	}

	fn is_gpu(&self) -> bool {
		self.triple.0.is_spirv()
	}

	fn of(triple: Triple) -> std::result::Result<Self, String> {
		let mut sin = StrInterner::default();
		let mut far = Files::default();
		let mut deps = hir::Deps::with_size_bits(triple.0.size_bits());
		let cfg = qwc_ast::CfgCtx::new(triple);
		let core = CoreKrate::build(
			&mut deps,
			&mut sin,
			&mut far,
			&cfg,
			get_dialect(triple),
		)
		.map_err(|sum| {
			sum
				.into_iter()
				.map(|msg| msg.display_human(&far).to_string())
				.collect::<Vec<_>>()
				.join("\n")
		})?;
		let core_name_sid = sin.sid_core();

		Ok(Self {
			base_interner: sin,
			base_files: far,
			core_exp: core.exp,
			core_name_sid,
			core_cid: core.cid,
			core_cre: deps.get(core.cid).clone(),
			core_prims: *deps.prims().unwrap(),
			triple,
			gpu: OnceLock::new(),
		})
	}
}

pub struct AnalysisState {
	pub scope_map: ScopeMap,
	pub impl_for: Vec<ImplFor>,
	pub krate: ast::Krate,
	pub interner: StrInterner,
	pub files: Files,
	pub hir_cid: Option<hir::CID>,
	pub hir_deps: hir::Deps,
	pub dep_exports: Vec<(String, ExportMap)>,
	pub names: Names,
	is_gpu: bool,
	/// How many errors the crate has.
	pub errors: usize,
}


struct LoadedDep {
	/// The places in `loaded` of what it needs itself.
	needs: Vec<usize>,
	name: String,
	sid: qwc_string_interner::Sid,
	exp: ExportMap,
	cid: hir::CID,
}


/// Builds a project's dependencies the way the driver does: each one after its own.
struct DepLoader<'a> {
	core: &'a CoreUnit,
	core_cid: hir::CID,
	vfs: &'a Vfs,
	sin: &'a mut StrInterner,
	far: &'a mut Files,
	deps: &'a mut hir::Deps,
	summary: &'a mut Summary,
	loaded: Vec<LoadedDep>,
	active: Vec<String>,
}

impl DepLoader<'_> {
	/// Loads the dependencies the `qw.conf` in `dir` names and gives their places in `loaded`.
	fn load_deps_of(&mut self, dir: &Path) -> Vec<usize> {
		if !dir.join("qw.conf").exists() {
			return vec![];
		}
		let Ok(conf) = qwc_config::read_conf(dir, &mut Files::default()) else {
			return vec![];
		};
		if conf.deps.is_empty() {
			return vec![];
		}

		self.load_deps(dir, &conf.deps)
	}

	fn load_deps(&mut self, dir: &Path, deps: &FxHashMap<String, qwc_config::Deps>) -> Vec<usize> {
		let mut sum = Summary::new();
		let found = qwc_deps::find_deps(&mut sum, dir, deps);
		*self.summary += sum;
		let qwc_diagnostic::Status::Success(list) = found else {
			return vec![];
		};

		list
			.into_iter()
			.filter_map(|(name, dir)| self.load(name, &dir))
			.collect()
	}

	/// `direct` and all they need, each after its own.
	fn all_needs(&self, direct: &[usize]) -> Vec<usize> {
		let mut all = vec![];
		for &idx in direct {
			for &need in self.loaded[idx].needs.iter().chain([&idx]) {
				if !all.contains(&need) {
					all.push(need);
				}
			}
		}
		all
	}

	/// The crates that code depending on `direct` is compiled with, `core` first; those it cannot
	/// name are marked in `deps`.
	fn cids_for(&mut self, direct: &[usize]) -> Vec<hir::CID> {
		let needs = self.all_needs(direct);
		let hidden = needs.iter().filter(|idx| !direct.contains(idx));
		let hidden = hidden.map(|&idx| self.loaded[idx].cid).collect();
		self.deps.set_indirect(hidden);
		let needs = needs.iter().map(|&idx| self.loaded[idx].cid);
		std::iter::once(self.core_cid).chain(needs).collect()
	}

	fn load(&mut self, name: String, dir: &Path) -> Option<usize> {
		if let Some(idx) = self.loaded.iter().position(|d| d.name == name) {
			return Some(idx);
		}
		if self.active.contains(&name) {
			return None;
		}

		self.active.push(name.clone());
		let direct = self.load_deps_of(dir);
		let built = self.build(&name, dir, &direct);
		self.active.pop();

		let (exp, cid) = built?;
		let sid = self.sin.sid(&name);
		let needs = self.all_needs(&direct);
		self.loaded.push(LoadedDep {
			needs,
			name,
			sid,
			exp,
			cid,
		});
		Some(self.loaded.len() - 1)
	}

	fn build(&mut self, name: &str, dir: &Path, direct: &[usize]) -> Option<(ExportMap, hir::CID)> {
		let entry = [dir.join("src/lib.qw"), dir.join("src/main.qw")]
			.into_iter()
			.find(|p| OpenFiles(self.vfs).is_file(p))?;

		let mut cre = ast::Krate::default();
		let root_path = cre.push(ast::DefPath::Root(self.sin.sid(name)));
		let cfg = ast::CfgCtx::new(self.core.triple);
		let (root, sum) = ModuleLoader::new(&mut cre, self.sin, self.far, &cfg, &OpenFiles(self.vfs))
			.load(&entry, root_path);
		let clean = sum.sumerr() == 0;
		*self.summary += sum;
		let root_id = cre.push(root);
		cre.set_root(root_id);
		if !clean {
			return None;
		}

		let mut imods = vec![Imod::new(self.core.core_name_sid, &self.core.core_exp)];
		let cids = self.cids_for(direct);
		for &idx in direct {
			let dep = &self.loaded[idx];
			imods.push(Imod::new(dep.sid, &dep.exp));
		}

		let (scope_map, impl_for) = match ScopeCollector::collect(&cre, self.sin, &imods) {
			Ok(v) => v,
			Err(sum) => {
				*self.summary += sum;
				return None;
			}
		};
		let (cid, sum) = HGen::low(
			&cre,
			self.sin,
			self.far,
			&scope_map,
			impl_for,
			&cids,
			self.deps,
			get_dialect(self.core.triple),
		);
		*self.summary += sum;
		let cid = cid?;
		let exp = ExportMap::visit(self.deps.get(cid), self.deps, self.sin).ok()?;
		Some((exp, cid))
	}
}


/// The documents open in the editor, and the disk for the rest.
pub(crate) struct OpenFiles<'a>(pub(crate) &'a Vfs);

impl OpenFiles<'_> {
	fn open_text(&self, path: &Path) -> Option<&[u8]> {
		let file = self.0.get_by_path(path)?;
		file.is_overlay().then(|| file.content())
	}
}

impl SourceFiles for OpenFiles<'_> {
	fn is_file(&self, path: &Path) -> bool {
		self.open_text(path).is_some() || path.is_file()
	}

	fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
		match self.open_text(path) {
			Some(text) => Ok(text.to_vec()),
			None => std::fs::read(path),
		}
	}
}


/// What a file that belongs to no project is compiled with, as the editor says in `initializationOptions`.
/// A program that has QW as its scripting language compiles such files with a library of its own.
#[derive(Default)]
pub(crate) struct LoneFiles {
	/// Folders of crates by their names.
	deps: FxHashMap<String, qwc_config::Deps>,
	/// The same for files that are compiled for a GPU.
	gpu_deps: FxHashMap<String, qwc_config::Deps>,
}

impl LoneFiles {
	/// Reads `{"deps": {"name": "/folder", "std": "default"}, "gpu_deps": {"name": "/folder"}}`.
	pub(crate) fn read(options: &serde_json::Value) -> Self {
		Self {
			deps: Self::read_deps(&options["deps"]),
			gpu_deps: Self::read_deps(&options["gpu_deps"]),
		}
	}

	fn read_deps(deps: &serde_json::Value) -> FxHashMap<String, qwc_config::Deps> {
		let deps = deps.as_object().into_iter().flatten();
		let deps = deps.filter_map(|(name, from)| {
			let from = match from.as_str()? {
				"default" => qwc_config::RepoFrom::Default,
				path => qwc_config::RepoFrom::Path { path: path.into() },
			};
			Some((name.clone(), qwc_config::Deps { feat: None, from }))
		});
		deps.collect()
	}
}

/// What one analysis covers: a project, or a file that belongs to none.
pub(crate) struct Project {
	pub(crate) dir: PathBuf,
	pub(crate) entry: PathBuf,
	is_lone: bool,
}

impl AnalysisState {
	/// `core` and every dependency, by the name code reaches them with.
	pub(crate) fn crates<'a>(&'a self, core: &'a CoreUnit) -> Vec<(&'a str, &'a ExportMap)> {
		let core = if self.is_gpu { core.gpu() } else { core };
		let core_name = core.base_interner.str(core.core_name_sid);
		std::iter::once((core_name, &core.core_exp))
			.chain(self.dep_exports.iter().map(|(n, e)| (n.as_str(), e)))
			.collect()
	}
}


impl Project {
	/// The project nearest to `file`, then the workspace's own, then `file` alone.
	pub(crate) fn find(file: Option<&Path>, ws_root: Option<&Path>, src: &OpenFiles) -> Option<Self> {
		let near = file.and_then(|f| f.ancestors().skip(1).find_map(|d| Self::at(d, src)));
		if near.is_some() {
			return near;
		}

		match file {
			Some(file) => src.is_file(file).then(|| Self {
				dir: file.parent().unwrap_or(Path::new(".")).to_path_buf(),
				entry: file.to_path_buf(),
				is_lone: true,
			}),
			None => Self::at(ws_root?, src),
		}
	}

	fn at(dir: &Path, src: &OpenFiles) -> Option<Self> {
		let entry = ["src/main.qw", "src/lib.qw"]
			.into_iter()
			.map(|p| dir.join(p))
			.find(|p| src.is_file(p))?;
		Some(Self {
			dir: dir.to_path_buf(),
			entry,
			is_lone: false,
		})
	}

	fn name(&self) -> String {
		let conf = qwc_config::read_conf(&self.dir, &mut Files::default());
		conf.map(|c| c.name).unwrap_or_else(|_| {
			let name = self.dir.file_name().and_then(|s| s.to_str());
			name.unwrap_or("main").to_string()
		})
	}
}

/// The address of `path` as the editor writes it, which has no `..`; links stay as they are.
pub(crate) fn path_to_uri(path: &Path) -> Option<Url> {
	let plain = !path.components().any(|part| part == Component::ParentDir);
	if path.is_absolute() && plain {
		Url::from_file_path(path).ok()
	} else if let Ok(abs) = path.canonicalize() {
		Url::from_file_path(abs).ok()
	} else if let Ok(cwd) = std::env::current_dir() {
		Url::from_file_path(cwd.join(path)).ok()
	} else {
		None
	}
}

/// The outcome of one analysis: the diagnostics of every file it read, and the state that
/// requests are answered from when the code could be resolved.
pub(crate) struct Analysis {
	pub(crate) diags: Vec<(Url, Vec<Diagnostic>)>,
	pub(crate) state: Option<AnalysisState>,
}

impl Analysis {
	/// Deeply nested code recurses deeper than a worker thread's stack allows.
	pub(crate) const STACK_SIZE: usize = 256 << 20;

	pub(crate) fn run(core: &CoreUnit, lone: &LoneFiles, vfs: &Vfs, project: &Project) -> Self {
		let sources = OpenFiles(vfs);
		let core = core.fitting(&sources.read(&project.entry).unwrap_or_default());
		let mut far = core.base_files.clone();
		let mut sin = core.base_interner.clone();
		let mut summary = Summary::new();

		let mut deps = hir::Deps::with_size_bits(core.triple.0.size_bits());
		deps.set_prims(core.core_prims);
		let core_cid = deps.add(core.core_cre.clone());

		let mut loader = DepLoader {
			core,
			core_cid,
			vfs,
			sin: &mut sin,
			far: &mut far,
			deps: &mut deps,
			summary: &mut summary,
			loaded: Vec::new(),
			active: Vec::new(),
		};
		let direct = if project.is_lone {
			let deps = if core.is_gpu() { &lone.gpu_deps } else { &lone.deps };
			loader.load_deps(&project.dir, deps)
		} else {
			loader.load_deps_of(&project.dir)
		};
		let imod_cids_for_main = loader.cids_for(&direct);
		let dep_exps = loader.loaded;

		let mut imods_for_main = vec![Imod::new(core.core_name_sid, &core.core_exp)];
		for &idx in &direct {
			let dep = &dep_exps[idx];
			imods_for_main.push(Imod::new(dep.sid, &dep.exp));
		}

		// Parse AST for Main Crate
		let mut main_cre = ast::Krate::default();
		let main_krate_name = project.name();
		let main_root_path = main_cre.push(ast::DefPath::Root(sin.sid(&main_krate_name)));
		let main_cfg = ast::CfgCtx::new(core.triple).with_tests();
		let mut main_loader = ModuleLoader::new(
			&mut main_cre,
			&mut sin,
			&mut far,
			&main_cfg,
			&sources,
		);
		let (main_root_item, main_ssum) = main_loader.load(&project.entry, main_root_path);

		// A broken dependency is reported in its own files; it does not hold the crate back.
		let main_parsed = main_ssum.sumerr() == 0;
		summary += main_ssum;
		let main_root_id = main_cre.push(main_root_item);
		main_cre.set_root(main_root_id);

		let scope_res =
			main_parsed.then(|| ScopeCollector::collect(&main_cre, &mut sin, &imods_for_main));

		let mut hir_state = None;
		match scope_res {
			Some(Ok((mut scope_map, impl_for))) => {
				scope_map.keep_uses();
				let (hir_cid, hir_sum) = HGen::low(
					&main_cre,
					&sin,
					&far,
					&scope_map,
					impl_for.clone(),
					&imod_cids_for_main,
					&mut deps,
					get_dialect(core.triple),
				);
				let hir_ok = hir_sum.sumerr() == 0;
				summary += hir_sum;
				if hir_ok && let Some(cid) = hir_cid {
					let hir_cre = deps.get(cid);
					let (mut mir_cre, ty_info) = MirGen::lower(hir_cre, &deps, &sin);
					BorrowChecker::check(hir_cre, &deps, &mut mir_cre, &ty_info, &sin, &mut summary);
				}
				let uses = scope_map.take_uses();
				hir_state = Some((scope_map, impl_for, hir_cid, deps, uses));
			}
			Some(Err(scope_sum)) => summary += scope_sum,
			None => {}
		}

		let diags = (0..far.len() as u16)
			.filter_map(|fid| {
				let uri = path_to_uri(Path::new(far.get(fid).fpath()))?;
				Some((uri, summary.to_lsp(&far, fid)))
			})
			.collect();
		let errors = summary.sumerr() as usize;
		let dep_exports = direct.iter().map(|&idx| {
			let dep = &dep_exps[idx];
			(dep.name.clone(), dep.exp.clone())
		});
		let state = hir_state.map(|(scope_map, impl_for, hir_cid, deps, uses)| {
			let mut state = AnalysisState {
				scope_map,
				impl_for,
				krate: main_cre,
				interner: sin,
				files: far,
				hir_cid,
				hir_deps: deps,
				dep_exports: dep_exports.collect(),
				names: Names::default(),
				is_gpu: core.is_gpu(),
				errors,
			};
			state.names = Names::of(&state, &state.crates(core), uses);
			state
		});

		Self { diags, state }
	}
}
