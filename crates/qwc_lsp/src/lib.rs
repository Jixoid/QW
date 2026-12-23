// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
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
use qwc_diagnostic::Summary;
use qwc_hir_gen::HGen;
use qwc_mir_gen::MirGen;
use qwc_intrinsic::CoreKrate;
use qwc_parse::{ModuleLoader, SourceFiles};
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
			.find(|p| OpenFiles(self.vfs).is_file(p))?;

		let mut cre = ast::Krate::default();
		let root_path = cre.push(ast::DefPath::Root(self.sin.sid(name)));
		let cfg = ast::CfgCtx::new(qwc_target::Triple::host());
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


/// The documents open in the editor, and the disk for the rest.
struct OpenFiles<'a>(&'a Vfs);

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


/// What one analysis covers: a project, or a file that belongs to none.
struct Project {
	dir: PathBuf,
	entry: PathBuf,
}

impl Project {
	/// The project nearest to `file`, then the workspace's own, then `file` alone.
	fn find(file: Option<&Path>, ws_root: Option<&Path>, src: &OpenFiles) -> Option<Self> {
		let near = file.and_then(|f| f.ancestors().skip(1).find_map(|d| Self::at(d, src)));
		if near.is_some() {
			return near;
		}

		match file {
			Some(file) => src.is_file(file).then(|| Self {
				dir: file.parent().unwrap_or(Path::new(".")).to_path_buf(),
				entry: file.to_path_buf(),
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

/// The outcome of one analysis: the diagnostics of every file it read, and the state that
/// requests are answered from when the code could be resolved.
struct Analysis {
	diags: Vec<(Url, Vec<Diagnostic>)>,
	state: Option<AnalysisState>,
}

impl Analysis {
	/// Deeply nested code recurses deeper than a worker thread's stack allows.
	const STACK_SIZE: usize = 256 << 20;

	fn run(core: &CoreUnit, vfs: &Vfs, project: &Project) -> Self {
		let mut far = core.base_files.clone();
		let mut sin = core.base_interner.clone();
		let mut summary = Summary::new();

		let mut deps = hir::Deps::default();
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
		let direct = loader.load_deps_of(&project.dir);
		let dep_exps = loader.loaded;

		let mut imods_for_main = vec![Imod::new(core.core_name_sid, &core.core_exp)];
		let mut imod_cids_for_main = vec![core_cid];
		for &idx in &direct {
			let dep = &dep_exps[idx];
			imods_for_main.push(Imod::new(dep.sid, &dep.exp));
			imod_cids_for_main.push(dep.cid);
		}

		// Parse AST for Main Crate
		let mut main_cre = ast::Krate::default();
		let main_krate_name = project.name();
		let main_root_path = main_cre.push(ast::DefPath::Root(sin.sid(&main_krate_name)));
		let main_cfg = ast::CfgCtx::new(qwc_target::Triple::host());
		let (main_root_item, main_ssum) = ModuleLoader::new(
			&mut main_cre,
			&mut sin,
			&mut far,
			&main_cfg,
			&OpenFiles(vfs),
		)
		.load(&project.entry, main_root_path);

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

		let diags = (0..far.len() as u16)
			.filter_map(|fid| {
				let uri = path_to_uri(Path::new(far.get(fid).fpath()))?;
				Some((uri, summary.to_lsp(&far, fid)))
			})
			.collect();
		let state = hir_state.map(|(scope_map, impl_for, hir_cid, deps)| AnalysisState {
			scope_map,
			impl_for,
			krate: main_cre,
			interner: sin,
			files: far,
			hir_cid,
			hir_deps: deps,
			dep_exports: dep_exps.into_iter().map(|d| (d.name, d.exp)).collect(),
		});

		Self { diags, state }
	}
}

impl Backend {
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

	/// Analyzes what `trigger_uri` belongs to. The documents stay locked until the result is stored,
	/// so that an older one cannot replace it. A crash keeps the last good state.
	async fn analyze_workspace(&self, trigger_uri: Option<&Url>) {
		let ws_root = self.workspace_root.read().await.clone();
		let file = trigger_uri.and_then(|u| u.to_file_path().ok());

		let vfs = self.vfs.clone().read_owned().await;
		let core = self.core.clone();
		let (tx, rx) = tokio::sync::oneshot::channel();
		let thread = std::thread::Builder::new()
			.name("analysis".into())
			.stack_size(Analysis::STACK_SIZE)
			.spawn(move || {
				let project = Project::find(file.as_deref(), ws_root.as_deref(), &OpenFiles(&vfs));
				let analysis = project.map(|p| Analysis::run(&core, &vfs, &p));
				let _ = tx.send((analysis, vfs));
			});
		let outcome = match thread {
			Ok(_) => rx.await.ok(),
			Err(_) => None,
		};
		let Some((analysis, _vfs)) = outcome else {
			self.log_crash("the analysis").await;
			return;
		};
		let (diags, state) = analysis.map_or((vec![], None), |a| (a.diags, a.state));

		let mut published = self.published_files.write().await;
		let current: HashSet<Url> = diags.iter().map(|(uri, _)| uri.clone()).collect();
		for (uri, diags) in diags {
			self.client.publish_diagnostics(uri, diags, None).await;
		}
		// Clear diagnostics for files that had errors before but now don't
		for old_uri in published.difference(&current) {
			self
				.client
				.publish_diagnostics(old_uri.clone(), vec![], None)
				.await;
		}
		*published = current;

		if let Some(state) = state {
			*self.analysis.write().await = Some(state);
			let _ = self.client.inlay_hint_refresh().await;
		}
	}

	async fn log_crash(&self, what: &str) {
		let text = format!("{what} crashed; this is a bug in QW");
		self.client.log_message(MessageType::ERROR, text).await;
	}

	/// Answers a request about the document `uri` from the last good analysis. A crash gives no
	/// answer, instead of ending the server.
	async fn answer<T>(
		&self,
		uri: &Url,
		f: impl FnOnce(&AnalysisState, &[(&str, &ExportMap)], &str, &Path) -> Option<T>,
	) -> Option<T> {
		let path = uri.to_file_path().ok()?;
		let text = self.text_of(&path).await?;

		let found = {
			let analysis = self.analysis.read().await;
			let analysis = analysis.as_ref()?;
			let crates = self.crates(analysis);
			catch_unwind(AssertUnwindSafe(|| f(analysis, &crates, &text, &path)))
		};
		match found {
			Ok(found) => found,
			Err(_) => {
				self.log_crash("a request").await;
				None
			}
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
		let items = self
			.answer(&at.text_document.uri, |analysis, crates, text, path| {
				let cursor = Cursor::new(text, at.position)?;
				Some(analysis.complete(crates, &cursor, path))
			})
			.await;
		Ok(items.map(CompletionResponse::Array))
	}

	async fn signature_help(&self, params: SignatureHelpParams) -> Result<Option<SignatureHelp>> {
		let at = params.text_document_position_params;
		let help = self
			.answer(&at.text_document.uri, |analysis, crates, text, path| {
				analysis.signature_help(crates, text, at.position, path)
			})
			.await;
		Ok(help)
	}

	async fn hover(&self, params: HoverParams) -> Result<Option<Hover>> {
		let at = params.text_document_position_params;
		let hover = self
			.answer(&at.text_document.uri, |analysis, crates, text, path| {
				analysis.hover(crates, text, at.position, path)
			})
			.await;
		Ok(hover)
	}

	async fn inlay_hint(&self, params: InlayHintParams) -> Result<Option<Vec<InlayHint>>> {
		let hints = self
			.answer(&params.text_document.uri, |analysis, _, text, path| {
				Some(analysis.inlay_hints(text, path, params.range))
			})
			.await;
		Ok(hints)
	}

	async fn goto_definition(
		&self,
		params: GotoDefinitionParams,
	) -> Result<Option<GotoDefinitionResponse>> {
		let at = params.text_document_position_params;
		let found = self
			.answer(&at.text_document.uri, |analysis, crates, text, path| {
				analysis.definition(crates, text, at.position, path)
			})
			.await;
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
