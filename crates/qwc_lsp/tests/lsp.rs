// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::collections::HashSet;
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicU32, Ordering};
use tokio::sync::RwLock;
use tower_lsp::lsp_types::*;
use tower_lsp::{LanguageServer, LspService};

use qwc_lsp::{Backend, CoreUnit};
use qwc_vfs::Vfs;


const SRC: &str = r#"
mod util {
	pub fun helper() -> i32 {
		1
	}
}

fun compute(arg: i32) -> i32 {
	let first = arg;
	{
		let inner = first;
		$1
	}
	let second = first;
	$0
	second
}
"#;


fn core() -> Arc<CoreUnit> {
	static CORE: OnceLock<Arc<CoreUnit>> = OnceLock::new();
	CORE
		.get_or_init(|| {
			// SAFETY: set once, before any test reads the environment.
			unsafe {
				std::env::set_var(
					"QW_CORE",
					concat!(env!("CARGO_MANIFEST_DIR"), "/../../libs/core"),
				);
				std::env::set_var(
					"QW_SYS",
					concat!(env!("CARGO_MANIFEST_DIR"), "/../../libs/sys"),
				);
				std::env::set_var(
					"QW_STD",
					concat!(env!("CARGO_MANIFEST_DIR"), "/../../libs/std"),
				);
			}
			Arc::new(CoreUnit::new().unwrap())
		})
		.clone()
}


async fn complete(mark: u8, typed: &str) -> Option<HashSet<String>> {
	complete_in(SRC, None, mark, typed).await
}


fn service() -> LspService<Backend> {
	let core = core();
	let (service, _socket) = LspService::new(|client| Backend {
		client,
		vfs: Arc::new(RwLock::new(Vfs::new())),
		analysis: Arc::new(RwLock::new(None)),
		core,
		workspace_root: Arc::new(RwLock::new(None)),
		published_files: Arc::new(RwLock::new(HashSet::new())),
	});
	service
}

/// A project holding `src` with every marker but `$<mark>` removed, opened, then edited so the
/// marker's line reads `typed` there.
struct Fixture {
	service: LspService<Backend>,
	uri: Url,
	pos: Position,
	dir: std::path::PathBuf,
}

impl Drop for Fixture {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.dir);
	}
}

impl Fixture {
	async fn open(src: &str, conf: Option<&str>, mark: u8, typed: &str) -> Self {
		Self::open_with(src, conf, &[], mark, typed).await
	}

	async fn open_with(
		src: &str,
		conf: Option<&str>,
		files: &[(&str, &str)],
		mark: u8,
		typed: &str,
	) -> Self {
		static ID: AtomicU32 = AtomicU32::new(0);
		let dir = std::env::temp_dir().join(format!(
			"qw_lsp_{}_{}",
			std::process::id(),
			ID.fetch_add(1, Ordering::Relaxed)
		));
		std::fs::create_dir_all(dir.join("src")).unwrap();

		let marker = format!("${mark}");
		let mut clean = src.to_string();
		for m in ["$0", "$1"] {
			if m != marker {
				clean = clean.replace(m, "");
			}
		}
		let (line, col) = clean
			.lines()
			.enumerate()
			.find_map(|(l, t)| t.find(&marker).map(|c| (l as u32, c as u32)))
			.unwrap();
		let valid = clean.replace(&marker, "");
		let edited = clean.replace(&marker, typed);

		for (rel, body) in files {
			let path = dir.join(rel);
			std::fs::create_dir_all(path.parent().unwrap()).unwrap();
			std::fs::write(path, body).unwrap();
		}
		if let Some(conf) = conf {
			std::fs::write(dir.join("qw.conf"), conf).unwrap();
		}
		let main = dir.join("src/main.qw");
		std::fs::write(&main, &valid).unwrap();
		let uri = Url::from_file_path(&main).unwrap();

		let service = service();
		let backend = service.inner();

		backend
			.did_open(DidOpenTextDocumentParams {
				text_document: TextDocumentItem::new(uri.clone(), "qw".into(), 1, valid),
			})
			.await;
		backend
			.did_change(DidChangeTextDocumentParams {
				text_document: VersionedTextDocumentIdentifier::new(uri.clone(), 2),
				content_changes: vec![TextDocumentContentChangeEvent {
					range: None,
					range_length: None,
					text: edited,
				}],
			})
			.await;

		Self {
			service,
			uri,
			pos: Position::new(line, col + typed.len() as u32),
			dir,
		}
	}

	fn at(&self, back: u32) -> TextDocumentPositionParams {
		TextDocumentPositionParams::new(
			TextDocumentIdentifier::new(self.uri.clone()),
			Position::new(self.pos.line, self.pos.character - back),
		)
	}
}


async fn complete_in(
	src: &str,
	conf: Option<&str>,
	mark: u8,
	typed: &str,
) -> Option<HashSet<String>> {
	let fx = Fixture::open(src, conf, mark, typed).await;
	let res = fx
		.service
		.inner()
		.completion(CompletionParams {
			text_document_position: fx.at(0),
			work_done_progress_params: Default::default(),
			partial_result_params: Default::default(),
			context: None,
		})
		.await
		.unwrap();

	match res? {
		CompletionResponse::Array(items) => Some(items.into_iter().map(|i| i.label).collect()),
		CompletionResponse::List(list) => Some(list.items.into_iter().map(|i| i.label).collect()),
	}
}

/// The hover text one character before the end of `typed`.
async fn hover(src: &str, mark: u8, typed: &str) -> Option<String> {
	let fx = Fixture::open(src, None, mark, typed).await;
	let res = fx
		.service
		.inner()
		.hover(HoverParams {
			text_document_position_params: fx.at(1),
			work_done_progress_params: Default::default(),
		})
		.await
		.unwrap()?;
	match res.contents {
		HoverContents::Markup(m) => Some(
			m.value
				.trim_start_matches("```qw\n")
				.trim_end_matches("\n```")
				.to_string(),
		),
		_ => None,
	}
}

/// Where the word before the end of `typed` is declared: the file's name and the text there.
async fn definition(src: &str, conf: Option<&str>, typed: &str) -> Option<(String, String)> {
	let fx = Fixture::open(src, conf, 0, typed).await;
	let res = fx
		.service
		.inner()
		.goto_definition(GotoDefinitionParams {
			text_document_position_params: fx.at(1),
			work_done_progress_params: Default::default(),
			partial_result_params: Default::default(),
		})
		.await
		.unwrap()?;
	let GotoDefinitionResponse::Scalar(loc) = res else {
		return None;
	};
	let path = loc.uri.to_file_path().unwrap();
	let text = std::fs::read_to_string(&path).unwrap();
	let line = text.lines().nth(loc.range.start.line as usize)?;
	let (s, e) = (
		loc.range.start.character as usize,
		loc.range.end.character as usize,
	);
	let name = path.file_name()?.to_str()?.to_string();
	Some((name, line.get(s..e)?.to_string()))
}

/// The signature shown at the end of `typed`, with the active parameter's text.
async fn signature(src: &str, mark: u8, typed: &str) -> Option<(String, String)> {
	let fx = Fixture::open(src, None, mark, typed).await;
	let res = fx
		.service
		.inner()
		.signature_help(SignatureHelpParams {
			context: None,
			text_document_position_params: fx.at(0),
			work_done_progress_params: Default::default(),
		})
		.await
		.unwrap()?;
	let sig = res.signatures.into_iter().next()?;
	let active = res.active_parameter? as usize;
	let ParameterLabel::LabelOffsets([s, e]) = sig.parameters?.get(active)?.label else {
		return None;
	};
	let units: Vec<u16> = sig.label.encode_utf16().collect();
	let param = String::from_utf16(&units[s as usize..e as usize]).unwrap();
	Some((sig.label, param))
}


#[tokio::test]
async fn locals_in_scope_are_offered() {
	let got = complete(0, "").await.unwrap();
	for want in [
		"arg", "first", "second", "compute", "util", "i32", "core", "let", "ret",
	] {
		assert!(got.contains(want), "missing `{want}`");
	}
	assert!(!got.contains("inner"), "`inner` leaked out of its block");
	assert!(
		!got.contains("helper"),
		"`helper` is only reachable through `util`"
	);
}

#[tokio::test]
async fn inner_block_sees_its_locals() {
	let got = complete(1, "").await.unwrap();
	assert!(got.contains("inner"));
	assert!(got.contains("first"));
	assert!(!got.contains("second"), "`second` is declared later");
}

#[tokio::test]
async fn typed_word_filters() {
	let got = complete(0, "fi").await.unwrap();
	assert!(got.contains("first"));
	assert!(!got.contains("second"));
	assert!(!got.contains("arg"));
}

#[tokio::test]
async fn module_path_lists_its_items() {
	let got = complete(0, "util::").await.unwrap();
	assert!(got.contains("helper"));
	assert!(!got.contains("first"));
	assert!(!got.contains("let"));
}

#[tokio::test]
async fn crate_path_lists_exports() {
	let got = complete(0, "core::").await.unwrap();
	assert!(got.contains("types"), "{got:?}");
	assert!(!got.contains("first"));
}

#[tokio::test]
async fn nothing_in_comments() {
	assert!(complete(0, "// fi").await.is_none());
}

#[tokio::test]
async fn member_of_a_number_is_empty() {
	let got = complete(0, "first.").await.unwrap();
	assert!(!got.contains("first"));
	assert!(!got.contains("let"));
}

fn conf(name: &str, deps: &[&str]) -> String {
	let deps: Vec<String> = deps
		.iter()
		.map(|d| format!("  {d}: {{ wspace: \"{d}\" }}"))
		.collect();
	format!(
		"name: \"{name}\"\nvers: \"0.1.0\"\ndesc: \"\"\n\ndeps: {{\n{}\n}}\n",
		deps.join(",\n")
	)
}

async fn complete_with(conf: &str, files: &[(&str, &str)], typed: &str) -> HashSet<String> {
	let fx = Fixture::open_with(SRC, Some(conf), files, 0, typed).await;
	let res = fx
		.service
		.inner()
		.completion(CompletionParams {
			text_document_position: fx.at(0),
			work_done_progress_params: Default::default(),
			partial_result_params: Default::default(),
			context: None,
		})
		.await
		.unwrap();
	match res {
		Some(CompletionResponse::Array(items)) => items.into_iter().map(|i| i.label).collect(),
		Some(CompletionResponse::List(list)) => list.items.into_iter().map(|i| i.label).collect(),
		None => HashSet::new(),
	}
}

#[tokio::test]
async fn dependency_of_a_dependency_resolves() {
	let outer = conf("outer", &["inner"]);
	let inner = conf("inner", &[]);
	let files = [
		("wspace/outer/qw.conf", outer.as_str()),
		(
			"wspace/outer/src/lib.qw",
			"use inner::{deep};\n\npub fun shallow() -> i32 {\n\tdeep()\n}\n",
		),
		("wspace/outer/wspace/inner/qw.conf", inner.as_str()),
		(
			"wspace/outer/wspace/inner/src/lib.qw",
			"pub fun deep() -> i32 {\n\t7\n}\n",
		),
	];
	let got = complete_with(&conf("t", &["outer"]), &files, "outer::").await;
	assert!(got.contains("shallow"), "{got:?}");
}

#[tokio::test]
async fn broken_dependency_leaves_the_crate_analysed() {
	let bad = conf("bad", &[]);
	let files = [
		("wspace/bad/qw.conf", bad.as_str()),
		("wspace/bad/src/lib.qw", "use nowhere::{thing};\n"),
	];
	let got = complete_with(&conf("t", &["bad"]), &files, "fi").await;
	assert!(got.contains("first"), "{got:?}");
}


const TYPES: &str = r#"
struct Counter {
	val: i32;
	step: i32;
}

impl Counter {
	pub fun get(&self) -> i32 {
		$1
		self.^.val
	}

	pub fun make() -> Counter {
		Counter { val: 0, step: 1 }
	}

	pub fun scale(&self, by: i32, plus: i32) -> i32 {
		by + plus
	}
}

enum Color {
	Red,
	Green,
}

fun run(c: Counter) -> i32 {
	let pair = c;
	let all: [Counter; 2] = [c, c];
	$0
	pair.val
}
"#;

async fn members(mark: u8, typed: &str) -> HashSet<String> {
	complete_in(TYPES, None, mark, typed).await.unwrap()
}

#[tokio::test]
async fn fields_and_methods_of_a_local() {
	let got = members(0, "pair.").await;
	for want in ["val", "step", "get"] {
		assert!(got.contains(want), "missing `{want}`: {got:?}");
	}
	assert!(!got.contains("make"), "`make` takes no `self`");
	assert!(!got.contains("pair"));
}

#[tokio::test]
async fn member_word_filters() {
	let got = members(0, "pair.st").await;
	assert!(got.contains("step"));
	assert!(!got.contains("val"));
}

#[tokio::test]
async fn members_through_calls_and_indexing() {
	for typed in ["Counter::make().", "all[0].", "pair.get"] {
		let got = members(0, typed).await;
		if typed == "pair.get" {
			assert!(got.contains("get"), "{typed}: {got:?}");
		} else {
			assert!(
				got.contains("val") && got.contains("get"),
				"{typed}: {got:?}"
			);
		}
	}
}

#[tokio::test]
async fn members_of_self_through_deref() {
	for typed in ["self.", "self.^."] {
		let got = members(1, typed).await;
		assert!(
			got.contains("val") && got.contains("step"),
			"{typed}: {got:?}"
		);
	}
}

#[tokio::test]
async fn type_path_lists_associated_items() {
	let got = members(0, "Counter::").await;
	assert!(got.contains("make") && got.contains("get"), "{got:?}");

	let got = members(0, "Color::").await;
	assert!(got.contains("Red") && got.contains("Green"), "{got:?}");
}


#[cfg(any(target_os = "linux", target_os = "android"))]
const LIBS: &str = r#"
use std::string::{String};

fun use_them(s: String, o: ?i32) {
	$0
}
"#;

// `std` reaches the system through `sys`, built here for the host.
#[cfg(any(target_os = "linux", target_os = "android"))]
#[tokio::test]
async fn members_of_library_and_generic_types() {
	let conf = "name: \"t\"\nvers: \"0.1.0\"\ndesc: \"\"\n\ndeps: {\n  std: \"default\"\n}\n";

	let got = complete_in(LIBS, Some(conf), 0, "s.").await.unwrap();
	assert!(got.contains("len") && got.contains("push_str"), "{got:?}");
	assert!(!got.contains("new"), "`new` takes no `self`");

	let got = complete_in(LIBS, Some(conf), 0, "o.").await.unwrap();
	assert!(
		got.contains("is_some") && got.contains("unwrap_or"),
		"{got:?}"
	);

	let got = complete_in(LIBS, Some(conf), 0, "String::").await.unwrap();
	assert!(
		got.contains("new") && got.contains("with_capacity"),
		"{got:?}"
	);

	let got = complete_in(LIBS, Some(conf), 0, "String::new().")
		.await
		.unwrap();
	assert!(got.contains("len"), "{got:?}");
}


#[tokio::test]
async fn hover_shows_types_and_signatures() {
	let cases = [
		("pair", "let pair: Counter"),
		("pair.val", "val: i32"),
		("pair.get", "fun get(&self) -> i32"),
		("Counter::make", "fun make() -> Counter"),
		("run", "fun run(c: Counter) -> i32"),
	];
	for (typed, want) in cases {
		assert_eq!(
			hover(TYPES, 0, typed).await.as_deref(),
			Some(want),
			"{typed}"
		);
	}

	let got = hover(TYPES, 0, "Counter").await.unwrap();
	assert!(
		got.starts_with("struct Counter {") && got.contains("val: i32;"),
		"{got}"
	);
	let got = hover(TYPES, 0, "Color").await.unwrap();
	assert!(
		got.starts_with("enum Color {") && got.contains("Green,"),
		"{got}"
	);

	assert_eq!(hover(TYPES, 0, "// pair").await, None);
}

#[tokio::test]
async fn signature_follows_the_argument() {
	let full = "fun scale(&self, by: i32, plus: i32) -> i32";
	let cases = [
		("pair.scale(", "by: i32"),
		("pair.scale(1, ", "plus: i32"),
		("pair.scale(run(c), ", "plus: i32"),
	];
	for (typed, param) in cases {
		let got = signature(TYPES, 0, typed).await;
		assert_eq!(got, Some((full.to_string(), param.to_string())), "{typed}");
	}

	let got = signature(TYPES, 0, "run(").await.unwrap();
	assert_eq!(got.0, "fun run(c: Counter) -> i32");

	assert_eq!(signature(TYPES, 0, "pair.scale(1);").await, None);
}


#[tokio::test]
async fn definition_in_the_same_file() {
	let main = |text: &str| Some(("main.qw".to_string(), text.to_string()));
	let cases = [
		("pair", "pair"),
		("c", "c"),
		("pair.val", "val"),
		("pair.get", "get"),
		("all[0].step", "step"),
		("Counter::make", "make"),
		("Color::Green", "Green"),
		("Counter", "Counter"),
		("run", "run"),
	];
	for (typed, want) in cases {
		assert_eq!(definition(TYPES, None, typed).await, main(want), "{typed}");
	}
	assert_eq!(definition(TYPES, None, "nothing").await, None);
}

#[cfg(any(target_os = "linux", target_os = "android"))]
#[tokio::test]
async fn definition_in_libraries() {
	let conf = "name: \"t\"\nvers: \"0.1.0\"\ndesc: \"\"\n\ndeps: {\n  std: \"default\"\n}\n";
	let lib = |file: &str, text: &str| Some((file.to_string(), text.to_string()));

	let cases = [
		("s.len", lib("mod.qw", "len")),
		("String", lib("mod.qw", "String")),
		("String::new", lib("mod.qw", "new")),
		("o.is_some", lib("option.qw", "is_some")),
	];
	for (typed, want) in cases {
		assert_eq!(definition(LIBS, Some(conf), typed).await, want, "{typed}");
	}

	let (file, _) = definition(LIBS, Some(conf), "std").await.unwrap();
	assert_eq!(file, "lib.qw");
}


const HINTS: &str = r#"
$0
fun add(a: i32, b: i32) -> i32 {
	a + b
}

struct P {
	x: i32;
}

impl P {
	pub fun scale(&self, by: i32) -> i32 {
		by
	}
}

fun calc() -> i32 {
	let total = add(1, 2);
	let a = 5;
	let typed: i32 = add(a, total);
	let p = P { x: typed };
	var n = p.scale(4);
	n
}
"#;

/// The hints of the whole file, each written with the word it is attached to.
async fn hints(typed: &str) -> Vec<String> {
	let fx = Fixture::open(HINTS, None, 0, typed).await;
	let res = fx
		.service
		.inner()
		.inlay_hint(InlayHintParams {
			work_done_progress_params: Default::default(),
			text_document: TextDocumentIdentifier::new(fx.uri.clone()),
			range: Range::new(Position::new(0, 0), Position::new(1000, 0)),
		})
		.await
		.unwrap()
		.unwrap();

	let text = HINTS
		.replace("$0", typed)
		.lines()
		.map(str::to_string)
		.collect::<Vec<_>>();
	let is_word = |c: char| c.is_alphanumeric() || c == '_';
	res
		.into_iter()
		.map(|h| {
			let InlayHintLabel::String(label) = h.label else {
				unreachable!()
			};
			let line = &text[h.position.line as usize];
			let (head, tail) = line.split_at(h.position.character as usize);
			if h.kind == Some(InlayHintKind::TYPE) {
				let start = head.rfind(|c| !is_word(c)).map_or(0, |i| i + 1);
				format!("{}{label}", &head[start..])
			} else {
				let end = tail.find(|c| !is_word(c)).unwrap_or(tail.len());
				format!("{label}{}", &tail[..end])
			}
		})
		.collect()
}

#[tokio::test]
async fn hints_for_inferred_types_and_arguments() {
	let mut got = hints("").await;
	got.sort();
	let mut want = vec![
		"total: i32",
		"a: i32",
		"p: P",
		"n: i32",
		"a:1",
		"b:2",
		"b:total",
		"by:4",
	];
	want.sort();
	assert_eq!(got, want);
}

#[tokio::test]
async fn hints_follow_an_edit_above_them() {
	let mut got = hints("let broken = (").await;
	got.sort();
	assert!(got.iter().any(|h| h == "total: i32"), "{got:?}");
	assert!(got.iter().any(|h| h == "by:4"), "{got:?}");
}


/// Files on disk with the last of them open in the editor. `name` keeps tests apart.
struct Folder {
	service: LspService<Backend>,
	dir: std::path::PathBuf,
}

impl Drop for Folder {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.dir);
	}
}

impl Folder {
	async fn open(name: &str, files: &[(&str, &[u8])]) -> Self {
		let dir = std::env::temp_dir().join(format!("qw_lsp_{name}_{}", std::process::id()));
		for (rel, body) in files {
			let path = dir.join(rel);
			std::fs::create_dir_all(path.parent().unwrap()).unwrap();
			std::fs::write(path, body).unwrap();
		}
		let dir = dir.canonicalize().unwrap();

		let fx = Self {
			service: service(),
			dir,
		};
		*fx.service.inner().workspace_root.write().await = Some(fx.dir.clone());
		let (rel, body) = files.last().unwrap();
		let text = String::from_utf8_lossy(body).into_owned();
		fx.edit(rel, text).await;
		fx
	}

	fn uri(&self, rel: &str) -> Url {
		Url::from_file_path(self.dir.join(rel)).unwrap()
	}

	async fn edit(&self, rel: &str, text: String) {
		let text_document = TextDocumentItem::new(self.uri(rel), "qw".into(), 1, text);
		let params = DidOpenTextDocumentParams { text_document };
		self.service.inner().did_open(params).await;
	}

	/// Whether the last analysis ended and covered `rel`.
	async fn covers(&self, rel: &str) -> bool {
		let published = self.service.inner().published_files.read().await;
		published.contains(&self.uri(rel))
	}

	/// Whether the code was understood, so that requests get answers.
	async fn understood(&self) -> bool {
		self.service.inner().analysis.read().await.is_some()
	}
}

const MAIN: &[u8] = b"fun main() -> i32 { 0 }\n";
const CONF: &[u8] = b"name: \"t\"\ndesc: \"\"\nvers: \"0.1.0\"\n";

#[tokio::test]
async fn a_file_without_a_project_stands_alone() {
	let fx = Folder::open("alone", &[("a.qw", MAIN)]).await;
	assert!(fx.covers("a.qw").await && fx.understood().await);
}

#[tokio::test]
async fn a_conf_without_an_entry_file() {
	let fx = Folder::open("no_entry", &[("qw.conf", CONF), ("a.qw", MAIN)]).await;
	assert!(fx.covers("a.qw").await && fx.understood().await);
	fx.service.inner().initialized(InitializedParams {}).await;
}

#[tokio::test]
async fn the_nearest_project_is_used() {
	let files: &[(&str, &[u8])] = &[
		("src/main.qw", MAIN),
		("sub/qw.conf", CONF),
		("sub/src/b.qw", b"pub fun b() {}\n"),
		("sub/src/lib.qw", b"pub mod b;\n"),
	];
	let fx = Folder::open("nearest", files).await;
	assert!(fx.covers("sub/src/b.qw").await && !fx.covers("src/main.qw").await);
}

#[tokio::test]
async fn an_entry_file_deleted_while_open() {
	let fx = Folder::open("deleted", &[("src/main.qw", MAIN)]).await;
	std::fs::remove_file(fx.dir.join("src/main.qw")).unwrap();
	fx.edit("src/main.qw", "fun main() -> i32 { 1 }\n".into())
		.await;
	assert!(fx.covers("src/main.qw").await);

	let text_document = TextDocumentIdentifier::new(fx.uri("src/main.qw"));
	let params = DidCloseTextDocumentParams { text_document };
	fx.service.inner().did_close(params).await;
	assert!(!fx.covers("src/main.qw").await);
}

#[tokio::test]
async fn modules_that_load_each_other() {
	let files: &[(&str, &[u8])] = &[
		("src/a.qw", b"mod b;\n"),
		("src/b.qw", b"mod a;\n"),
		("src/main.qw", b"mod a;\nmod main;\nfun main() -> i32 { 0 }\n"),
	];
	let fx = Folder::open("cycle", files).await;
	assert!(fx.covers("src/main.qw").await && fx.covers("src/b.qw").await);
}

#[tokio::test]
async fn a_module_file_that_is_not_utf8() {
	let files: &[(&str, &[u8])] = &[
		("src/a.qw", b"fun \xff\xfe() {}\n"),
		("src/main.qw", b"mod a;\nfun main() -> i32 { 0 }\n"),
	];
	let fx = Folder::open("utf8", files).await;
	assert!(fx.covers("src/main.qw").await && fx.covers("src/a.qw").await);
}

#[tokio::test]
async fn deeply_nested_code() {
	let blocks = format!("{}0{}", "{".repeat(3000), "}".repeat(3000));
	let sum = vec!["1"; 5000].join(" + ");
	for (name, body) in [("blocks", blocks), ("sum", sum)] {
		let src = format!("fun main() -> i32 {{ {body} }}\n");
		let fx = Folder::open(name, &[("src/main.qw", src.as_bytes())]).await;
		assert!(fx.covers("src/main.qw").await, "{name}");
	}
}

#[tokio::test]
async fn the_variables_around_a_closure() {
	let src = "fun main() -> i32 { let used = 1; let idle = 2; let f = |arg: i32| { $0 arg + used }; f(1) }\n";
	let got = complete_in(src, None, 0, "").await.unwrap();
	for name in ["arg", "used", "idle"] {
		assert!(got.contains(name), "{name}");
	}
}
