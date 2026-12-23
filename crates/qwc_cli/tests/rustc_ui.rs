// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın

//! Runs the `.qw` programs in `tests/rustc`, adapted from the UI tests of the Rust compiler.
//! `tests/rustc/README.md` describes their format.


use std::{
	collections::BTreeSet,
	fmt::Write,
	fs,
	path::{Path, PathBuf},
	process::Command,
	sync::{
		Mutex,
		atomic::{AtomicUsize, Ordering},
	},
	thread,
};


#[derive(PartialEq)]
enum Mode {
	/// Compiles, and the program exits with 0.
	Run,
	/// Has no errors.
	Check,
	/// Has exactly the errors its `//~` comments name.
	Fail,
}

struct Case {
	name: String,
	path: PathBuf,
	mode: Mode,
	/// `(line, code or message)`
	errors: Vec<(usize, String)>,
	known_bug: Option<String>,
}

impl Case {
	fn load(root: &Path, path: PathBuf) -> Self {
		let name = path
			.strip_prefix(root)
			.unwrap()
			.with_extension("")
			.to_str()
			.unwrap()
			.replace('\\', "/");
		let mut case = Self {
			name,
			mode: Mode::Fail,
			errors: vec![],
			known_bug: None,
			path,
		};
		let mut has_source = false;

		for (i, line) in fs::read_to_string(&case.path).unwrap().lines().enumerate() {
			if let Some(directive) = line.strip_prefix("//@ ") {
				match directive.split_once(": ") {
					Some(("from", _)) => has_source = true,
					Some(("known-bug", why)) => case.known_bug = Some(why.to_string()),
					Some(("known-bug(linux)", why)) => {
						case.known_bug = cfg!(target_os = "linux").then(|| why.to_string());
					}
					None if directive == "run" => case.mode = Mode::Run,
					None if directive == "check" => case.mode = Mode::Check,
					_ => panic!("{}: unknown directive `{directive}`", case.name),
				}
			} else {
				for error in line.split("//~ ").skip(1) {
					case.errors.push((i + 1, error.trim().to_string()));
				}
			}
		}

		assert!(has_source, "{}: `//@ from:` is missing", case.name);
		assert_eq!(
			case.mode == Mode::Fail,
			!case.errors.is_empty(),
			"{}: `//~` comments belong to tests without `run` and `check`",
			case.name
		);
		case
	}

	fn load_all(root: &Path) -> Vec<Self> {
		let filter = std::env::var("QW_RUSTC_TEST").unwrap_or_default();
		let mut cases = vec![];
		let mut dirs = vec![root.to_path_buf()];
		while let Some(dir) = dirs.pop() {
			for entry in fs::read_dir(dir).unwrap() {
				let path = entry.unwrap().path();
				if path.is_dir() {
					dirs.push(path);
				} else if path.extension().is_some_and(|e| e == "qw") {
					cases.push(Self::load(root, path));
				}
			}
		}
		cases.retain(|c| c.name.contains(&filter));
		cases.sort_by(|a, b| a.name.cmp(&b.name));
		cases
	}

	/// What is wrong with the result, if anything.
	fn run(&self, dir: &Path) -> Result<(), String> {
		let outdir = dir.join(self.name.replace('/', "_"));
		fs::create_dir_all(&outdir).unwrap();
		let bin = outdir.join(format!("prog{}", std::env::consts::EXE_SUFFIX));

		let mut cmd = Command::new(env!("CARGO_BIN_EXE_qw"));
		cmd.args(["compile", "--path"]).arg(&self.path);
		cmd.arg("--outdir").arg(&outdir);
		if self.mode == Mode::Run {
			cmd.args(["--link", "exec", "--start-routine", "cqrt", "--rtl"]);
			cmd.arg(rtl_dir()).arg("-o").arg(&bin);
		} else {
			cmd.arg("--check-only");
		}
		let out = cmd.output().expect("failed to execute QW compiler");
		let text = strip_ansi(&String::from_utf8_lossy(&[out.stdout, out.stderr].concat()));

		if text.contains("internal compiler error") {
			return Err(format!("the compiler crashed\n{text}"));
		}
		match self.mode {
			Mode::Fail => return self.match_errors(&text),
			_ if !out.status.success() => return Err(format!("does not compile\n{text}")),
			Mode::Check => return Ok(()),
			Mode::Run => {}
		}

		let mut child = Command::new(&bin).spawn().expect("failed to run program");
		for _ in 0..1000 {
			if let Some(status) = child.try_wait().unwrap() {
				return match status.success() {
					true => Ok(()),
					false => Err(format!("the program ended with {status}")),
				};
			}
			thread::sleep(std::time::Duration::from_millis(10));
		}
		child.kill().unwrap();
		child.wait().unwrap();
		Err("the program does not end".to_string())
	}

	fn match_errors(&self, text: &str) -> Result<(), String> {
		let mut found = vec![];
		let mut lines = text.lines().peekable();
		while let Some(line) = lines.next() {
			if !line.starts_with("error") {
				continue;
			}
			let at = lines
				.peek()
				.filter(|l| l.trim_start().starts_with("--> "))
				.and_then(|l| l.rsplit(':').nth(1)?.parse::<usize>().ok());
			found.push((at.unwrap_or(0), line));
		}

		let mut wrong = String::new();
		let mut used = BTreeSet::new();
		for (line, want) in &self.errors {
			let hit = (0..found.len())
				.find(|i| !used.contains(i) && found[*i].0 == *line && found[*i].1.contains(want));
			match hit {
				Some(i) => _ = used.insert(i),
				None => _ = writeln!(wrong, "line {line}: expected `{want}`"),
			}
		}
		for (i, (line, error)) in found.iter().enumerate() {
			if !used.contains(&i) {
				_ = writeln!(wrong, "line {line}: unexpected {error}");
			}
		}
		if wrong.is_empty() { Ok(()) } else { Err(wrong) }
	}
}


fn rtl_dir() -> PathBuf {
	let target = if cfg!(target_os = "windows") {
		"x86_64-windows-gnu"
	} else {
		"x86_64-linux-gnu"
	};
	Path::new(env!("CARGO_MANIFEST_DIR"))
		.join("../../libs/rtl")
		.join(target)
}

fn strip_ansi(text: &str) -> String {
	let mut parts = text.split("\x1b[");
	let mut plain = parts.next().unwrap_or_default().to_string();
	for part in parts {
		plain += part.split_once('m').map_or("", |(_, rest)| rest);
	}
	plain
}


#[test]
fn rustc_ui() {
	let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rustc");
	let dir = std::env::temp_dir().join(format!("qw_rustc_ui_{}", std::process::id()));
	let cases = Case::load_all(&root);
	let next = AtomicUsize::new(0);
	let failures = Mutex::new(vec![]);

	thread::scope(|s| {
		for _ in 0..thread::available_parallelism().map_or(4, |n| n.get()) {
			s.spawn(|| {
				while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
					let why = match (case.run(&dir), &case.known_bug) {
						(Err(why), None) => why,
						(Ok(()), Some(bug)) => {
							format!("passes now; remove its `known-bug` line ({bug})")
						}
						_ => continue,
					};
					failures
						.lock()
						.unwrap()
						.push(format!("== {}\n{why}", case.name));
				}
			});
		}
	});
	let _ = fs::remove_dir_all(&dir);

	let mut failures = failures.into_inner().unwrap();
	failures.sort();
	assert!(
		failures.is_empty(),
		"{} of {} failed\n{}",
		failures.len(),
		cases.len(),
		failures.join("\n")
	);
}
