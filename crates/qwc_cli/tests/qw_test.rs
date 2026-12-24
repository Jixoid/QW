// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın

//! `qw test`: which functions are tests, and what becomes of those that fail.


use std::{fs, path::PathBuf, process::Command};


/// A package without dependencies, in a directory of its own.
struct Package {
	dir: PathBuf,
}

impl Package {
	fn new(test: &str, files: &[(&str, &str)]) -> Self {
		let dir = std::env::temp_dir().join(format!("qw_test_{test}_{}", std::process::id()));
		let _ = fs::remove_dir_all(&dir);
		fs::create_dir_all(dir.join("src")).unwrap();
		fs::write(
			dir.join("qw.conf"),
			"name: \"pkg\"\ndesc: \"\"\nvers: \"0.1.0\"\n",
		)
		.unwrap();
		for (name, text) in files {
			fs::write(dir.join("src").join(name), text).unwrap();
		}
		Self { dir }
	}

	/// Whether `qw <args>` succeeds, and what it prints without colors.
	fn qw(&self, args: &[&str]) -> (bool, String) {
		let mut cmd = Command::new(env!("CARGO_BIN_EXE_qw"));
		let out = cmd.args(args).current_dir(&self.dir).output().unwrap();
		let text = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
		let mut plain = String::new();
		for (idx, part) in text.split('\x1b').enumerate() {
			plain += if idx == 0 {
				part
			} else {
				part.split_once('m').unwrap().1
			};
		}
		(out.status.success(), plain)
	}
}

impl Drop for Package {
	fn drop(&mut self) {
		let _ = fs::remove_dir_all(&self.dir);
	}
}


const LIB: &str = "mod inner;
fun double(x: i32) -> i32 { x * 2 }
fun need(ok: bool) { let one = [1]; var at: usize = 0; if !ok { at = 7; } let x = one[at]; }
![test] fun doubles() { need(double(2) == 4); }
![test] fun wrong() { need(double(2) == 5); }
mod deep { mod er { ![test] fun hidden() {} } }
";
const INNER: &str = "![test] fun works() {}\n![cfg(test)] ![test] fun also() {}\n";


#[test]
fn tests_of_a_library() {
	let pkg = Package::new("library", &[("lib.qw", LIB), ("inner.qw", INNER)]);
	let (ok, text) = pkg.qw(&["test"]);
	assert!(!ok, "{text}");
	for name in ["doubles", "deep::er::hidden", "inner::works", "inner::also"] {
		assert!(text.contains(&format!("test {name} ... ok")), "{text}");
	}
	assert!(text.contains("test wrong ... FAILED (crashed"), "{text}");
	assert!(text.contains("4 passed, 1 failed ("), "{text}");

	let (ok, text) = pkg.qw(&["test", "inner::"]);
	assert!(ok, "{text}");
	assert!(text.contains("2 passed, 0 failed, 3 left out"), "{text}");

	let (_, text) = pkg.qw(&["test", "--list", "d"]);
	assert_eq!(text, "doubles\ndeep::er::hidden\n");
}

#[test]
fn a_program_is_tested_without_its_entry() {
	let main = "![C] fun exit(code: i32);
![C] fun getenv(name: ^u8) -> ^u8;
![cfg(test)] fun code() -> i32 { 0 }
![cfg(not(test))] fun code() -> i32 { 42 }
![entry] pub fun main() { exit(code()); }
![test] fun calls_main() { main(); }
";
	let pkg = Package::new("program", &[("main.qw", main)]);
	let (ok, text) = pkg.qw(&["test"]);
	assert!(ok, "{text}");
	assert!(text.contains("1 passed, 0 failed"), "{text}");
	let (ok, text) = pkg.qw(&["run"]);
	assert!(!ok && text.contains("Exit Code: 42"), "{text}");
}

#[test]
fn a_package_without_tests() {
	let pkg = Package::new("none", &[("lib.qw", "pub fun one() -> i32 { 1 }\n")]);
	let (ok, text) = pkg.qw(&["test"]);
	assert!(ok, "{text}");
	assert!(text.contains("0 passed, 0 failed"), "{text}");
}

#[test]
fn tests_that_cannot_run_are_errors() {
	for src in [
		"![test] fun f(x: i32) {}",
		"![test] fun f() -> i32 { 1 }",
		"![test] fun f();",
		"generic<T> { ![test] fun f() {} }",
		"struct S {} impl S { ![test] fun f() {} }",
		"trait T { ![test] fun f() {} }",
		"mod m { ![test] struct S {} }",
	] {
		let pkg = Package::new("errors", &[("lib.qw", src)]);
		for command in ["check", "test"] {
			let (ok, text) = pkg.qw(&[command]);
			assert!(!ok && text.contains("E00ae"), "{src}\n{text}");
			assert_eq!(text.matches("E00ae]").count(), 1, "{src}\n{text}");
		}
	}
}
