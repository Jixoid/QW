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

#[test]
fn e2e_postfix_ref_deref_chaining() {
	let env = QwTestEnv::new("postfix_ref_deref");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

![entry]
pub fun main() {
	var x: i32 = 10;
	let p: &mut i32 = x.&mut;
	p.^ = 37;
	let r: &i32 = x.&;
	exit(r.^);
}
"#,
	);
	assert_eq!(code, 37);
}

#[test]
fn e2e_bitwise_shift_and_precedence() {
	let env = QwTestEnv::new("bitwise_shift");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

![entry]
pub fun main() {
	var bits: u32 = 0 as u32;
	bits |= (1 as u32) << (3 as u32);
	bits |= (1 as u32) << (1 as u32);
	if bits & (8 as u32) == (8 as u32) {
		bits ^= 2 as u32;
		bits >>= 1 as u32;
		let inv: u8 = !(0 as u8);
		if inv == (255 as u8) {
			exit(bits as i32);
		}
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 4);
}

#[test]
fn e2e_logical_xor_bool_and_rejects_int() {
	let env = QwTestEnv::new("logical_xor");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

![entry]
pub fun main() {
	if (true ^^ false) && !(true ^^ true) {
		exit(29);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 29);

	env.check_err(
		r#"
![entry]
pub fun main() {
	let bad: bool = 1 ^^ 2;
}
"#,
		"expected `bool`",
	);
}

#[test]
fn e2e_enum_auto_and_explicit_repr() {
	let env = QwTestEnv::new("enum_repr");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

enum Color {
	Red,
	Green = 10,
	Blue,
}

enum Status: i16 {
	Err = -2,
	Ok = 20,
}

![entry]
pub fun main() {
	let c: Color = Color::Blue;
	let s: Status = Status::Ok;
	if c == Color::Blue && s != Status::Err {
		exit((c as i32) + (s as i32));
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 31);
}

#[test]
fn e2e_flags_auto_explicit_and_overlap() {
	let env = QwTestEnv::new("flags_ops");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

flags Perm: u8 {
	Read,
	Write,
	Exec,
}

![entry]
pub fun main() {
	let rw: Perm = Perm::Read | Perm::Write;
	let we: Perm = Perm::Write | Perm::Exec;
	if (rw >< we) && !(Perm::Read >< Perm::Exec) {
		exit(rw as i32);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 3);
}

#[test]
fn e2e_enum_and_flags_repr_validation_errors() {
	let env = QwTestEnv::new("enum_flags_err");

	// Enum value does not fit in u8
	env.check_err(
		r#"
enum TooBig: u8 {
	A = 300,
}
![entry]
pub fun main() {}
"#,
		"E0004",
	);

	// Enum repr must be an integer
	env.check_err(
		r#"
enum BadRepr: f32 {
	A,
}
![entry]
pub fun main() {}
"#,
		"expected `integer`",
	);

	// Flags repr must be unsigned integer
	env.check_err(
		r#"
flags SignedFlags: i32 {
	A,
}
![entry]
pub fun main() {}
"#,
		"expected `unsigned integer`",
	);

	// Flags overflow u8 (9th bit = 256)
	env.check_err(
		r#"
flags TooMany: u8 {
	F0, F1, F2, F3, F4, F5, F6, F7, F8,
}
![entry]
pub fun main() {}
"#,
		"E0004",
	);
}
