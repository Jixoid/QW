// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;
use serde_json::{Value, json};


/// The server as an editor runs it, over its standard input and output.
struct Editor {
	server: Child,
	inbox: Receiver<Value>,
	dir: PathBuf,
}

impl Drop for Editor {
	fn drop(&mut self) {
		let _ = self.server.kill();
		let _ = self.server.wait();
		let _ = std::fs::remove_dir_all(&self.dir);
	}
}

impl Editor {
	fn start(name: &str, files: &[(&str, &str)]) -> Self {
		Self::start_with(name, files, |_| Value::Null)
	}

	/// `options` makes the `initializationOptions` for the folder with the files.
	fn start_with(name: &str, files: &[(&str, &str)], options: impl Fn(&std::path::Path) -> Value) -> Self {
		let dir = std::env::temp_dir().join(format!("qw_wire_{name}_{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		for (rel, body) in files {
			let path = dir.join(rel);
			std::fs::create_dir_all(path.parent().unwrap()).unwrap();
			std::fs::write(path, body).unwrap();
		}
		let core = concat!(env!("CARGO_MANIFEST_DIR"), "/../../libs/core");
		let mut server = Command::new(env!("CARGO_BIN_EXE_qw-lsp"))
			.env("QW_CORE", core)
			.stdin(Stdio::piped())
			.stdout(Stdio::piped())
			.spawn()
			.unwrap();

		let mut out = BufReader::new(server.stdout.take().unwrap());
		let (send, inbox) = channel();
		std::thread::spawn(move || {
			let mut head = String::new();
			while out.read_line(&mut head).is_ok_and(|len| len > 0) {
				if !head.ends_with("\r\n\r\n") {
					continue;
				}
				let len = head.lines().find_map(|line| line.strip_prefix("Content-Length: "));
				let mut body = vec![0; len.unwrap().parse().unwrap()];
				out.read_exact(&mut body).unwrap();
				if send.send(serde_json::from_slice(&body).unwrap()).is_err() {
					return;
				}
				head.clear();
			}
		});

		let dir = dir.canonicalize().unwrap();
		let mut this = Self { server, inbox, dir };
		let options = options(&this.dir);
		let params = json!({ "capabilities": {}, "initializationOptions": options });
		this.send(json!({ "id": 1, "method": "initialize", "params": params }));
		this.wait(|it| it["id"] == 1);
		this.send(json!({ "method": "initialized", "params": {} }));
		this
	}

	fn send(&mut self, mut message: Value) {
		message["jsonrpc"] = json!("2.0");
		let body = message.to_string();
		let input = self.server.stdin.as_mut().unwrap();
		write!(input, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
		input.flush().unwrap();
	}

	/// All messages up to the one `is_it` accepts.
	fn wait(&self, is_it: impl Fn(&Value) -> bool) -> Vec<Value> {
		let mut got = vec![];
		loop {
			got.push(self.inbox.recv_timeout(Duration::from_secs(60)).unwrap());
			if is_it(got.last().unwrap()) {
				return got;
			}
		}
	}

	fn uri(&self, rel: &str) -> String {
		tower_lsp::lsp_types::Url::from_file_path(self.dir.join(rel)).unwrap().into()
	}

	/// What is shown in each file, in order, until the diagnostics of `last` come.
	fn shown_until(&self, last: &str) -> Vec<(String, usize)> {
		let last = self.uri(last);
		let is_it = |it: &Value| it["params"]["uri"] == last.as_str();
		let shown = |it: Value| {
			let count = it["params"]["diagnostics"].as_array()?.len();
			Some((it["params"]["uri"].as_str()?.to_string(), count))
		};
		self.wait(is_it).into_iter().filter_map(shown).collect()
	}

	fn open(&mut self, rel: &str) {
		let text = std::fs::read_to_string(self.dir.join(rel)).unwrap();
		let doc = json!({ "uri": self.uri(rel), "languageId": "qw", "version": 1, "text": text });
		self.send(json!({ "method": "textDocument/didOpen", "params": { "textDocument": doc } }));
	}

	fn change(&mut self, rel: &str, text: &str) {
		let doc = json!({ "uri": self.uri(rel), "version": 2 });
		let params = json!({ "textDocument": doc, "contentChanges": [{ "text": text }] });
		self.send(json!({ "method": "textDocument/didChange", "params": params }));
	}
}


#[test]
fn a_library_open_with_its_user() {
	let conf = |name: &str, deps: &str| {
		format!("name: \"{name}\"\ndesc: \"\"\nvers: \"0.1.0\"\ndeps: {{ {deps} }}\n")
	};
	let (base, app) = (conf("base", ""), conf("app", "base: { path: \"../base\" }"));
	let files = [
		("base/qw.conf", base.as_str()),
		("app/qw.conf", &app),
		("base/src/lib.qw", "pub fun num() -> i32 { ret 1; }\n"),
		("app/src/main.qw", "fun main() -> i32 { base::num() }\n"),
	];
	let mut editor = Editor::start("libs", &files);
	editor.open("base/src/lib.qw");
	editor.shown_until("base/src/lib.qw");
	editor.open("app/src/main.qw");
	editor.shown_until("app/src/main.qw");

	// A warning only the library's own analysis finds; then an error in the program using it.
	let library = editor.uri("base/src/lib.qw");
	editor.change("base/src/lib.qw", "pub fun num() -> i32 { ret 1; ret 2; }\n");
	let shown = editor.shown_until("app/src/main.qw");
	let of_library: Vec<_> = shown.iter().filter(|(uri, _)| *uri == library).collect();
	assert_eq!(of_library, [&(library.clone(), 1)]);
	assert_eq!(shown.last().unwrap().1, 0);

	editor.change("base/src/lib.qw", "pub fun other() -> i32 { ret 1; }\n");
	let shown = editor.shown_until("app/src/main.qw");
	assert!(shown.contains(&(library, 0)), "{shown:?}");
	assert_eq!(shown.last().unwrap().1, 1);
	assert!(shown.iter().all(|(uri, _)| !uri.contains("..")));
}

#[test]
fn a_file_without_a_project_is_compiled_with_what_the_editor_names() {
	let files = [
		("libs/engine/src/lib.qw", "pub fun jump() -> i32 { ret 1; }\n"),
		("libs/shade/src/lib.qw", "use core::gpu::*;\npub fun light(uv: vec2) -> f32 { ret uv.x; }\n"),
		("a.qw", "use engine::*;\npub fun f() -> i32 { ret jump(); }\n"),
		("b.qw", "use core::gpu::*;\nuse engine::light;\n![fragment]\npub fun paint(![loc = 0] uv: vec2) -> ![loc = 0] vec4 { ret vec4::new(uv.x, uv.y, light(uv), 1.0); }\n"),
	];
	let options = |dir: &std::path::Path| json!({ "deps": { "engine": dir.join("libs/engine") }, "gpu_deps": { "engine": dir.join("libs/shade") } });
	for (name, options, is_known) in [("lone", &options as &dyn Fn(&std::path::Path) -> Value, true), ("bare", &|_| Value::Null, false)] {
		let mut editor = Editor::start_with(name, &files, options);
		for (file, text) in &files[2..] {
			let document = json!({ "uri": editor.uri(file), "languageId": "qw", "version": 1, "text": text });
			editor.send(json!({ "method": "textDocument/didOpen", "params": { "textDocument": document } }));
			let shown = editor.shown_until(file);
			assert_eq!(shown.last().unwrap().1 == 0, is_known, "{shown:?}");
		}
	}
}
