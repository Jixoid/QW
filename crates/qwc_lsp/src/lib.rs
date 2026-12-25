// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::{Mutex, RwLock};
use tower_lsp::jsonrpc::{Error, Result};
use tower_lsp::lsp_types::request::{
	GotoImplementationParams, GotoImplementationResponse, GotoTypeDefinitionParams,
	GotoTypeDefinitionResponse,
};
use tower_lsp::lsp_types::*;
use tower_lsp::{Client, LanguageServer, LspService, Server};

use qwc_fmt::Formatter;
use qwc_parse::SourceFiles;
use qwc_resolve::ExportMap;
use qwc_vfs::Vfs;


mod analysis;
mod complete;
mod goto;
mod hints;
mod info;
mod members;
mod names;
mod query;
mod text;

pub use analysis::{AnalysisState, CoreUnit};
pub use complete::Cursor;

use analysis::{Analysis, LoneFiles, OpenFiles, Project};
use query::Renaming;
use text::{Structure, Text};


/// A project some document belongs to, as last analysed.
struct Open {
	dir: PathBuf,
	/// The `Backend::edits` it was analysed at.
	seen: u64,
	/// Of the last code that could be resolved.
	state: Option<Arc<AnalysisState>>,
	/// Every file it was made of.
	published: HashSet<Url>,
}

impl Open {
	/// Whether the diagnostics of `uri` are for this project to show, not for the one in `dir`.
	/// Its own analysis of a file finds more than that of a project depending on it.
	fn takes(&self, uri: &Url, dir: &Path) -> bool {
		let Ok(path) = uri.to_file_path() else {
			return false;
		};
		let nearer = self.dir.components().count() > dir.components().count();
		path.starts_with(&self.dir) && (nearer || !path.starts_with(dir))
	}
}

/// What the editor can be asked for.
#[derive(Default)]
struct Editor {
	refresh_hints: bool,
	refresh_tokens: bool,
	watch_files: bool,
}

#[derive(Clone)]
pub struct Backend {
	client: Client,
	vfs: Arc<RwLock<Vfs>>,
	core: Arc<CoreUnit>,
	lone: Arc<OnceLock<LoneFiles>>,
	roots: Arc<RwLock<Vec<PathBuf>>>,
	/// Grows with every change to a document or file.
	edits: Arc<AtomicU64>,
	/// By the entry file; locked while one is analysed.
	projects: Arc<Mutex<HashMap<PathBuf, Open>>>,
	editor: Arc<OnceLock<Editor>>,
}

impl Backend {
	/// How long the text has to rest before it is analysed for its diagnostics.
	const REST: Duration = Duration::from_millis(120);

	pub fn new(client: Client, core: Arc<CoreUnit>) -> Self {
		Self {
			client,
			vfs: Arc::new(RwLock::new(Vfs::new())),
			core,
			lone: Default::default(),
			roots: Default::default(),
			edits: Default::default(),
			projects: Default::default(),
			editor: Default::default(),
		}
	}

	pub async fn set_roots(&self, roots: Vec<PathBuf>) {
		*self.roots.write().await = roots;
	}

	/// Whether the last analysis of some project covered `uri`.
	pub async fn covers(&self, uri: &Url) -> bool {
		let projects = self.projects.lock().await;
		projects.values().any(|open| open.published.contains(uri))
	}

	/// Whether the code of some project was understood, so that requests get answers.
	pub async fn understood(&self) -> bool {
		let projects = self.projects.lock().await;
		projects.values().any(|open| open.state.is_some())
	}

	fn changed(&self) -> u64 {
		self.edits.fetch_add(1, Ordering::SeqCst) + 1
	}

	async fn text_of(&self, path: &Path) -> Option<String> {
		let vfs = self.vfs.read().await;
		let text = match vfs.get_by_path(path) {
			Some(file) => file.content().to_vec(),
			None => std::fs::read(path).ok()?,
		};
		Some(String::from_utf8_lossy(&text).into_owned())
	}

	/// The project `file` belongs to as it is now, or the first one of the workspace. A crash
	/// or code that cannot be resolved keeps the last good state.
	async fn settle(&self, file: Option<&Path>) -> Option<Arc<AnalysisState>> {
		let mut projects = self.projects.lock().await;
		let edits = self.edits.load(Ordering::SeqCst);

		let project = {
			let vfs = self.vfs.read().await;
			let roots = self.roots.read().await;
			let src = OpenFiles(&vfs);
			let mut roots = roots.iter().map(|root| Some(root.as_path())).chain([None]);
			roots.find_map(|root| Project::find(file, root, &src))
		};
		let Some(project) = project else {
			self.leave(&mut projects).await;
			return None;
		};
		let key = project.entry.clone();
		if let Some(open) = projects.get(&key)
			&& open.seen == edits
		{
			return open.state.clone();
		}

		let dir = project.dir.clone();
		let vfs = self.vfs.read().await.clone();
		let (core, lone) = (self.core.clone(), self.lone.clone());
		let run = move || Analysis::run(&core, lone.get_or_init(Default::default), &vfs, &project);
		let analysis = Self::on_big_stack(run).await;
		let Some(analysis) = analysis else {
			self.log_crash("the analysis").await;
			let open = projects.get_mut(&key)?;
			open.seen = edits;
			return open.state.clone();
		};

		let current: HashSet<Url> = analysis.diags.iter().map(|(uri, _)| uri.clone()).collect();
		let shown = |uri: &Url| {
			let mut others = projects.iter().filter(|(entry, _)| **entry != key);
			!others.any(|(_, other)| other.takes(uri, &dir))
		};
		for (uri, diags) in analysis.diags.into_iter().filter(|(uri, _)| shown(uri)) {
			self.client.publish_diagnostics(uri, diags, None).await;
		}
		// Clear diagnostics for files that had errors before but now don't
		let gone: Vec<Url> = match projects.get(&key) {
			Some(open) => open.published.difference(&current).cloned().collect(),
			None => vec![],
		};
		for old_uri in gone.into_iter().filter(shown) {
			self.client.publish_diagnostics(old_uri, vec![], None).await;
		}

		let open = projects.entry(key).or_insert_with(|| Open {
			dir,
			seen: edits,
			state: None,
			published: HashSet::new(),
		});
		open.seen = edits;
		open.published = current;
		if let Some(state) = analysis.state {
			open.state = Some(Arc::new(state));
			self.refresh();
		}
		open.state.clone()
	}

	/// Forgets the projects whose entry file is gone.
	async fn leave(&self, projects: &mut HashMap<PathBuf, Open>) {
		let vfs = self.vfs.read().await.clone();
		let gone: Vec<PathBuf> = projects
			.keys()
			.filter(|entry| !OpenFiles(&vfs).is_file(entry))
			.cloned()
			.collect();
		for entry in gone {
			for uri in projects.remove(&entry).unwrap().published {
				self.client.publish_diagnostics(uri, vec![], None).await;
			}
		}
	}

	/// Analyses the project of `file`, then the others it is a part of.
	async fn settle_all(&self, file: &Path) {
		self.settle(Some(file)).await;
		let Ok(uri) = Url::from_file_path(file) else {
			return;
		};
		let others: Vec<PathBuf> = {
			let projects = self.projects.lock().await;
			let holds = |open: &Open| open.published.contains(&uri) || file.starts_with(&open.dir);
			let others = projects.iter().filter(|(_, open)| holds(open));
			others.map(|(entry, _)| entry.clone()).collect()
		};
		for entry in others {
			self.settle(Some(&entry)).await;
		}
	}

	/// Deeply nested code recurses deeper than a worker thread's stack allows.
	async fn on_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
		let (tx, rx) = tokio::sync::oneshot::channel();
		std::thread::Builder::new()
			.name("analysis".into())
			.stack_size(Analysis::STACK_SIZE)
			.spawn(move || {
				let _ = tx.send(f());
			})
			.ok()?;
		rx.await.ok()
	}

	fn refresh(&self) {
		let Some(editor) = self.editor.get() else {
			return;
		};
		let client = self.client.clone();
		let (hints, tokens) = (editor.refresh_hints, editor.refresh_tokens);
		tokio::spawn(async move {
			if hints {
				let _ = client.inlay_hint_refresh().await;
			}
			if tokens {
				let _ = client.semantic_tokens_refresh().await;
			}
		});
	}

	async fn log_crash(&self, what: &str) {
		let text = format!("{what} crashed; this is a bug in QW");
		self.client.log_message(MessageType::ERROR, text).await;
	}

	/// Answers a request about the document `uri` from its project. A crash gives no answer,
	/// instead of ending the server.
	async fn answer<T>(
		&self,
		uri: &Url,
		f: impl FnOnce(&AnalysisState, &[(&str, &ExportMap)], &str, &Path) -> Option<T>,
	) -> Option<T> {
		let path = uri.to_file_path().ok()?;
		let state = self.settle(Some(&path)).await?;
		let text = self.text_of(&path).await?;

		let found = {
			let crates = state.crates(&self.core);
			catch_unwind(AssertUnwindSafe(|| f(&state, &crates, &text, &path)))
		};
		match found {
			Ok(found) => found,
			Err(_) => {
				self.log_crash("a request").await;
				None
			}
		}
	}

	/// The edits of a renaming, once the code is known to mean the same with them.
	async fn checked_rename(
		&self,
		path: &Path,
		pos: Position,
		new: &str,
	) -> std::result::Result<WorkspaceEdit, String> {
		let state = self.settle(Some(path)).await;
		let state = state.ok_or("the code cannot be understood")?;
		let mut vfs = self.vfs.read().await.clone();
		let text = self.text_of(path).await.ok_or("the file cannot be read")?;
		let Renaming {
			edits,
			mut probe,
			count,
		} = state.rename(&text, pos, path, new)?;

		let mut changes = HashMap::new();
		let mut probe_path = None;
		for (fid, places) in edits {
			let uri = state.uri_of(fid).ok_or("a file has no path")?;
			let file = uri.to_file_path().map_err(|_| "a file has no path")?;
			let old = state.source(fid);
			if self.text_of(&file).await.is_some_and(|now| now != old) {
				return Err("the code is being changed or cannot be understood".into());
			}
			if fid == probe.0 {
				probe_path = Some(file.clone());
			}
			let renamed = Renaming::apply(old, &places, new);
			vfs.set_overlay(&file, renamed.into_bytes(), 0);
			let lines = Text::new(old);
			let edit = |place| TextEdit::new(lines.range(place), new.to_string());
			changes.insert(uri, places.into_iter().map(edit).collect());
		}

		let project = Project::find(Some(path), None, &OpenFiles(&vfs));
		let project = project.ok_or("the file is in no project")?;
		let (core, lone) = (self.core.clone(), self.lone.clone());
		let run = move || Analysis::run(&core, lone.get_or_init(Default::default), &vfs, &project);
		let after = Self::on_big_stack(run).await;
		let after = after.and_then(|after| after.state);
		let same = after.is_some_and(|after| {
			probe.0 = probe_path
				.and_then(|path| after.fid_of(&path))
				.unwrap_or(probe.0);
			after.errors <= state.errors && after.count_at(probe, new) == count
		});
		if !same {
			return Err(format!(
				"with the name `{new}` the code would mean something else"
			));
		}
		Ok(WorkspaceEdit::new(changes))
	}

	/// Has the editor report changes to files that are not open in it.
	async fn watch_files(&self) {
		let globs = ["**/*.qw", "**/qw.conf"];
		let watchers = globs.map(|glob| FileSystemWatcher {
			glob_pattern: GlobPattern::String(glob.into()),
			kind: None,
		});
		let options = DidChangeWatchedFilesRegistrationOptions {
			watchers: watchers.to_vec(),
		};
		let registration = Registration {
			id: "files".into(),
			method: "workspace/didChangeWatchedFiles".into(),
			register_options: serde_json::to_value(options).ok(),
		};
		let _ = self.client.register_capability(vec![registration]).await;
	}

	fn capabilities() -> ServerCapabilities {
		ServerCapabilities {
			text_document_sync: Some(TextDocumentSyncCapability::Kind(
				TextDocumentSyncKind::INCREMENTAL,
			)),
			hover_provider: Some(HoverProviderCapability::Simple(true)),
			signature_help_provider: Some(SignatureHelpOptions {
				trigger_characters: Some(vec!["(".into(), ",".into()]),
				retrigger_characters: None,
				work_done_progress_options: Default::default(),
			}),
			definition_provider: Some(OneOf::Left(true)),
			type_definition_provider: Some(TypeDefinitionProviderCapability::Simple(true)),
			implementation_provider: Some(ImplementationProviderCapability::Simple(true)),
			references_provider: Some(OneOf::Left(true)),
			document_highlight_provider: Some(OneOf::Left(true)),
			document_symbol_provider: Some(OneOf::Left(true)),
			workspace_symbol_provider: Some(OneOf::Left(true)),
			rename_provider: Some(OneOf::Right(RenameOptions {
				prepare_provider: Some(true),
				work_done_progress_options: Default::default(),
			})),
			call_hierarchy_provider: Some(CallHierarchyServerCapability::Simple(true)),
			document_formatting_provider: Some(OneOf::Left(true)),
			folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
			selection_range_provider: Some(SelectionRangeProviderCapability::Simple(true)),
			semantic_tokens_provider: Some(
				SemanticTokensOptions {
					legend: SemanticTokensLegend {
						token_types: AnalysisState::TOKENS.to_vec(),
						token_modifiers: AnalysisState::TOKEN_MODIFIERS.to_vec(),
					},
					range: Some(true),
					full: Some(SemanticTokensFullOptions::Bool(true)),
					..Default::default()
				}
				.into(),
			),
			inlay_hint_provider: Some(OneOf::Left(true)),
			code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
			completion_provider: Some(CompletionOptions {
				resolve_provider: Some(false),
				trigger_characters: Some(vec![".".to_string(), ":".to_string()]),
				..Default::default()
			}),
			workspace: Some(WorkspaceServerCapabilities {
				workspace_folders: Some(WorkspaceFoldersServerCapabilities {
					supported: Some(true),
					change_notifications: Some(OneOf::Left(true)),
				}),
				file_operations: None,
			}),
			..Default::default()
		}
	}
}

#[tower_lsp::async_trait]
impl LanguageServer for Backend {
	async fn initialize(&self, params: InitializeParams) -> Result<InitializeResult> {
		if let Some(options) = &params.initialization_options {
			let _ = self.lone.set(LoneFiles::read(options));
		}
		let folders = params.workspace_folders.unwrap_or_default();
		let mut roots: Vec<Url> = folders.into_iter().map(|folder| folder.uri).collect();
		if roots.is_empty() {
			roots.extend(params.root_uri);
		}
		let roots = roots.iter().filter_map(|uri| uri.to_file_path().ok());
		self.set_roots(roots.collect()).await;

		let workspace = params.capabilities.workspace.unwrap_or_default();
		let _ = self.editor.set(Editor {
			refresh_hints: workspace
				.inlay_hint
				.is_some_and(|it| it.refresh_support == Some(true)),
			refresh_tokens: workspace
				.semantic_tokens
				.is_some_and(|it| it.refresh_support == Some(true)),
			watch_files: workspace
				.did_change_watched_files
				.is_some_and(|it| it.dynamic_registration == Some(true)),
		});

		Ok(InitializeResult {
			capabilities: Self::capabilities(),
			server_info: Some(ServerInfo {
				name: "qw-lsp".into(),
				version: Some(env!("CARGO_PKG_VERSION").into()),
			}),
		})
	}

	async fn initialized(&self, _: InitializedParams) {
		self
			.client
			.log_message(MessageType::INFO, "QW Language Server initialized!")
			.await;
		if self.editor.get().is_some_and(|editor| editor.watch_files) {
			self.watch_files().await;
		}
		self.settle(None).await;
	}

	async fn shutdown(&self) -> Result<()> {
		Ok(())
	}

	async fn did_open(&self, params: DidOpenTextDocumentParams) {
		let it = params.text_document;
		if let Ok(path) = it.uri.to_file_path() {
			let text = it.text.into_bytes();
			self.vfs.write().await.set_overlay(&path, text, it.version);
			self.changed();
			self.settle(Some(&path)).await;
		}
	}

	async fn did_change(&self, params: DidChangeTextDocumentParams) {
		let it = params.text_document;
		let Ok(path) = it.uri.to_file_path() else {
			return;
		};
		let edits = {
			let mut vfs = self.vfs.write().await;
			let text = vfs.get_by_path(&path).map(|file| file.content().to_vec());
			let text = String::from_utf8_lossy(&text.unwrap_or_default()).into_owned();
			let text = params.content_changes.into_iter().fold(text, Text::edit);
			vfs.set_overlay(&path, text.into_bytes(), it.version);
			self.changed()
		};
		let this = self.clone();
		tokio::spawn(async move {
			tokio::time::sleep(Self::REST).await;
			if this.edits.load(Ordering::SeqCst) == edits {
				this.settle_all(&path).await;
			}
		});
	}

	async fn did_close(&self, params: DidCloseTextDocumentParams) {
		if let Ok(path) = params.text_document.uri.to_file_path() {
			self.vfs.write().await.remove_overlay(&path);
			self.changed();
			self.settle(Some(&path)).await;
		}
	}

	async fn did_change_watched_files(&self, params: DidChangeWatchedFilesParams) {
		self.changed();
		for change in params.changes {
			if let Ok(path) = change.uri.to_file_path() {
				let known = {
					let projects = self.projects.lock().await;
					projects
						.values()
						.any(|open| open.published.contains(&change.uri) || path.starts_with(&open.dir))
				};
				if known {
					self.settle_all(&path).await;
				}
			}
		}
	}

	async fn did_change_workspace_folders(&self, params: DidChangeWorkspaceFoldersParams) {
		let paths = |folders: Vec<WorkspaceFolder>| -> Vec<PathBuf> {
			let paths = folders.iter().map(|folder| folder.uri.to_file_path().ok());
			paths.flatten().collect()
		};
		let removed = paths(params.event.removed);
		let mut roots = self.roots.write().await;
		roots.retain(|root| !removed.contains(root));
		roots.extend(paths(params.event.added));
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

	async fn goto_type_definition(
		&self,
		params: GotoTypeDefinitionParams,
	) -> Result<Option<GotoTypeDefinitionResponse>> {
		let at = params.text_document_position_params;
		let found = self
			.answer(&at.text_document.uri, |analysis, _, text, path| {
				analysis.type_definition(text, at.position, path)
			})
			.await;
		Ok(found.map(GotoTypeDefinitionResponse::Scalar))
	}

	async fn goto_implementation(
		&self,
		params: GotoImplementationParams,
	) -> Result<Option<GotoImplementationResponse>> {
		let at = params.text_document_position_params;
		let found = self
			.answer(&at.text_document.uri, |analysis, crates, text, path| {
				analysis.implementations(crates, text, at.position, path)
			})
			.await;
		Ok(found.map(GotoImplementationResponse::Array))
	}

	async fn references(&self, params: ReferenceParams) -> Result<Option<Vec<Location>>> {
		let at = params.text_document_position;
		let declared = params.context.include_declaration;
		let found = self
			.answer(&at.text_document.uri, |analysis, crates, text, path| {
				analysis.references(crates, text, at.position, path, declared)
			})
			.await;
		Ok(found)
	}

	async fn document_highlight(
		&self,
		params: DocumentHighlightParams,
	) -> Result<Option<Vec<DocumentHighlight>>> {
		let at = params.text_document_position_params;
		let found = self
			.answer(&at.text_document.uri, |analysis, _, text, path| {
				analysis.highlights(text, at.position, path)
			})
			.await;
		Ok(found)
	}

	async fn document_symbol(
		&self,
		params: DocumentSymbolParams,
	) -> Result<Option<DocumentSymbolResponse>> {
		let found = self
			.answer(&params.text_document.uri, |analysis, _, text, path| {
				analysis.document_symbols(text, path)
			})
			.await;
		Ok(found.map(DocumentSymbolResponse::Nested))
	}

	async fn symbol(&self, params: WorkspaceSymbolParams) -> Result<Option<Vec<SymbolInformation>>> {
		let projects = self.projects.lock().await;
		let states = projects.values().filter_map(|open| open.state.as_ref());
		let found = states.flat_map(|state| state.workspace_symbols(&params.query));
		Ok(Some(found.collect()))
	}

	async fn prepare_rename(
		&self,
		params: TextDocumentPositionParams,
	) -> Result<Option<PrepareRenameResponse>> {
		let found = self
			.answer(&params.text_document.uri, |analysis, _, text, path| {
				Some(analysis.can_rename(text, params.position, path))
			})
			.await;
		match found {
			None => Ok(None),
			Some(Ok((range, placeholder))) => Ok(Some(PrepareRenameResponse::RangeWithPlaceholder {
				range,
				placeholder,
			})),
			Some(Err(why)) => Err(Error::invalid_params(why)),
		}
	}

	async fn rename(&self, params: RenameParams) -> Result<Option<WorkspaceEdit>> {
		let at = params.text_document_position;
		let Ok(path) = at.text_document.uri.to_file_path() else {
			return Ok(None);
		};
		let edit = self
			.checked_rename(&path, at.position, &params.new_name)
			.await;
		edit.map(Some).map_err(Error::invalid_params)
	}

	async fn prepare_call_hierarchy(
		&self,
		params: CallHierarchyPrepareParams,
	) -> Result<Option<Vec<CallHierarchyItem>>> {
		let at = params.text_document_position_params;
		let found = self
			.answer(&at.text_document.uri, |analysis, crates, text, path| {
				analysis.prepare_calls(crates, text, at.position, path)
			})
			.await;
		Ok(found)
	}

	async fn incoming_calls(
		&self,
		params: CallHierarchyIncomingCallsParams,
	) -> Result<Option<Vec<CallHierarchyIncomingCall>>> {
		let found = self
			.answer(&params.item.uri, |analysis, _, _, _| {
				analysis.calls_to(&params.item)
			})
			.await;
		Ok(found)
	}

	async fn outgoing_calls(
		&self,
		params: CallHierarchyOutgoingCallsParams,
	) -> Result<Option<Vec<CallHierarchyOutgoingCall>>> {
		let found = self
			.answer(&params.item.uri, |analysis, _, _, _| {
				analysis.calls_from(&params.item)
			})
			.await;
		Ok(found)
	}

	async fn formatting(&self, params: DocumentFormattingParams) -> Result<Option<Vec<TextEdit>>> {
		let Ok(path) = params.text_document.uri.to_file_path() else {
			return Ok(None);
		};
		let Some(text) = self.text_of(&path).await else {
			return Ok(None);
		};
		// Code with errors stays as it is; its diagnostics tell why.
		let old = text.clone();
		let new = Self::on_big_stack(move || Formatter::format(&old).ok()).await;
		let whole = |new: String| match new == text {
			true => vec![],
			false => vec![TextEdit::new(Text::new(&text).range(0..text.len()), new)],
		};
		Ok(new.flatten().map(whole))
	}

	async fn folding_range(&self, params: FoldingRangeParams) -> Result<Option<Vec<FoldingRange>>> {
		let Ok(path) = params.text_document.uri.to_file_path() else {
			return Ok(None);
		};
		Ok(
			self
				.text_of(&path)
				.await
				.map(|text| Structure::folds(&text)),
		)
	}

	async fn selection_range(
		&self,
		params: SelectionRangeParams,
	) -> Result<Option<Vec<SelectionRange>>> {
		let Ok(path) = params.text_document.uri.to_file_path() else {
			return Ok(None);
		};
		let text = self.text_of(&path).await;
		let around = |text: String| {
			let all = params.positions.iter();
			all.map(|&pos| Structure::selection(&text, pos)).collect()
		};
		Ok(text.map(around))
	}

	async fn semantic_tokens_full(
		&self,
		params: SemanticTokensParams,
	) -> Result<Option<SemanticTokensResult>> {
		let found = self
			.answer(&params.text_document.uri, |analysis, _, text, path| {
				analysis.semantic_tokens(text, path, None)
			})
			.await;
		Ok(found.map(|data| {
			let result_id = None;
			SemanticTokens { result_id, data }.into()
		}))
	}

	async fn semantic_tokens_range(
		&self,
		params: SemanticTokensRangeParams,
	) -> Result<Option<SemanticTokensRangeResult>> {
		let found = self
			.answer(&params.text_document.uri, |analysis, _, text, path| {
				analysis.semantic_tokens(text, path, Some(params.range))
			})
			.await;
		Ok(found.map(|data| {
			let result_id = None;
			SemanticTokens { result_id, data }.into()
		}))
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
			let (service, socket) = LspService::new(|client| Backend::new(client, core));
			Server::new(tokio::io::stdin(), tokio::io::stdout(), socket)
				.serve(service)
				.await;
		});

	Ok(())
}
