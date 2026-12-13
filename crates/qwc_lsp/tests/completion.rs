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
					concat!(env!("CARGO_MANIFEST_DIR"), "/../../core"),
				);
				std::env::set_var("QW_SYS", concat!(env!("CARGO_MANIFEST_DIR"), "/../../sys"));
				std::env::set_var("QW_STD", concat!(env!("CARGO_MANIFEST_DIR"), "/../../std"));
			}
			Arc::new(CoreUnit::new().unwrap())
		})
		.clone()
}


async fn complete(mark: u8, typed: &str) -> Option<HashSet<String>> {
	complete_in(None, mark, typed).await
}


/// Opens `SRC` with every marker but `$<mark>` removed, then edits the cursor line to `typed`
/// and asks for completions there; `conf` becomes the project's `qw.conf`.
async fn complete_in(conf: Option<&str>, mark: u8, typed: &str) -> Option<HashSet<String>> {
	let core = core();
	static ID: AtomicU32 = AtomicU32::new(0);
	let dir = std::env::temp_dir().join(format!(
		"qw_lsp_{}_{}",
		std::process::id(),
		ID.fetch_add(1, Ordering::Relaxed)
	));
	std::fs::create_dir_all(dir.join("src")).unwrap();

	let marker = format!("${mark}");
	let mut clean = SRC.to_string();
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

	if let Some(conf) = conf {
		std::fs::write(dir.join("qw.conf"), conf).unwrap();
	}
	let main = dir.join("src/main.qw");
	std::fs::write(&main, &valid).unwrap();
	let uri = Url::from_file_path(&main).unwrap();

	let (service, _socket) = LspService::new(|client| Backend {
		client,
		vfs: Arc::new(RwLock::new(Vfs::new())),
		analysis: Arc::new(RwLock::new(None)),
		core,
		workspace_root: Arc::new(RwLock::new(None)),
		published_files: Arc::new(RwLock::new(HashSet::new())),
	});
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

	let res = backend
		.completion(CompletionParams {
			text_document_position: TextDocumentPositionParams::new(
				TextDocumentIdentifier::new(uri),
				Position::new(line, col + typed.len() as u32),
			),
			work_done_progress_params: Default::default(),
			partial_result_params: Default::default(),
			context: None,
		})
		.await
		.unwrap();

	let _ = std::fs::remove_dir_all(&dir);

	match res? {
		CompletionResponse::Array(items) => Some(items.into_iter().map(|i| i.label).collect()),
		CompletionResponse::List(list) => Some(list.items.into_iter().map(|i| i.label).collect()),
	}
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
async fn member_access_waits_for_types() {
	let got = complete(0, "first.").await.unwrap();
	assert!(got.is_empty());
}

#[tokio::test]
async fn dependency_of_a_dependency_resolves() {
	let conf = "name: \"t\"\nvers: \"0.1.0\"\ndesc: \"\"\n\ndeps: {\n  std: \"default\"\n}\n";
	let got = complete_in(Some(conf), 0, "std::").await.unwrap();
	assert!(got.contains("alloc"), "{got:?}");
}
