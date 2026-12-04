/*
	This file is part of QAOS

	This file is licensed under the GNU General Public License version 3 (GPL3).

	You should have received a copy of the GNU General Public License
	along with QAOS. If not, see <https://www.gnu.org/licenses/>.

	Copyright (c) 2025-2026 by Kadir Aydın.
*/

use std::{
	fs,
	path::{Path, PathBuf},
	process::{Command, Output},
	sync::atomic::{AtomicU64, Ordering},
};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

struct QwTestEnv {
	dir: PathBuf,
}

impl QwTestEnv {
	fn new(name: &str) -> Self {
		let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
		let dir = std::env::temp_dir().join(format!("qw_e2e_{}_{}_{}", name, std::process::id(), id));
		let _ = fs::remove_dir_all(&dir);
		fs::create_dir_all(&dir).expect("failed to create temp test dir");
		Self { dir }
	}

	fn write_src(&self, filename: &str, content: &str) -> PathBuf {
		let path = self.dir.join(filename);
		if let Some(parent) = path.parent() {
			fs::create_dir_all(parent).unwrap();
		}
		fs::write(&path, content).expect("failed to write source file");
		path
	}

	fn qw_bin() -> &'static str {
		env!("CARGO_BIN_EXE_qw")
	}

	fn rtl_dir() -> PathBuf {
		Path::new(env!("CARGO_MANIFEST_DIR"))
			.parent()
			.unwrap()
			.parent()
			.unwrap()
			.join("rtl")
			.join("x86_64-linux-gnu")
	}

	fn check(&self, src: &str) -> Output {
		self.write_src(
			"qw.conf",
			"name: \"test_pkg\"\ndesc: \"\"\nvers: \"0.1.0\"\n",
		);
		self.write_src("src/main.qw", src);

		Command::new(Self::qw_bin())
			.args(["check", "--path", self.dir.to_str().unwrap()])
			.output()
			.expect("failed to execute QW compiler")
	}

	#[allow(dead_code)]
	fn check_ok(&self, src: &str) {
		let out = self.check(src);
		assert!(
			out.status.success(),
			"expected check to succeed.\nstdout:\n{}\nstderr:\n{}",
			String::from_utf8_lossy(&out.stdout),
			String::from_utf8_lossy(&out.stderr)
		);
	}

	fn check_err(&self, src: &str, expected_substr: &str) {
		let out = self.check(src);
		let stderr = String::from_utf8_lossy(&out.stderr);
		let stdout = String::from_utf8_lossy(&out.stdout);
		assert!(
			!out.status.success(),
			"expected check to fail, but it succeeded.\nstdout:\n{stdout}\nstderr:\n{stderr}"
		);
		assert!(
			!stderr.contains("panicked at"),
			"compiler panicked instead of emitting diagnostic!\nstderr:\n{stderr}"
		);
		assert!(
			stderr.contains(expected_substr) || stdout.contains(expected_substr),
			"expected diagnostic containing `{expected_substr}`.\nstdout:\n{stdout}\nstderr:\n{stderr}"
		);
	}

	fn compile_and_run(&self, src: &str) -> i32 {
		let main_path = self.write_src("main.qw", src);
		let outdir = self.dir.join("out");
		fs::create_dir_all(&outdir).unwrap();
		let bin_path = self.dir.join("prog");

		let compile = Command::new(Self::qw_bin())
			.args([
				"compile",
				"--path",
				main_path.to_str().unwrap(),
				"--outdir",
				outdir.to_str().unwrap(),
				"--link",
				"exec",
				"--start-routine",
				"cqrt",
				"--rtl",
				Self::rtl_dir().to_str().unwrap(),
				"-o",
				bin_path.to_str().unwrap(),
			])
			.output()
			.expect("failed to execute QW compiler");

		assert!(
			compile.status.success(),
			"compilation failed.\nstdout:\n{}\nstderr:\n{}",
			String::from_utf8_lossy(&compile.stdout),
			String::from_utf8_lossy(&compile.stderr)
		);

		let run = Command::new(&bin_path)
			.output()
			.expect("failed to execute compiled binary");

		run
			.status
			.code()
			.expect("compiled binary terminated by signal")
	}
}

impl Drop for QwTestEnv {
	fn drop(&mut self) {
		let _ = fs::remove_dir_all(&self.dir);
	}
}

#[test]
fn e2e_empty_entry_runs() {
	let env = QwTestEnv::new("empty_entry");
	let code = env.compile_and_run(
		r#"
![entry]
pub fun main() {
}
"#,
	);
	assert_eq!(code, 0);
}

#[test]
fn e2e_basic_arithmetic_and_exit() {
	let env = QwTestEnv::new("arith_exit");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

fun add(a: i32, b: i32) -> i32 {
	ret a + b;
}

![entry]
pub fun main() {
	let x: i32 = add(20, 22);
	exit(x);
}
"#,
	);
	assert_eq!(code, 42);
}

#[test]
fn e2e_control_flow_if_else() {
	let env = QwTestEnv::new("if_else");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

fun pick(cond: bool) -> i32 {
	if cond {
		17
	} else {
		99
	}
}

![entry]
pub fun main() {
	exit(pick(true));
}
"#,
	);
	assert_eq!(code, 17);
}

#[test]
fn e2e_struct_fields() {
	let env = QwTestEnv::new("struct_fields");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

struct Pair {
	a: i32;
	b: i32;
}

![entry]
pub fun main() {
	let p: Pair = Pair { a: 10, b: 25 };
	exit(p.a + p.b);
}
"#,
	);
	assert_eq!(code, 35);
}

#[test]
fn e2e_check_type_mismatch() {
	let env = QwTestEnv::new("type_mismatch");
	env.check_err(
		r#"
![entry]
pub fun main() {
	let x: i32 = true;
}
"#,
		"E000c",
	);
}

#[test]
fn e2e_unsigned_comparison_and_div() {
	let env = QwTestEnv::new("unsigned_ops");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

![entry]
pub fun main() {
	let a: u8 = 200 as u8;
	let b: u8 = 50 as u8;
	if a > b {
		let q: u8 = a / b;
		if q == (4 as u8) {
			exit(11);
		}
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 11);
}

#[test]
fn e2e_if_else_both_return_never() {
	let env = QwTestEnv::new("if_never");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

fun pick(cond: bool) -> i32 {
	if cond {
		ret 23;
	} else {
		ret 99;
	}
}

![entry]
pub fun main() {
	exit(pick(true));
}
"#,
	);
	assert_eq!(code, 23);
}

#[test]
fn e2e_while_loop_with_break() {
	let env = QwTestEnv::new("while_break");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

![entry]
pub fun main() {
	var i: i32 = 0;
	while i < 10 {
		i = i + 1;
		if i == 7 {
			break;
		}
	}
	exit(i);
}
"#,
	);
	assert_eq!(code, 7);
}

#[test]
fn e2e_loop_multiple_break_values() {
	let env = QwTestEnv::new("loop_multi_break");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

fun f(flag: bool) -> i32 {
	let x: i32 = loop {
		if flag {
			break 19;
		} else {
			break 31;
		}
	};
	ret x;
}

![entry]
pub fun main() {
	exit(f(false));
}
"#,
	);
	assert_eq!(code, 31);
}

#[test]
fn e2e_struct_mixed_align_fields() {
	let env = QwTestEnv::new("struct_mixed_align");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

struct Mixed {
	a: u8;
	b: i64;
	c: u8;
}

![entry]
pub fun main() {
	let m: Mixed = Mixed { a: 3 as u8, b: 20 as i64, c: 5 as u8 };
	exit((m.a as i32) + (m.b as i32) + (m.c as i32));
}
"#,
	);
	assert_eq!(code, 28);
}

#[test]
fn e2e_nonexistent_field_errors() {
	let env = QwTestEnv::new("nonexistent_field");
	env.check_err(
		r#"
struct S {
	a: i32;
}

![entry]
pub fun main() {
	let s: S = S { a: 1 };
	let x: i32 = s.nope;
}
"#,
		"no field named",
	);
}
