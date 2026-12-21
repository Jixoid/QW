// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use qwc_target::DialectOption;
use tokio::sync::RwLock;
use tower_lsp::jsonrpc::Result;
use tower_lsp::lsp_types::*;
use tower_lsp::{Client, LanguageServer, LspService, Server};

use qwc_arena::Files;
use qwc_ast as ast;
use qwc_hir as hir;
use qwc_borrow::BorrowChecker;
use qwc_diagnostic::{Label, Message, Summary, msg::*};
use qwc_hir_gen::HGen;
use qwc_mir_gen::MirGen;
use qwc_intrinsic::CoreKrate;
use qwc_parse::Parse;
use qwc_resolve::{ExportMap, Imod, ImplFor, ScopeCollector, ScopeMap};
use qwc_string_interner::StrInterner;
use qwc_vfs::Vfs;


mod complete;
mod goto;
mod hints;
mod info;
mod members;

pub use complete::Cursor;


#[derive(Clone)]
pub struct CoreUnit {
	pub base_interner: StrInterner,
	pub base_files: Files,
	pub core_exp: ExportMap,
	pub core_name_sid: qwc_string_interner::Sid,
	pub core_cid: hir::CID,
	pub core_cre: hir::Krate,
	pub core_prims: hir::PrimTypes,
}

impl CoreUnit {
	pub fn new() -> std::result::Result<Self, String> {
		let mut sin = StrInterner::default();
		let mut far = Files::default();
		let mut deps = hir::Deps::default();
		let cfg = qwc_ast::CfgCtx::new(qwc_target::Triple::host());
		let core = CoreKrate::build(
			&mut deps,
			&mut sin,
			&mut far,
			&cfg,
			qwc_target::DialectOption::empty(),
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
}

#[derive(Clone)]
pub struct Backend {
	pub client: Client,
	pub vfs: Arc<RwLock<Vfs>>,
	pub analysis: Arc<RwLock<Option<AnalysisState>>>,
	pub core: Arc<CoreUnit>,
	pub workspace_root: Arc<RwLock<Option<PathBuf>>>,
	pub published_files: Arc<RwLock<HashSet<Url>>>,
}

struct LoadedDep {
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

		let mut sum = Summary::new();
		let found = qwc_deps::find_deps(&mut sum, dir, &conf.deps);
		*self.summary += sum;
		let qwc_diagnostic::Status::Success(list) = found else {
			return vec![];
		};

		list
			.into_iter()
			.filter_map(|(name, dir)| self.load(name, &dir))
			.collect()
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
		self.loaded.push(LoadedDep {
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
			.find(|p| self.vfs.exists(p))?;

		let mut cre = ast::Krate::default();
		let root_path = cre.push(ast::DefPath::Root(self.sin.sid(name)));
		let cfg = ast::CfgCtx::new(qwc_target::Triple::host());
		let (root, sum) = Backend::load_module_file(
			&entry, root_path, &mut cre, self.sin, self.far, self.vfs, &cfg,
		);
		let clean = sum.sumerr() == 0;
		*self.summary += sum;
		let root_id = cre.push(root);
		cre.set_root(root_id);
		if !clean {
			return None;
		}

		let mut imods = vec![Imod::new(self.core.core_name_sid, &self.core.core_exp)];
		let mut cids = vec![self.core_cid];
		for &idx in direct {
			let dep = &self.loaded[idx];
			imods.push(Imod::new(dep.sid, &dep.exp));
			cids.push(dep.cid);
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
			DialectOption::empty(),
		);
		*self.summary += sum;
		let cid = cid?;
		let exp = ExportMap::visit(self.deps.get(cid), self.deps, self.sin).ok()?;
		Some((exp, cid))
	}
}


fn find_project_root(start_path: &Path, ws_root: Option<&Path>) -> PathBuf {
	let abs_start = start_path
		.canonicalize()
		.unwrap_or_else(|_| start_path.to_path_buf());

	if let Some(ws) = ws_root {
		let abs_ws = ws.canonicalize().unwrap_or_else(|_| ws.to_path_buf());
		if abs_start.starts_with(&abs_ws)
			&& (abs_ws.join("qw.conf").exists()
				|| abs_ws.join("src/main.qw").exists()
				|| abs_ws.join("src/lib.qw").exists())
		{
			return abs_ws;
		}
	}

	let mut cur = if abs_start.is_file() {
		abs_start.parent().unwrap_or(Path::new(".")).to_path_buf()
	} else {
		abs_start.clone()
	};

	let mut candidate = None;
	loop {
		if cur.join("qw.conf").exists()
			|| cur.join("src/main.qw").exists()
			|| cur.join("src/lib.qw").exists()
		{
			candidate = Some(cur.clone());
		}
		match cur.parent() {
			Some(parent) if parent != cur => cur = parent.to_path_buf(),
			_ => break,
		}
	}

	if let Some(c) = candidate {
		c
	} else if let Some(ws) = ws_root {
		ws.canonicalize().unwrap_or_else(|_| ws.to_path_buf())
	} else {
		abs_start
	}
}

fn path_to_uri(path: &Path) -> Option<Url> {
	if path.is_absolute() {
		Url::from_file_path(path).ok()
	} else if let Ok(abs) = path.canonicalize() {
		Url::from_file_path(abs).ok()
	} else if let Ok(cwd) = std::env::current_dir() {
		Url::from_file_path(cwd.join(path)).ok()
	} else {
		None
	}
}

impl Backend {
	fn load_module_file(
		fpath: &Path,
		base_path: ast::DefPathId,
		cre: &mut ast::Krate,
		sin: &mut StrInterner,
		far: &mut Files,
		vfs: &Vfs,
		cfg: &ast::CfgCtx,
	) -> (ast::Item, Summary) {
		let fid = match vfs.get_by_path(fpath) {
			Some(vfile) => far.add_buffer(fpath, vfile.content().to_vec()),
			None => {
				if fpath.exists() {
					far.add(fpath)
				} else {
					return (
						ast::Item {
							pos: qwc_diagnostic::Span::new(0, std::num::NonZeroU16::MIN, 0),
							vis: ast::Visibility::Inherited,
							name: None,
							kind: ast::ItemKind::Krate(ast::Rng::empty()),
							path: base_path,
						},
						Summary::new(),
					);
				}
			}
		};

		let fi = far.get(fid);
		let (start, rng, mut sum) = Parse::parse(cre, base_path, sin, far, fi);
		let rng = ast::filter_cfg_items(cre, sin, rng, cfg);

		let mut submods_to_load = Vec::new();
		for id in cre.extra_get(rng) {
			let it = cre.get(id);

			if let ast::ItemKind::ModuleUnloaded = it.kind {
				let name = sin.str(it.name.unwrap().sid()).to_string();
				let parent_dir = fpath.parent().unwrap_or(Path::new("."));
				let path1 = parent_dir.join(name.clone() + ".qw");
				let path2 = parent_dir.join(&name).join("mod.qw");

				let path = if vfs.exists(&path1) {
					path1
				} else if vfs.exists(&path2) {
					path2
				} else {
					sum.add(Message::error(
						COULD_NOT_FIND_MODULE_FILE,
						Label::new(
							it.name.unwrap(),
							NOT_FOUND_IN_OR2.args(&[path1.to_str().unwrap_or(""), path2.to_str().unwrap_or("")]),
						),
					));
					continue;
				};

				submods_to_load.push((id, path));
			}
		}

		for (id, sub_path) in submods_to_load {
			let mod_path = cre.get(id).path;
			let (it, ssum) = Self::load_module_file(&sub_path, mod_path, cre, sin, far, vfs, cfg);
			let sub_rng = if let ast::ItemKind::Krate(rng) = it.kind {
				rng
			} else {
				ast::Rng::empty()
			};
			let this: &mut ast::Item = cre.get_mut(id);
			this.kind = ast::ItemKind::ModuleFile(sub_rng, it.pos.fid());
			sum += ssum;
		}

		let this = ast::Item {
			pos: start,
			vis: ast::Visibility::Inherited,
			name: None,
			kind: ast::ItemKind::Krate(rng),
			path: base_path,
		};

		(this, sum)
	}

	async fn text_of(&self, path: &Path) -> Option<String> {
		let vfs = self.vfs.read().await;
		let file = vfs.get_by_path(path)?;
		Some(String::from_utf8_lossy(file.content()).into_owned())
	}

	/// `core` and every dependency, by the name code reaches them with.
	fn crates<'a>(&'a self, analysis: &'a AnalysisState) -> Vec<(&'a str, &'a ExportMap)> {
		let core_name = self.core.base_interner.str(self.core.core_name_sid);
		std::iter::once((core_name, &self.core.core_exp))
			.chain(analysis.dep_exports.iter().map(|(n, e)| (n.as_str(), e)))
			.collect()
	}

	async fn analyze_workspace(&self, trigger_uri: Option<&Url>) {
		let ws_root = self.workspace_root.read().await.clone();
		let target_path = trigger_uri.and_then(|u| u.to_file_path().ok());

		let project_root = target_path
			.as_deref()
			.map(|p| find_project_root(p, ws_root.as_deref()))
			.or_else(|| ws_root.clone())
			.unwrap_or_else(|| PathBuf::from("."));

		let main_entry = if project_root.is_file() {
			project_root.clone()
		} else if project_root.join("src/main.qw").exists() {
			project_root.join("src/main.qw")
		} else if project_root.join("src/lib.qw").exists() {
			project_root.join("src/lib.qw")
		} else {
			project_root.clone()
		};

		let vfs = self.vfs.read().await;

		let mut far = self.core.base_files.clone();
		let mut sin = self.core.base_interner.clone();
		let mut summary = Summary::new();

		let mut deps = hir::Deps::default();
		deps.set_prims(self.core.core_prims);
		let core_cid = deps.add(self.core.core_cre.clone());

		let mut loader = DepLoader {
			core: &self.core,
			core_cid,
			vfs: &vfs,
			sin: &mut sin,
			far: &mut far,
			deps: &mut deps,
			summary: &mut summary,
			loaded: Vec::new(),
			active: Vec::new(),
		};
		let direct = loader.load_deps_of(&project_root);
		let dep_exps = loader.loaded;

		let mut imods_for_main = vec![Imod::new(self.core.core_name_sid, &self.core.core_exp)];
		let mut imod_cids_for_main = vec![core_cid];
		for &idx in &direct {
			let dep = &dep_exps[idx];
			imods_for_main.push(Imod::new(dep.sid, &dep.exp));
			imod_cids_for_main.push(dep.cid);
		}

		// Parse AST for Main Crate
		let mut main_cre = ast::Krate::default();
		let main_krate_name = qwc_config::read_conf(&project_root, &mut Files::default())
			.ok()
			.map(|c| c.name)
			.unwrap_or_else(|| {
				project_root
					.file_name()
					.and_then(|s| s.to_str())
					.unwrap_or("main")
					.to_string()
			});
		let main_root_path = main_cre.push(ast::DefPath::Root(sin.sid(&main_krate_name)));
		let main_cfg = ast::CfgCtx::new(qwc_target::Triple::host());
		let (main_root_item, main_ssum) = Self::load_module_file(
			&main_entry,
			main_root_path,
			&mut main_cre,
			&mut sin,
			&mut far,
			&vfs,
			&main_cfg,
		);

		// A broken dependency is reported in its own files; it does not hold the crate back.
		let main_parsed = main_ssum.sumerr() == 0;
		summary += main_ssum;
		let main_root_id = main_cre.push(main_root_item);
		main_cre.set_root(main_root_id);

		let scope_res =
			main_parsed.then(|| ScopeCollector::collect(&main_cre, &mut sin, &imods_for_main));

		let mut hir_state = None;
		match scope_res {
			Some(Ok((scope_map, impl_for))) => {
				let (hir_cid, hir_sum) = HGen::low(
					&main_cre,
					&sin,
					&far,
					&scope_map,
					impl_for.clone(),
					&imod_cids_for_main,
					&mut deps,
					DialectOption::empty(),
				);
				let hir_ok = hir_sum.sumerr() == 0;
				summary += hir_sum;
				if hir_ok && let Some(cid) = hir_cid {
					let hir_cre = deps.get(cid);
					let (mut mir_cre, ty_info, mut mir_sum) = MirGen::lower(hir_cre, &deps, &sin);
					BorrowChecker::check(hir_cre, &deps, &mut mir_cre, &ty_info, &sin, &mut mir_sum);
					summary += mir_sum;
				}
				hir_state = Some((scope_map, impl_for, hir_cid, deps));
			}
			Some(Err(scope_sum)) => summary += scope_sum,
			None => {}
		}

		// Publish diagnostics to ALL files in far
		let mut current_diag_files = HashSet::new();

		for fid in 0..far.len() as u16 {
			let file_ref = far.get(fid);
			let fpath = Path::new(file_ref.fpath());
			let Some(uri) = path_to_uri(fpath) else {
				continue;
			};

			let diags = summary.to_lsp(&far, fid);
			current_diag_files.insert(uri.clone());
			self.client.publish_diagnostics(uri, diags, None).await;
		}

		// Clear diagnostics for files that had errors before but now don't
		let mut published = self.published_files.write().await;
		for old_uri in published.difference(&current_diag_files) {
			self
				.client
				.publish_diagnostics(old_uri.clone(), vec![], None)
				.await;
		}
		*published = current_diag_files;

		if let Some((scope_map, impl_for, hir_cid, deps)) = hir_state {
			let dep_exports = dep_exps.into_iter().map(|d| (d.name, d.exp)).collect();
			let mut analysis = self.analysis.write().await;
			*analysis = Some(AnalysisState {
				scope_map,
				impl_for,
				krate: main_cre,
				interner: sin,
				files: far,
				hir_cid,
				hir_deps: deps,
				dep_exports,
			});
			drop(analysis);
			let _ = self.client.inlay_hint_refresh().await;
		}
	}
}

#[tower_lsp::async_trait]
impl LanguageServer for Backend {
	async fn initialize(&self, params: InitializeParams) -> Result<InitializeResult> {
		if let Some(folders) = params.workspace_folders {
			if let Some(first) = folders.first()
				&& let Ok(path) = first.uri.to_file_path()
			{
				*self.workspace_root.write().await = Some(path);
			}
		} else if let Some(uri) = params.root_uri
			&& let Ok(path) = uri.to_file_path()
		{
			*self.workspace_root.write().await = Some(path);
		}

		Ok(InitializeResult {
			capabilities: ServerCapabilities {
				text_document_sync: Some(TextDocumentSyncCapability::Kind(TextDocumentSyncKind::FULL)),
				hover_provider: Some(HoverProviderCapability::Simple(true)),
				signature_help_provider: Some(SignatureHelpOptions {
					trigger_characters: Some(vec!["(".into(), ",".into()]),
					retrigger_characters: None,
					work_done_progress_options: Default::default(),
				}),
				definition_provider: Some(OneOf::Left(true)),
				inlay_hint_provider: Some(OneOf::Left(true)),
				code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
				completion_provider: Some(CompletionOptions {
					resolve_provider: Some(false),
					trigger_characters: Some(vec![".".to_string(), ":".to_string()]),
					..Default::default()
				}),
				..Default::default()
			},
			..Default::default()
		})
	}

	async fn initialized(&self, _: InitializedParams) {
		self
			.client
			.log_message(MessageType::INFO, "QW Language Server initialized!")
			.await;
		self.analyze_workspace(None).await;
	}

	async fn shutdown(&self) -> Result<()> {
		Ok(())
	}

	async fn did_open(&self, params: DidOpenTextDocumentParams) {
		let uri = params.text_document.uri;
		let text = params.text_document.text;
		let version = params.text_document.version;

		if let Ok(path) = uri.to_file_path() {
			{
				let mut vfs = self.vfs.write().await;
				vfs.set_overlay(&path, text.into_bytes(), version);
			}
			self.analyze_workspace(Some(&uri)).await;
		}
	}

	async fn did_change(&self, params: DidChangeTextDocumentParams) {
		let uri = params.text_document.uri;
		let version = params.text_document.version;

		if let Some(change) = params.content_changes.into_iter().last()
			&& let Ok(path) = uri.to_file_path()
		{
			{
				let mut vfs = self.vfs.write().await;
				vfs.set_overlay(&path, change.text.into_bytes(), version);
			}
			self.analyze_workspace(Some(&uri)).await;
		}
	}

	async fn did_close(&self, params: DidCloseTextDocumentParams) {
		let uri = params.text_document.uri;
		if let Ok(path) = uri.to_file_path() {
			let mut vfs = self.vfs.write().await;
			vfs.remove_overlay(&path);
		}
		self.analyze_workspace(Some(&uri)).await;
	}

	async fn completion(&self, params: CompletionParams) -> Result<Option<CompletionResponse>> {
		let at = params.text_document_position;
		let Ok(path) = at.text_document.uri.to_file_path() else {
			return Ok(None);
		};
		let Some(text) = self.text_of(&path).await else {
			return Ok(None);
		};
		let Some(cursor) = Cursor::new(&text, at.position) else {
			return Ok(None);
		};

		let analysis = self.analysis.read().await;
		let Some(analysis) = analysis.as_ref() else {
			return Ok(None);
		};
		let items = analysis.complete(&self.crates(analysis), &cursor, &path);
		Ok(Some(CompletionResponse::Array(items)))
	}

	async fn signature_help(&self, params: SignatureHelpParams) -> Result<Option<SignatureHelp>> {
		let at = params.text_document_position_params;
		let Ok(path) = at.text_document.uri.to_file_path() else {
			return Ok(None);
		};
		let Some(text) = self.text_of(&path).await else {
			return Ok(None);
		};

		let analysis = self.analysis.read().await;
		let Some(analysis) = analysis.as_ref() else {
			return Ok(None);
		};
		Ok(analysis.signature_help(&self.crates(analysis), &text, at.position, &path))
	}

	async fn hover(&self, params: HoverParams) -> Result<Option<Hover>> {
		let at = params.text_document_position_params;
		let Ok(path) = at.text_document.uri.to_file_path() else {
			return Ok(None);
		};
		let Some(text) = self.text_of(&path).await else {
			return Ok(None);
		};

		let analysis = self.analysis.read().await;
		let Some(analysis) = analysis.as_ref() else {
			return Ok(None);
		};
		Ok(analysis.hover(&self.crates(analysis), &text, at.position, &path))
	}

	async fn inlay_hint(&self, params: InlayHintParams) -> Result<Option<Vec<InlayHint>>> {
		let Ok(path) = params.text_document.uri.to_file_path() else {
			return Ok(None);
		};
		let Some(text) = self.text_of(&path).await else {
			return Ok(None);
		};

		let analysis = self.analysis.read().await;
		let Some(analysis) = analysis.as_ref() else {
			return Ok(None);
		};
		Ok(Some(analysis.inlay_hints(&text, &path, params.range)))
	}

	async fn goto_definition(
		&self,
		params: GotoDefinitionParams,
	) -> Result<Option<GotoDefinitionResponse>> {
		let at = params.text_document_position_params;
		let Ok(path) = at.text_document.uri.to_file_path() else {
			return Ok(None);
		};
		let Some(text) = self.text_of(&path).await else {
			return Ok(None);
		};

		let analysis = self.analysis.read().await;
		let Some(analysis) = analysis.as_ref() else {
			return Ok(None);
		};
		let found = analysis.definition(&self.crates(analysis), &text, at.position, &path);
		Ok(found.map(GotoDefinitionResponse::Scalar))
	}

	async fn code_action(&self, params: CodeActionParams) -> Result<Option<CodeActionResponse>> {
		let mut actions = Vec::new();

		for diag in params.context.diagnostics {
			if let Some(ref data) = diag.data
				&& let Ok(fixes) = serde_json::from_value::<Vec<serde_json::Value>>(data.clone())
			{
				for fix in fixes {
					let title = fix
						.get("title")
						.and_then(|v| v.as_str())
						.unwrap_or("Apply suggestion");
					let replacement = fix
						.get("replacement")
						.and_then(|v| v.as_str())
						.unwrap_or("");
					if let Some(range_val) = fix.get("range")
						&& let Ok(range) = serde_json::from_value::<Range>(range_val.clone())
					{
						let action_title = if !replacement.is_empty() {
							format!("{}: `{}`", title, replacement)
						} else {
							title.to_string()
						};

						let mut changes = std::collections::HashMap::new();
						changes.insert(
							params.text_document.uri.clone(),
							vec![TextEdit {
								range,
								new_text: replacement.to_string(),
							}],
						);

						actions.push(CodeActionOrCommand::CodeAction(CodeAction {
							title: action_title,
							kind: Some(CodeActionKind::QUICKFIX),
							diagnostics: Some(vec![diag.clone()]),
							edit: Some(WorkspaceEdit {
								changes: Some(changes),
								..Default::default()
							}),
							is_preferred: Some(true),
							..Default::default()
						}));
					}
				}
			}
		}

		if actions.is_empty() {
			Ok(None)
		} else {
			Ok(Some(actions))
		}
	}
}

pub fn start() -> std::result::Result<(), String> {
	let core = Arc::new(CoreUnit::new()?);

	tokio::runtime::Builder::new_multi_thread()
		.enable_all()
		.build()
		.map_err(|_| String::from("runtime cannot started"))?
		.block_on(async {
			let stdin = tokio::io::stdin();
			let stdout = tokio::io::stdout();

			let vfs = Arc::new(RwLock::new(Vfs::new()));
			let analysis = Arc::new(RwLock::new(None));
			let workspace_root = Arc::new(RwLock::new(None));
			let published_files = Arc::new(RwLock::new(HashSet::new()));
			let (service, socket) = LspService::new(|client| Backend {
				client,
				vfs,
				analysis,
				core,
				workspace_root,
				published_files,
			});

			Server::new(stdin, stdout, socket).serve(service).await;
		});

	Ok(())
}
