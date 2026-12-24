// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


//! Checks that the QW code in the documentation compiles, and that each error code has a text and
//! an example that gives it.
//!
//! The word after `qw` in the first line of a block is the target it is for. A block is a module;
//! its lines that are no items, such as `let x = 1;`, are put in a function.
#![cfg(target_os = "linux")]


use std::{
	collections::BTreeSet,
	fs,
	path::{Path, PathBuf},
	process::Command,
	sync::{
		Mutex,
		atomic::{AtomicUsize, Ordering},
	},
	thread,
};


const QW: &str = env!("CARGO_BIN_EXE_qw");


/// A block of QW code in a Markdown text.
struct Example {
	/// Where it is.
	place: String,
	target: Option<String>,
	code: String,
}

impl Example {
	/// The words that an item can start with.
	const ITEMS: &[&str] = &[
		"![", "crate ", "enum ", "flags ", "fun ", "generic<", "impl ", "mod ", "priv ", "pub ",
		"struct ", "super ", "trait ", "use ", "using ", "variant ",
	];

	fn all(file: &str, text: &str) -> Vec<Self> {
		let mut found: Vec<Self> = vec![];
		let mut open: Option<usize> = None;
		for (idx, line) in text.lines().enumerate() {
			let word = line.trim_start();
			match open {
				Some(_) if word == "```" => open = None,
				Some(indent) => {
					let code = &mut found.last_mut().unwrap().code;
					*code += line.get(indent..).unwrap_or("");
					code.push('\n');
				}
				None => {
					let Some(info) = word.strip_prefix("```qw") else {
						continue;
					};
					open = Some(line.len() - word.len());
					let target = info.trim();
					found.push(Self {
						place: format!("{file}:{}", idx + 1),
						target: (!target.is_empty()).then(|| target.to_string()),
						code: String::new(),
					});
				}
			}
		}
		found
	}

	/// The code as a module.
	fn module(&self) -> String {
		let (mut items, mut body) = (String::new(), String::new());
		let mut in_item = true;
		for line in self.code.lines() {
			let goes_on = line.is_empty() || line.starts_with([' ', '\t', '}', ')', ']']);
			if !goes_on && !line.starts_with("//") {
				in_item = Self::ITEMS.iter().any(|item| line.starts_with(item));
			}
			let part = if in_item { &mut items } else { &mut body };
			*part += line;
			part.push('\n');
		}
		if !body.is_empty() {
			items += &format!("fun __example() {{\n{body}}}\n");
		}
		items
	}
}


/// A directory for the files of a test.
struct Dir(PathBuf);

impl Dir {
	fn new(test: &str) -> Self {
		let dir = std::env::temp_dir().join(format!("qw_docs_{test}_{}", std::process::id()));
		let _ = fs::remove_dir_all(&dir);
		fs::create_dir_all(&dir).unwrap();
		Self(dir)
	}

	/// Whether `code` compiles alone, and what the compiler says.
	fn compile(&self, name: &str, target: Option<&str>, code: &str) -> (bool, String) {
		let src = self.0.join(format!("{name}.qw"));
		fs::write(&src, code).unwrap();
		let mut cmd = Command::new(QW);
		cmd.args(["compile", "--check-only", "--krate-name", "docs", "--path"]);
		cmd.arg(&src).arg("--outdir").arg(self.0.join(name));
		if let Some(target) = target {
			cmd.args(["--target", target]);
		}
		Self::output(&mut cmd)
	}

	/// The same for code that uses `std` and `sys`.
	fn compile_package(&self, code: &str) -> (bool, String) {
		let dir = self.0.join("package");
		let conf = "name: \"docs\"\ndesc: \"\"\nvers: \"0.1.0\"\ndeps: {\n\tstd: \"default\"\n\tsys: \"default\"\n}\n";
		fs::create_dir_all(dir.join("src")).unwrap();
		fs::write(dir.join("qw.conf"), conf).unwrap();
		fs::write(dir.join("src/lib.qw"), code).unwrap();
		let mut cmd = Command::new(QW);
		if code.contains("![test]") {
			cmd.args(["test", "--list"]);
		} else {
			cmd.arg("check");
		}
		Self::output(cmd.arg("--path").arg(&dir))
	}

	fn output(cmd: &mut Command) -> (bool, String) {
		let out = cmd.output().unwrap();
		let text = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
		let mut parts = text.split('\x1b');
		let mut plain = parts.next().unwrap().to_string();
		plain.extend(parts.filter_map(|part| part.split_once('m')).map(|(_, rest)| rest));
		(out.status.success(), plain)
	}
}

impl Drop for Dir {
	fn drop(&mut self) {
		let _ = fs::remove_dir_all(&self.0);
	}
}


/// Runs `check` on each of `examples`, several at once, and fails with all it gives.
fn check_all(examples: &[Example], check: impl Fn(usize, &Example) -> Option<String> + Sync) {
	let (next, wrong) = (AtomicUsize::new(0), Mutex::new(vec![]));
	thread::scope(|scope| {
		for _ in 0..thread::available_parallelism().map_or(4, |n| n.get()).min(8) {
			scope.spawn(|| {
				while let idx = next.fetch_add(1, Ordering::Relaxed)
					&& let Some(example) = examples.get(idx)
				{
					if let Some(why) = check(idx, example) {
						let mut wrong = wrong.lock().unwrap();
						wrong.push(format!("{}:\n{why}", example.place));
					}
				}
			});
		}
	});
	let mut wrong = wrong.into_inner().unwrap();
	wrong.sort();
	assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

fn root() -> PathBuf {
	Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}


#[test]
fn the_code_in_the_docs_compiles() {
	let root = root();
	let mut files = vec!["README.md".to_string(), "README.tr.md".to_string()];
	for dir in ["docs", "docs/lang", "docs/internals"] {
		for entry in fs::read_dir(root.join(dir)).unwrap() {
			let name = entry.unwrap().file_name().into_string().unwrap();
			if name.ends_with(".md") {
				files.push(format!("{dir}/{name}"));
			}
		}
	}

	let dir = Dir::new("code");
	let (mut alone, mut with_std) = (vec![], vec![]);
	for file in files {
		for example in Example::all(&file, &fs::read_to_string(root.join(&file)).unwrap()) {
			let uses_libs = ["std::", "sys::"].iter().any(|lib| example.code.contains(lib));
			if uses_libs { &mut with_std } else { &mut alone }.push(example);
		}
	}
	assert!(!alone.is_empty() && !with_std.is_empty());

	let mut wrong = String::new();
	for example in &with_std {
		let (ok, why) = dir.compile_package(&example.module());
		if !ok {
			wrong += &format!("{}:\n{why}\n", example.place);
		}
	}
	check_all(&alone, |idx, example| {
		let (ok, why) = dir.compile(&idx.to_string(), example.target.as_deref(), &example.module());
		(!ok).then_some(why)
	});
	assert!(wrong.is_empty(), "{wrong}");
}


#[test]
fn every_error_code_is_explained() {
	let codes = fs::read_to_string(root().join("crates/qwc_diagnostic/src/msg.rs")).unwrap();
	let codes: BTreeSet<u16> = codes
		.split("0x")
		.skip(1)
		.filter_map(|rest| u16::from_str_radix(rest.get(..4)?, 16).ok())
		.collect();
	assert!(codes.len() > 150);
	let missing: Vec<_> = codes
		.iter()
		.filter(|&&code| qwc_explain::section(code).is_none_or(str::is_empty))
		.map(|code| format!("E{code:04x}"))
		.collect();
	assert!(missing.is_empty(), "no text in codes.md: {missing:?}");

	let explained = qwc_explain::CODES.lines().filter_map(|line| line.strip_prefix("## E"));
	for code in explained {
		let known = u16::from_str_radix(code, 16).is_ok_and(|code| codes.contains(&code));
		assert!(known, "codes.md explains E{code}, which does not exist");
	}
}

#[test]
fn the_examples_of_error_codes_give_them() {
	let mut examples = vec![];
	for section in qwc_explain::CODES.split("\n## ").skip(1) {
		examples.extend(Example::all(&section[..5], section));
	}
	assert!(examples.len() > 100);

	let dir = Dir::new("codes");
	check_all(&examples, |_, example| {
		let code = &example.place[..5];
		let (_, text) = dir.compile(code, example.target.as_deref(), &example.code);
		let given: BTreeSet<_> = text.split("[E").skip(1).filter_map(|rest| rest.get(..4)).collect();
		(given != BTreeSet::from([&code[1..]])).then_some(text)
	});
}
