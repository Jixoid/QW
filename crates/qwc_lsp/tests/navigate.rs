// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::sync::{Arc, OnceLock};
use tower_lsp::lsp_types::request::{GotoImplementationParams, GotoTypeDefinitionParams};
use tower_lsp::lsp_types::*;
use tower_lsp::{LanguageServer, LspService};

use qwc_lsp::{AnalysisState, Backend, CoreUnit};


fn core() -> Arc<CoreUnit> {
	static CORE: OnceLock<Arc<CoreUnit>> = OnceLock::new();
	CORE
		.get_or_init(|| {
			let libs = concat!(env!("CARGO_MANIFEST_DIR"), "/../../libs");
			for (var, lib) in [("QW_CORE", "core"), ("QW_SYS", "sys"), ("QW_STD", "std")] {
				// SAFETY: set once, before any test reads the environment.
				unsafe { std::env::set_var(var, format!("{libs}/{lib}")) };
			}
			Arc::new(CoreUnit::new().unwrap())
		})
		.clone()
}


/// A project on the disk, its files open in the server.
struct Project {
	service: LspService<Backend>,
	dir: std::path::PathBuf,
}

impl Drop for Project {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.dir);
	}
}

impl Project {
	async fn open(name: &str, files: &[(&str, &str)]) -> Self {
		let dir = std::env::temp_dir().join(format!("qw_nav_{name}_{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		for (rel, body) in files {
			let path = dir.join(rel);
			std::fs::create_dir_all(path.parent().unwrap()).unwrap();
			std::fs::write(path, body).unwrap();
		}
		let core = core();
		let (service, _socket) = LspService::new(|client| Backend::new(client, core));
		let dir = dir.canonicalize().unwrap();
		let this = Self { service, dir };
		for (rel, body) in files.iter().filter(|(rel, _)| rel.ends_with(".qw")) {
			let item = TextDocumentItem::new(this.uri(rel), "qw".into(), 1, body.to_string());
			let params = DidOpenTextDocumentParams {
				text_document: item,
			};
			this.server().did_open(params).await;
		}
		this
	}

	fn server(&self) -> &Backend {
		self.service.inner()
	}

	fn uri(&self, rel: &str) -> Url {
		Url::from_file_path(self.dir.join(rel)).unwrap()
	}

	fn text(&self, rel: &str) -> String {
		std::fs::read_to_string(self.dir.join(rel)).unwrap()
	}

	/// The place of the `nth` word `mark` in `rel`.
	fn at(&self, rel: &str, mark: &str, nth: usize) -> TextDocumentPositionParams {
		let text = self.text(rel);
		let is_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
		let (off, _) = text
			.match_indices(mark)
			.filter(|&(at, _)| !is_word(text[..at].chars().next_back()))
			.filter(|&(at, _)| !is_word(text[at + mark.len()..].chars().next()))
			.nth(nth)
			.unwrap_or_else(|| panic!("no `{mark}` {nth} in {rel}"));
		let line = text[..off].matches('\n').count() as u32;
		let col = off - text[..off].rfind('\n').map_or(0, |at| at + 1);
		TextDocumentPositionParams::new(
			TextDocumentIdentifier::new(self.uri(rel)),
			Position::new(line, col as u32),
		)
	}

	/// `file:line` of a place, the lines counted from 1.
	fn show(&self, at: &Location) -> String {
		let path = at.uri.to_file_path().unwrap();
		let name = path.file_name().unwrap().to_string_lossy().into_owned();
		format!("{name}:{}", at.range.start.line + 1)
	}

	async fn references(&self, rel: &str, mark: &str, nth: usize) -> Vec<String> {
		let params = ReferenceParams {
			text_document_position: self.at(rel, mark, nth),
			work_done_progress_params: Default::default(),
			partial_result_params: Default::default(),
			context: ReferenceContext {
				include_declaration: true,
			},
		};
		let found = self.server().references(params).await.unwrap();
		let found = found.unwrap_or_default();
		found.iter().map(|at| self.show(at)).collect()
	}

	/// The files after a renaming, or why it is refused.
	async fn rename(
		&self,
		rel: &str,
		mark: &str,
		nth: usize,
		new: &str,
	) -> Result<Vec<(String, String)>, String> {
		let params = RenameParams {
			text_document_position: self.at(rel, mark, nth),
			new_name: new.into(),
			work_done_progress_params: Default::default(),
		};
		let edit = self.server().rename(params).await;
		let changes = edit.map_err(|e| e.message.into_owned())?.unwrap().changes;
		let mut out = vec![];
		for (uri, mut edits) in changes.unwrap() {
			let path = uri.to_file_path().unwrap();
			let mut lines: Vec<String> = std::fs::read_to_string(&path)
				.unwrap()
				.lines()
				.map(str::to_string)
				.collect();
			edits.sort_by_key(|edit| std::cmp::Reverse(edit.range.start));
			for edit in edits {
				let line = &mut lines[edit.range.start.line as usize];
				let (start, end) = (edit.range.start.character, edit.range.end.character);
				line.replace_range(start as usize..end as usize, &edit.new_text);
			}
			let name = path.file_name().unwrap().to_string_lossy().into_owned();
			out.push((name, lines.join("\n") + "\n"));
		}
		out.sort();
		Ok(out)
	}

	/// Renames, and holds that exactly the words `mark` became `new`.
	async fn renames_all(&self, rel: &str, mark: &str, nth: usize, new: &str) {
		let files = self.rename(rel, mark, nth, new).await.unwrap();
		assert!(!files.is_empty());
		for (name, text) in files {
			let dir = self.dir.join("src");
			let old = std::fs::read_to_string(dir.join(&name)).unwrap();
			assert_eq!(text, old.replace(mark, new), "{name}");
		}
	}
}


const MAIN: &str = r#"mod shape;
use shape::{Area, Square, Color as Paint};
use shape::unit as one;

/// Twice the area.
///
/// Of any shape.
fun twice(target: &Square) -> i32 {
	let area = target.area();
	area + target.area()
}

generic<T> reqs T: Area {
	fun measure(it: &T) -> i32 { it.area() }
}

fun main() -> i32 {
	var square = Square { side: 3 };
	square.side = 4;
	let paint = Paint::Red;
	let add = |amount: i32| { amount + square.side };
	match paint {
		Paint::Red => {},
		Paint::Green => {},
	}
	twice(square.&) + measure(square.&) + add(1) + one().side + shape::unit().side
}
"#;

const SHAPE: &str = r#"pub trait Area {
	fun area(&self) -> i32;
}

pub variant Color { Red, Green }

pub struct Square { pub side: i32; }

impl Square: Area {
	pub fun area(&self) -> i32 { ret self.side * self.side; }
}

pub struct Dot {}

impl Dot: Area {
	pub fun area(&self) -> i32 { ret 0; }
}

pub fun unit() -> Square { ret Square { side: 1 }; }
"#;

async fn shapes(name: &str) -> Project {
	let files = [("src/main.qw", MAIN), ("src/shape.qw", SHAPE)];
	let project = Project::open(name, &files).await;
	assert!(project.server().understood().await);
	project
}


#[tokio::test]
async fn references_of_every_kind() {
	let it = shapes("refs").await;
	let main = "src/main.qw";
	let shape = "src/shape.qw";

	let side = it.references(main, "side", 0).await;
	let want = [
		"main.qw:18", "main.qw:19", "main.qw:21", "main.qw:26", "main.qw:26", "shape.qw:7",
		"shape.qw:10", "shape.qw:10", "shape.qw:19",
	];
	assert_eq!(side, want);

	// A trait's method is one thing with those of its impls and the calls through a requirement.
	let area = ["main.qw:9", "main.qw:10", "main.qw:14", "shape.qw:2", "shape.qw:10", "shape.qw:16"];
	assert_eq!(it.references(shape, "area", 0).await, area);
	assert_eq!(it.references(shape, "area", 2).await, area);
	assert_eq!(it.references(main, "area", 2).await, area);

	// The local of the same name is another thing.
	assert_eq!(it.references(main, "area", 1).await, ["main.qw:9", "main.qw:10"]);
}

#[tokio::test]
async fn renaming_changes_exactly_the_thing() {
	let it = shapes("rename").await;
	it.renames_all("src/main.qw", "twice", 0, "double").await;
	it.renames_all("src/main.qw", "square", 1, "quad").await;
	it.renames_all("src/shape.qw", "Square", 0, "Quad").await;
	it.renames_all("src/main.qw", "side", 0, "edge").await;
	it.renames_all("src/main.qw", "amount", 0, "by").await;
	it.renames_all("src/main.qw", "Green", 0, "Blue").await;
	it.renames_all("src/main.qw", "target", 0, "it").await;
	it.renames_all("src/shape.qw", "unit", 0, "small").await;
	it.renames_all("src/shape.qw", "Area", 0, "Surface").await;

	let files = it.rename("src/shape.qw", "area", 0, "surface").await.unwrap();
	let main = &files[0].1;
	assert!(main.contains("let area = target.surface();") && main.contains("area + target.surface()"));
	assert!(main.contains("it.surface()"));
	assert_eq!(files[1].1, SHAPE.replace("area", "surface"));
}

#[tokio::test]
async fn renaming_that_would_break_the_code() {
	let it = shapes("refused").await;
	let main = "src/main.qw";
	for (mark, new) in [("twice", "main"), ("square", "paint"), ("side", "ret"), ("side", "a b")] {
		assert!(it.rename(main, mark, 0, new).await.is_err(), "{mark} -> {new}");
	}
	// Another name of the thing, a file, and something of another crate.
	assert!(it.rename(main, "Paint", 1, "Hue").await.is_err());
	assert!(it.rename("src/main.qw", "shape", 0, "form").await.is_err());
	assert!(it.rename(main, "i32", 0, "int").await.is_err());
}

#[tokio::test]
async fn default_methods_are_those_of_the_trait() {
	let src = "trait One { fun one(&self) -> i32 { 1 } }\n\
		generic<T> { trait Two { fun two(&self, of: T) -> T { of } } }\n\
		struct S {}\nimpl S: One {}\nimpl S: Two<i32> {}\n\
		generic<T> { struct G { v: T; }\n impl G<T>: One {}\n\
		impl G<T> { fun both(&self) -> i32 { self.one() } } }\n\
		fun main() -> i32 { let s = S {}; s.one() + s.two(2) + G::<i32> { v: 1 }.both() }\n";
	let it = Project::open("defaults", &[("src/main.qw", src)]).await;
	let main = "src/main.qw";
	assert_eq!(it.references(main, "one", 0).await, ["main.qw:1", "main.qw:8", "main.qw:9"]);
	assert_eq!(it.references(main, "two", 1).await, ["main.qw:2", "main.qw:9"]);
	it.renames_all(main, "one", 1, "first").await;
	assert!(it.rename(main, "self", 1, "this").await.is_err());
}

#[tokio::test]
async fn renaming_in_code_with_errors() {
	let src = "fun used() -> i32 { 1 }\nfun other() -> i32 { let bad: bool = 1; used() }\n\
		fun fine() -> i32 { let own = 1; own }\nfun main() -> i32 { used() }\n";
	let it = Project::open("errors", &[("src/main.qw", src)]).await;
	let why = it.rename("src/main.qw", "used", 0, "taken").await.unwrap_err();
	assert!(why.contains("main.qw:2"), "{why}");
	it.renames_all("src/main.qw", "own", 0, "mine").await;
}

#[tokio::test]
async fn highlights_stay_in_the_file() {
	let it = shapes("marks").await;
	let params = DocumentHighlightParams {
		text_document_position_params: it.at("src/main.qw", "square", 0),
		work_done_progress_params: Default::default(),
		partial_result_params: Default::default(),
	};
	let marks = it.server().document_highlight(params).await.unwrap();
	assert_eq!(marks.unwrap().len(), 5);
}

#[tokio::test]
async fn types_and_implementations() {
	let it = shapes("types").await;
	let params = GotoTypeDefinitionParams {
		text_document_position_params: it.at("src/main.qw", "square", 1),
		work_done_progress_params: Default::default(),
		partial_result_params: Default::default(),
	};
	let found = it.server().goto_type_definition(params).await.unwrap();
	let Some(GotoDefinitionResponse::Scalar(at)) = found else {
		panic!()
	};
	assert_eq!(it.show(&at), "shape.qw:7");

	for (mark, want) in [
		("Area", ["shape.qw:9", "shape.qw:15"].as_slice()),
		("area", &["shape.qw:10", "shape.qw:16"]),
		("Square", &["shape.qw:9"]),
	] {
		let params = GotoImplementationParams {
			text_document_position_params: it.at("src/shape.qw", mark, 0),
			work_done_progress_params: Default::default(),
			partial_result_params: Default::default(),
		};
		let found = it.server().goto_implementation(params).await.unwrap();
		let Some(GotoDefinitionResponse::Array(all)) = found else {
			panic!()
		};
		let all: Vec<_> = all.iter().map(|at| it.show(at)).collect();
		assert_eq!(all, want, "{mark}");
	}
}

#[tokio::test]
async fn hover_has_the_documentation() {
	let it = shapes("docs").await;
	let hover = async |mark: &str, nth: usize| {
		let params = HoverParams {
			text_document_position_params: it.at("src/main.qw", mark, nth),
			work_done_progress_params: Default::default(),
		};
		let HoverContents::Markup(text) = it.server().hover(params).await.unwrap().unwrap().contents
		else {
			panic!()
		};
		text.value
	};
	let twice = hover("twice", 1).await;
	assert!(twice.contains("fun twice(target: &Square) -> i32"), "{twice}");
	assert!(twice.contains("Twice the area.\n\nOf any shape."), "{twice}");
	assert!(hover("amount", 1).await.contains("amount: i32"));
	assert!(hover("one", 1).await.contains("fun unit() -> Square"));
}

#[tokio::test]
async fn tests_are_analysed_too() {
	let src = "![cfg(test)]\nfun one() -> i32 { 1 }\n\n![test]\nfun adds() { let sum = one() + 1; }\n";
	let it = Project::open("tests", &[("src/lib.qw", src)]).await;
	let found = it.references("src/lib.qw", "one", 0).await;
	assert_eq!(found.len(), 2, "{found:?}");
}

#[tokio::test]
async fn outline_and_search() {
	let it = shapes("outline").await;
	let params = DocumentSymbolParams {
		text_document: TextDocumentIdentifier::new(it.uri("src/shape.qw")),
		work_done_progress_params: Default::default(),
		partial_result_params: Default::default(),
	};
	let found = it.server().document_symbol(params).await.unwrap();
	let Some(DocumentSymbolResponse::Nested(tree)) = found else {
		panic!()
	};
	let show = |it: &DocumentSymbol| {
		assert!(it.range.start <= it.selection_range.start && it.selection_range.end <= it.range.end);
		let inside = it.children.iter().flatten().map(|it| it.name.as_str());
		format!("{}({})", it.name, inside.collect::<Vec<_>>().join(" "))
	};
	let tree: Vec<_> = tree.iter().map(show).collect();
	let want = [
		"Area(area)", "Color(Red Green)", "Square(side)", "impl Square: Area(area)", "Dot()",
		"impl Dot: Area(area)", "unit()",
	];
	assert_eq!(tree, want);

	let params = WorkspaceSymbolParams {
		query: "sqr".into(),
		..Default::default()
	};
	let found = it.server().symbol(params).await.unwrap().unwrap();
	assert_eq!(found[0].name, "Square");
	assert!(found.iter().all(|it| it.name != "twice"));
}

#[tokio::test]
async fn calls_in_both_directions() {
	let it = shapes("calls").await;
	let params = CallHierarchyPrepareParams {
		text_document_position_params: it.at("src/main.qw", "twice", 0),
		work_done_progress_params: Default::default(),
	};
	let item = it.server().prepare_call_hierarchy(params).await.unwrap().unwrap().remove(0);
	assert_eq!(item.name, "twice");

	let params = CallHierarchyIncomingCallsParams {
		item: item.clone(),
		work_done_progress_params: Default::default(),
		partial_result_params: Default::default(),
	};
	let calls = it.server().incoming_calls(params).await.unwrap().unwrap();
	let from: Vec<_> = calls.iter().map(|call| call.from.name.as_str()).collect();
	assert_eq!(from, ["main"]);

	let params = CallHierarchyOutgoingCallsParams {
		item,
		work_done_progress_params: Default::default(),
		partial_result_params: Default::default(),
	};
	let calls = it.server().outgoing_calls(params).await.unwrap().unwrap();
	assert_eq!(calls.len(), 1);
	assert_eq!((calls[0].to.name.as_str(), calls[0].from_ranges.len()), ("area", 2));
}

/// The words of `rel` with the kinds they are colored as.
async fn colors(it: &Project, rel: &str, text: &str) -> Vec<(String, SemanticTokenType)> {
	let params = SemanticTokensParams {
		text_document: TextDocumentIdentifier::new(it.uri(rel)),
		work_done_progress_params: Default::default(),
		partial_result_params: Default::default(),
	};
	let found = it.server().semantic_tokens_full(params).await.unwrap();
	let Some(SemanticTokensResult::Tokens(tokens)) = found else {
		panic!()
	};
	let lines: Vec<&str> = text.lines().collect();
	let (mut line, mut col) = (0, 0);
	let word = |token: &SemanticToken| {
		if token.delta_line > 0 {
			col = 0;
		}
		line += token.delta_line as usize;
		col += token.delta_start as usize;
		let word = &lines[line][col..col + token.length as usize];
		(word.to_string(), AnalysisState::TOKENS[token.token_type as usize].clone())
	};
	tokens.data.iter().map(word).collect()
}

#[tokio::test]
async fn words_are_colored_by_what_they_are() {
	let it = shapes("colors").await;
	let got = colors(&it, "src/main.qw", MAIN).await;
	for (word, kind) in [
		("shape", SemanticTokenType::NAMESPACE),
		("Area", SemanticTokenType::INTERFACE),
		("Square", SemanticTokenType::STRUCT),
		("Paint", SemanticTokenType::ENUM),
		("Red", SemanticTokenType::ENUM_MEMBER),
		("twice", SemanticTokenType::FUNCTION),
		("one", SemanticTokenType::FUNCTION),
		("target", SemanticTokenType::PARAMETER),
		("square", SemanticTokenType::VARIABLE),
		("side", SemanticTokenType::PROPERTY),
		("T", SemanticTokenType::TYPE_PARAMETER),
	] {
		let mut kinds = got.iter().filter(|(it, _)| it == word).map(|(_, kind)| kind);
		assert!(kinds.clone().count() > 0 && kinds.all(|it| *it == kind), "{word}: {got:?}");
	}
}

#[tokio::test]
async fn formatting_the_document() {
	let src = "// é\nfun  main( )->i32{\n1 }";
	let files = [("src/main.qw", src), ("src/broken.qw", "fun f( {")];
	let it = Project::open("format", &files).await;
	let edits = async |rel: &str| {
		let params = DocumentFormattingParams {
			text_document: TextDocumentIdentifier::new(it.uri(rel)),
			options: Default::default(),
			work_done_progress_params: Default::default(),
		};
		it.server().formatting(params).await.unwrap()
	};
	let found = edits("src/main.qw").await.unwrap();
	assert_eq!(found[0].new_text, "// é\nfun main() -> i32 {\n\t1\n}\n");
	assert_eq!(found[0].range.end, Position::new(2, 3));
	assert!(edits("src/broken.qw").await.is_none());
}

#[tokio::test]
async fn folds_and_selections() {
	let src = "use core::ops;\nuse core::marker;\n\n// one\n// two\nfun main() -> i32 {\n\tlet a = (1 + 2);\n\ta\n}\n";
	let it = Project::open("folds", &[("src/main.qw", src)]).await;
	let params = FoldingRangeParams {
		text_document: TextDocumentIdentifier::new(it.uri("src/main.qw")),
		work_done_progress_params: Default::default(),
		partial_result_params: Default::default(),
	};
	let folds = it.server().folding_range(params).await.unwrap().unwrap();
	let folds: Vec<_> = folds.iter().map(|it| (it.start_line, it.end_line)).collect();
	assert_eq!(folds, [(5, 7), (0, 1), (3, 4)]);

	let params = SelectionRangeParams {
		text_document: TextDocumentIdentifier::new(it.uri("src/main.qw")),
		positions: vec![Position::new(6, 10)],
		work_done_progress_params: Default::default(),
		partial_result_params: Default::default(),
	};
	let found = it.server().selection_range(params).await.unwrap().unwrap().remove(0);
	let mut around = vec![];
	let mut next = Some(Box::new(found));
	while let Some(it) = next {
		around.push(it.range);
		next = it.parent;
	}
	let cols: Vec<_> = around.iter().take(4).map(|it| (it.start.character, it.end.character)).collect();
	assert_eq!(cols, [(10, 11), (10, 15), (9, 16), (1, 16)]);
	assert_eq!(around.last().unwrap().start, Position::new(0, 0));
}

#[tokio::test]
async fn edits_come_in_pieces() {
	let it = shapes("pieces").await;
	let change = |line: u32, from: u32, to: u32, text: &str| TextDocumentContentChangeEvent {
		range: Some(Range::new(Position::new(line, from), Position::new(line, to))),
		range_length: None,
		text: text.into(),
	};
	// A new line above, then the function under it renamed by hand.
	let changes = vec![change(0, 0, 0, "// ışık\n"), change(8, 4, 9, "both"), change(26, 1, 6, "both")];
	let params = DidChangeTextDocumentParams {
		text_document: VersionedTextDocumentIdentifier::new(it.uri("src/main.qw"), 2),
		content_changes: changes,
	};
	it.server().did_change(params).await;
	let text = format!("// ışık\n{}", MAIN.replace("twice", "both"));
	let got = colors(&it, "src/main.qw", &text).await;
	let both = got.iter().filter(|(word, kind)| word == "both" && *kind == SemanticTokenType::FUNCTION);
	assert_eq!(both.count(), 2, "{got:?}");
}

#[tokio::test]
async fn colors_hold_while_the_code_is_broken() {
	let it = shapes("broken").await;
	let text = MAIN.replace("fun main() -> i32 {", "fun main() -> i32 { let = ;");
	let params = DidChangeTextDocumentParams {
		text_document: VersionedTextDocumentIdentifier::new(it.uri("src/main.qw"), 2),
		content_changes: vec![TextDocumentContentChangeEvent {
			range: None,
			range_length: None,
			text: text.clone(),
		}],
	};
	it.server().did_change(params).await;
	let got = colors(&it, "src/main.qw", &text).await;
	let color = |word: &str| got.iter().filter(|(it, _)| it == word).count();
	assert_eq!((color("twice"), color("square")), (2, 5), "{got:?}");
}

#[tokio::test]
async fn a_library_is_analysed_with_its_dependents() {
	let conf = |name: &str, deps: &str| {
		format!("name: \"{name}\"\ndesc: \"\"\nvers: \"0.1.0\"\ndeps: {{\n{deps}}}\n")
	};
	let (base, mid) = (conf("base", ""), conf("mid", "\tbase: { path: \"../base\" }\n"));
	let app = conf("app", "\tmid: { path: \"../mid\" }\n");
	let files = [
		("base/qw.conf", base.as_str()),
		("mid/qw.conf", &mid),
		("app/qw.conf", &app),
		("base/src/lib.qw", "pub struct Num { pub v: i32; }\nimpl Num { pub fun get(&self) -> i32 { ret self.v; } }\n"),
		("mid/src/lib.qw", "pub fun num() -> base::Num { ret base::Num { v: 1 }; }\n"),
		("app/src/main.qw", "fun main() -> i32 { let n = mid::num(); n.get() }\n"),
	];
	let it = Project::open("libs", &files).await;

	// `app` cannot name `base`, but its types and their methods are there.
	let params = GotoDefinitionParams {
		text_document_position_params: it.at("app/src/main.qw", "get", 0),
		work_done_progress_params: Default::default(),
		partial_result_params: Default::default(),
	};
	let found = it.server().goto_definition(params).await.unwrap();
	let Some(GotoDefinitionResponse::Scalar(at)) = found else {
		panic!()
	};
	assert!(at.uri.path().ends_with("base/src/lib.qw"), "{}", at.uri);

	// A document changed on the disk reaches the projects made of it.
	let path = it.dir.join("mid/src/lib.qw");
	let close = DidCloseTextDocumentParams {
		text_document: TextDocumentIdentifier::new(it.uri("mid/src/lib.qw")),
	};
	it.server().did_close(close).await;
	std::fs::write(path, "/// One.\npub fun num() -> base::Num { ret base::Num { v: 1 }; }\n").unwrap();
	let change = FileEvent::new(it.uri("mid/src/lib.qw"), FileChangeType::CHANGED);
	let params = DidChangeWatchedFilesParams {
		changes: vec![change],
	};
	it.server().did_change_watched_files(params).await;
	let params = HoverParams {
		text_document_position_params: it.at("app/src/main.qw", "num", 0),
		work_done_progress_params: Default::default(),
	};
	let hover = it.server().hover(params).await.unwrap().unwrap();
	assert!(format!("{hover:?}").contains("One."), "{hover:?}");
}

#[test]
fn the_grammar_has_every_keyword() {
	let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../lsp/syntaxes/qw.tmLanguage.json");
	let grammar = std::fs::read_to_string(path).unwrap();
	for word in qwc_lexer::Lexer::KEYWORDS {
		let found = ["(", "|"].iter().any(|before| {
			[")", "|"].iter().any(|after| grammar.contains(&format!("{before}{word}{after}")))
		});
		assert!(found, "{word}");
	}
}
