// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};


const UGLY: &str = "fun  f( ){a();b()}";
const NEAT: &str = "fun f() { a(); b() }\n";

fn folder(name: &str) -> PathBuf {
	let dir = std::env::temp_dir().join(format!("qw_fmt_{name}_{}", std::process::id()));
	let _ = std::fs::remove_dir_all(&dir);
	std::fs::create_dir_all(dir.join("src")).unwrap();
	std::fs::create_dir_all(dir.join("build")).unwrap();
	dir
}

fn run(args: &[&str], dir: &PathBuf) -> Output {
	Command::new(env!("CARGO_BIN_EXE_qw-fmt")).args(args).arg(dir).output().unwrap()
}


#[test]
fn folders_are_formatted() {
	let dir = folder("folders");
	let (code, built) = (dir.join("src/a.qw"), dir.join("build/b.qw"));
	std::fs::write(&code, UGLY).unwrap();
	std::fs::write(&built, UGLY).unwrap();

	let out = run(&["--check"], &dir);
	assert!(!out.status.success());
	assert!(String::from_utf8_lossy(&out.stdout).contains("a.qw"));
	assert_eq!(std::fs::read_to_string(&code).unwrap(), UGLY);

	assert!(run(&[], &dir).status.success());
	assert_eq!(std::fs::read_to_string(&code).unwrap(), NEAT);
	assert_eq!(std::fs::read_to_string(&built).unwrap(), UGLY);
	assert!(run(&["--check"], &dir).status.success());
	std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn broken_files_are_left_and_the_rest_is_done() {
	let dir = folder("broken");
	let (bad, good) = (dir.join("src/a.qw"), dir.join("src/b.qw"));
	std::fs::write(&bad, "fun f( {").unwrap();
	std::fs::write(&good, UGLY).unwrap();

	assert!(!run(&[], &dir).status.success());
	assert_eq!(std::fs::read_to_string(&bad).unwrap(), "fun f( {");
	assert_eq!(std::fs::read_to_string(&good).unwrap(), NEAT);
	std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn standard_input_goes_to_the_output() {
	let mut child = Command::new(env!("CARGO_BIN_EXE_qw-fmt"))
		.arg("--stdin")
		.stdin(Stdio::piped())
		.stdout(Stdio::piped())
		.spawn()
		.unwrap();
	child.stdin.take().unwrap().write_all(UGLY.as_bytes()).unwrap();
	let out = child.wait_with_output().unwrap();
	assert!(out.status.success());
	assert_eq!(String::from_utf8(out.stdout).unwrap(), NEAT);
}
