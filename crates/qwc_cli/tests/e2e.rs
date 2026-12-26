// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın

#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::{
	fs,
	path::{Path, PathBuf},
	process::{Command, ExitStatus, Output},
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
		let target = if cfg!(target_os = "windows") {
			"x86_64-windows-gnu"
		} else {
			"x86_64-linux-gnu"
		};
		Path::new(env!("CARGO_MANIFEST_DIR"))
			.parent()
			.unwrap()
			.parent()
			.unwrap()
			.join("libs")
			.join("rtl")
			.join(target)
	}

	fn check_cmd(&self, src: &str) -> Command {
		self.write_src(
			"qw.conf",
			"name: \"test_pkg\"\ndesc: \"\"\nvers: \"0.1.0\"\n",
		);
		self.write_src("src/main.qw", src);

		let mut cmd = Command::new(Self::qw_bin());
		cmd.args(["check", "--path", self.dir.to_str().unwrap()]);
		cmd
	}

	fn check(&self, src: &str) -> Output {
		self
			.check_cmd(src)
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
		self
			.compile_and_status(src)
			.code()
			.expect("compiled binary terminated by signal")
	}

	/// The LLVM IR of `src`.
	fn llvm_ir(&self, src: &str) -> String {
		let main_path = self.write_src("main.qw", src);
		let outdir = self.dir.join("out");
		fs::create_dir_all(&outdir).unwrap();

		let out = Command::new(Self::qw_bin())
			.args([
				"compile",
				"--path",
				main_path.to_str().unwrap(),
				"--outdir",
				outdir.to_str().unwrap(),
				"--no-link",
				"--dump",
				"target",
			])
			.output()
			.expect("failed to execute QW compiler");
		assert!(
			out.status.success(),
			"compilation failed.\nstderr:\n{}",
			String::from_utf8_lossy(&out.stderr)
		);
		fs::read_to_string(outdir.join("out.ll")).unwrap()
	}

	/// The part of `ir` that defines the function whose symbol contains `name`.
	#[cfg(target_os = "linux")]
	fn ir_fn<'a>(ir: &'a str, name: &str) -> &'a str {
		ir.split("\ndefine ")
			.skip(1)
			.find(|def| def.lines().next().unwrap().contains(name))
			.and_then(|def| def.split("\n}").next())
			.unwrap_or_else(|| panic!("no function `{name}` in:\n{ir}"))
	}

	/// How the program ends, which has to be the same with and without optimization.
	fn compile_and_status(&self, src: &str) -> ExitStatus {
		let [plain, optimized] = ["-O0", "-O2"].map(|level| self.status_at(src, level));
		assert_eq!(plain, optimized, "-O0 and -O2 differ");
		plain
	}

	fn status_at(&self, src: &str, level: &str) -> ExitStatus {
		let main_path = self.write_src("main.qw", src);
		let outdir = self.dir.join("out");
		fs::create_dir_all(&outdir).unwrap();
		let bin_path = self
			.dir
			.join(format!("prog{}", std::env::consts::EXE_SUFFIX));

		let compile = Command::new(Self::qw_bin())
			.args([
				"compile",
				level,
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

		run.status
	}
}

impl QwTestEnv {
	fn compile_windows(&self, src: &str, link: &str, out_name: &str) -> PathBuf {
		let main_path = self.write_src("main.qw", src);
		let outdir = self.dir.join("out");
		fs::create_dir_all(&outdir).unwrap();
		let out_path = self.dir.join(out_name);
		let rtl = Self::rtl_dir().parent().unwrap().join("x86_64-windows-gnu");

		let compile = Command::new(Self::qw_bin())
			.args([
				"compile",
				"--path",
				main_path.to_str().unwrap(),
				"--outdir",
				outdir.to_str().unwrap(),
				"--target",
				"x86_64-windows-gnu",
				"--link",
				link,
				"--start-routine",
				"cqrt",
				"--rtl",
				rtl.to_str().unwrap(),
				"-o",
				out_path.to_str().unwrap(),
			])
			.output()
			.expect("failed to execute QW compiler");

		assert!(
			compile.status.success(),
			"compilation failed.\nstdout:\n{}\nstderr:\n{}",
			String::from_utf8_lossy(&compile.stdout),
			String::from_utf8_lossy(&compile.stderr)
		);
		out_path
	}
}

/// Reads a PE32+ image: whether it is a DLL, and the names in its export table.
fn pe_exports(bytes: &[u8]) -> (bool, Vec<String>) {
	let u16_at = |o: usize| u16::from_le_bytes([bytes[o], bytes[o + 1]]) as usize;
	let u32_at = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap()) as usize;

	assert_eq!(&bytes[..2], b"MZ", "not a PE image");
	let pe = u32_at(0x3c);
	assert_eq!(&bytes[pe..pe + 4], b"PE\0\0", "missing PE signature");
	let coff = pe + 4;
	let n_sections = u16_at(coff + 2);
	let opt = coff + 20;
	let is_dll = u16_at(coff + 18) & 0x2000 != 0;
	assert_eq!(u16_at(opt), 0x20b, "not PE32+");

	let sections = opt + u16_at(coff + 16);
	let to_off = |rva: usize| {
		(0..n_sections)
			.map(|i| sections + i * 40)
			.find_map(|h| {
				let (va, size, raw) = (
					u32_at(h + 12),
					u32_at(h + 8).max(u32_at(h + 16)),
					u32_at(h + 20),
				);
				(va..va + size).contains(&rva).then(|| rva - va + raw)
			})
			.expect("rva outside sections")
	};
	let cstr = |o: usize| {
		let end = bytes[o..].iter().position(|&b| b == 0).unwrap();
		String::from_utf8_lossy(&bytes[o..o + end]).into_owned()
	};

	let export_rva = u32_at(opt + 112);
	if export_rva == 0 {
		return (is_dll, vec![]);
	}
	let dir = to_off(export_rva);
	let names = to_off(u32_at(dir + 32));
	let exports = (0..u32_at(dir + 24))
		.map(|i| cstr(to_off(u32_at(names + i * 4))))
		.collect();
	(is_dll, exports)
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
fn e2e_nested_loops_break_continue_targets() {
	let env = QwTestEnv::new("nested_loop_targets");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

![entry]
pub fun main() {
	var total: i32 = 0;
	var i: i32 = 0;
	while i < 5 {
		i = i + 1;
		if i == 2 {
			continue;
		}

		var j: i32 = 0;
		let inner: i32 = loop {
			j = j + 1;
			if j == 3 {
				continue;
			}
			if j > 4 {
				break j;
			}
		};

		total = total + inner;
	}
	exit(total);
}
"#,
	);
	// The outer loop runs the inner loop for i = 1, 3, 4, 5 (i = 2 is skipped); each yields 5.
	assert_eq!(code, 20);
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
		"no field or method named",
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
	let p: &uniq i32 = x.&uniq;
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

use core::ops::*;
use core::cmp::*;

![derive(PartialEq)]
enum Color {
	Red,
	Green = 10,
	Blue,
}

![derive(PartialEq)]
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

use core::ops::*;
use core::cmp::*;

![derive(BitOr)]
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

#[test]
fn e2e_flags_not_masks_undefined_bits() {
	let env = QwTestEnv::new("flags_not_mask");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

use core::ops::*;
use core::cmp::*;

![derive(BitOr, Not, PartialEq)]
flags Perm: u8 {
	Read,
	Write,
	Exec,
}

![entry]
pub fun main() {
	let inv: Perm = !Perm::Read;
	// Defined bits are 1 | 2 | 4 = 7; !Read must be Write | Exec = 6 (not 254)
	if inv == (Perm::Write | Perm::Exec) {
		exit(inv as i32);
	}
	exit(99);
}
"#,
	);
	assert_eq!(code, 6);
}

#[test]
fn e2e_result_and_never_type_syntax() {
	let env = QwTestEnv::new("result_never_syntax");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

enum MyErr: u8 {
	Io,
	Parse,
	Timeout,
}

using ResNormal = <i32 ! MyErr>;
using ResOkOnly = <i32 !!>;
using ResErrOnly = <!! MyErr>;
using ResExplicitNeverOk = <i32 ! !>;
using ResExplicitNeverErr = <! ! MyErr>;
using ResNested = <<bool ! MyErr> ! i32>;
using OptRef = ?&i32;

![entry]
pub fun main() {
	exit(0);
}
"#,
	);
	assert_eq!(code, 0);
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn e2e_core_syscall_direct_linux_x86_64() {
	let env = QwTestEnv::new("core_syscall");
	let code = env.compile_and_run(
		r#"
enum SysCall: usize {
	NR_getpid = 39,
	NR_exit   = 60,
}

![entry]
pub fun main() {
	let pid = core::syscall0(SysCall::NR_getpid as usize);
	if pid > 0 as isize {
		core::syscall1(SysCall::NR_exit as usize, 42 as usize);
	}
	core::syscall1(SysCall::NR_exit as usize, 1 as usize);
}
"#,
	);
	assert_eq!(code, 42);
}

#[test]
fn e2e_sys_crate_builds_cleanly() {
	let workspace_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
		.parent()
		.unwrap()
		.parent()
		.unwrap();
	let sys_dir = workspace_root.join("libs").join("sys");

	let out = Command::new(env!("CARGO_BIN_EXE_qw"))
		.arg("build")
		.current_dir(&sys_dir)
		.output()
		.expect("failed to execute qw build in libs/sys/");

	assert!(
		out.status.success(),
		"qw build in libs/sys/ failed.\nstdout:\n{}\nstderr:\n{}",
		String::from_utf8_lossy(&out.stdout),
		String::from_utf8_lossy(&out.stderr)
	);
}

// `std` reaches the system through `sys`, built here for the host.
#[cfg(any(target_os = "linux", target_os = "android"))]
#[test]
fn e2e_std_crate_builds_cleanly() {
	let workspace_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
		.parent()
		.unwrap()
		.parent()
		.unwrap();
	let std_dir = workspace_root.join("libs").join("std");
	let sys_dir = workspace_root.join("libs").join("sys");

	let out = Command::new(env!("CARGO_BIN_EXE_qw"))
		.arg("build")
		.env("QW_SYS", &sys_dir)
		.current_dir(&std_dir)
		.output()
		.expect("failed to execute qw build in libs/std/");

	assert!(
		out.status.success(),
		"qw build in libs/std/ failed.\nstdout:\n{}\nstderr:\n{}",
		String::from_utf8_lossy(&out.stdout),
		String::from_utf8_lossy(&out.stderr)
	);

	// Also verify std::math runtime accuracy using the built std crate
	let env = QwTestEnv::new("std_math_rt");
	let src = env.write_src(
		"src/main.qw",
		r#"
use std::math::{PI, FRAC_PI_2, PI_F64, FRAC_PI_2_F64, sin, cos, floor, ceil, lerp, smoothstep};

![C]
fun exit(code: i32);

![entry]
pub fun main() {
	let s0 = sin(0.0_f32).abs();
	let s1 = (FRAC_PI_2.sin() - 1.0_f32).abs();
	let s2 = PI.sin().abs();
	let c0 = ((0.0_f32).cos() - 1.0_f32).abs();
	let c1 = (cos(PI) + 1.0_f32).abs();
	let d_sin = (FRAC_PI_2_F64.sin() - 1.0_f64).abs();
	let d_cos = (PI_F64.cos() + 1.0_f64).abs();
	let fl = (-2.3_f32).floor();
	let ce = (2.1_f32).ceil();
	let d_fl = (-2.3_f64).floor();
	let d_ce = (2.1_f64).ceil();
	let lr = lerp(10.0_f32, 20.0_f32, 0.25_f32);
	let sm = smoothstep(0.0_f32, 1.0_f32, 0.5_f32);

	if s0 < 0.0001_f32
		&& s1 < 0.0001_f32
		&& s2 < 0.0001_f32
		&& c0 < 0.0001_f32
		&& c1 < 0.0001_f32
		&& d_sin < 0.0000001_f64
		&& d_cos < 0.0000001_f64
		&& fl == -3.0_f32
		&& ce == 3.0_f32
		&& d_fl == -3.0_f64
		&& d_ce == 3.0_f64
		&& lr == 12.5_f32
		&& sm == 0.5_f32
	{
		exit(55);
	}
	exit(1);
}
"#,
	);
	let out_bin = env.dir.join("std_math_bin");
	let compile = Command::new(QwTestEnv::qw_bin())
		.args([
			"compile",
			"--path",
			src.to_str().unwrap(),
			"--outdir",
			env.dir.to_str().unwrap(),
			"--out",
			out_bin.to_str().unwrap(),
			"--dep",
			&format!("sys={}", sys_dir.join("build/debug").display()),
			"--dep",
			&format!("std={}", std_dir.join("build/debug").display()),
		])
		.output()
		.expect("failed to compile std::math test");
	assert!(
		compile.status.success(),
		"std::math test compile failed:\nstdout:\n{}\nstderr:\n{}",
		String::from_utf8_lossy(&compile.stdout),
		String::from_utf8_lossy(&compile.stderr)
	);
	let run = Command::new(&out_bin)
		.status()
		.expect("failed to run std::math bin");
	assert_eq!(run.code(), Some(55));
}

#[test]
fn e2e_core_size_of_and_align_of() {
	let env = QwTestEnv::new("size_align_of");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

enum SmallErr: u8 {
	A,
	B,
	C,
}

![entry]
pub fun main() {
	let s_i32 = core::size_of::<i32>();
	let s_opt_bool = core::size_of::<?bool>();
	let s_opt_ref = core::size_of::<?&i32>();
	let s_res_never = core::size_of::<<i32 !!>>();
	let s_res_niche = core::size_of::<<bool ! SmallErr>>();
	let a_i64 = core::align_of::<i64>();

	// Both sides of a `Result` have an address: 4 + 1 + 8 + 4 + 2 + 8 = 27
	let total = s_i32 + s_opt_bool + s_opt_ref + s_res_never + s_res_niche + a_i64;
	exit(total as i32);
}
"#,
	);
	assert_eq!(code, 27);
}

#[test]
fn e2e_method_auto_ref_and_mut_check() {
	let env = QwTestEnv::new("method_auto_ref");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

struct Counter {
	val: i32;
}

impl Counter {
	pub fun get(&self) -> i32 {
		self.^.val
	}

	pub fun inc(&uniq self, by: i32) {
		self.^.val += by;
	}
}

![entry]
pub fun main() {
	var c = Counter { val: 10 };
	c.inc(5);
	let v1 = c.get();
	let imm = Counter { val: 7 };
	let v2 = imm.get();
	exit(v1 + v2);
}
"#,
	);
	assert_eq!(code, 22);

	// Calling `&mut self` on an immutable `let` binding must fail
	env.check_err(
		r#"
struct Counter {
	val: i32;
}
impl Counter {
	pub fun inc(&uniq self) {
		self.^.val += 1;
	}
}
![entry]
pub fun main() {
	let imm = Counter { val: 0 };
	imm.inc();
}
"#,
		"immutable",
	);
}

#[test]
fn e2e_slice_and_str_builtin_methods() {
	let env = QwTestEnv::new("slice_methods");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

![entry]
pub fun main() {
	let s = "hello";
	let b = s.as_bytes();
	let first = unsafe { b.ptr().^ };
	// 'h' = 104, len(b) == len(s)
	if b.len() == s.len() && first == 104_u8 {
		exit(0);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 0);

	// `.ptr()` requires an unsafe block
	env.check_err(
		r#"
![entry]
pub fun main() {
	let s = "hi";
	let p = s.ptr();
}
"#,
		"unsafe",
	);
}

#[test]
fn e2e_core_convert_from_and_slice_from_raw() {
	let env = QwTestEnv::new("convert_from_raw");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

struct Meter {
	val: i32;
}

impl Meter: core::convert::From<i32> {
	pub fun from(value: i32) -> Self {
		Meter { val: value }
	}
}

impl Meter: core::convert::From<u8> {
	pub fun from(value: u8) -> Self {
		Meter { val: value as i32 }
	}
}

![entry]
pub fun main() {
	let m1 = Meter::from(10_i32);
	let m2 = Meter::from(25_u8);
	let s = "abc";
	let slice = unsafe { core::slice::from_raw::<u8>(s.ptr(), s.len()) };
	let b0 = unsafe { slice.ptr().^ };
	if slice.len() == s.len() && b0 == 97_u8 {
		exit(m1.val + m2.val);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 35);

	// `&[T]::from_raw` requires an unsafe block
	env.check_err(
		r#"
![entry]
pub fun main() {
	let s = "hi";
	let p = unsafe { s.ptr() };
	let b = core::slice::from_raw::<u8>(p, s.len());
}
"#,
		"unsafe",
	);
}

#[test]
fn e2e_cfg_conditional_compilation() {
	let env = QwTestEnv::new("cfg_cond");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

![cfg(os = "macos")]
pub mod nonexistent_macos_mod;

![cfg(os = "macos")]
fun target_val() -> i32 {
	99
}

![cfg(all(os = "linux", arch = "x86_64"))]
fun target_val() -> i32 {
	30
}

![cfg(all(os = "windows", arch = "x86_64"))]
fun target_val() -> i32 {
	30
}

![cfg(any(os = "macos", not(os = "macos")))]
fun bonus_val() -> i32 {
	12
}

struct Helper {}

impl Helper {
	![cfg(os = "macos")]
	pub fun extra() -> i32 {
		100
	}

	![cfg(not(os = "macos"))]
	pub fun extra() -> i32 {
		5
	}
}

![entry]
pub fun main() {
	exit(target_val() + bonus_val() + Helper::extra());
}
"#,
	);
	assert_eq!(code, 47);
}

#[test]
fn e2e_android_aarch64_cross_compile() {
	let env = QwTestEnv::new("android_aarch64");
	let src = env.dir.join("main.qw");
	let out = env.dir.join("android_out");
	std::fs::write(
		&src,
		r#"
![cfg(all(os = "android", arch = "aarch64"))]
fun exit_nr() -> usize {
	93 as usize
}

![cfg(os = "windows")]
pub mod missing_win_mod;

![entry]
pub fun main() {
	core::syscall1(exit_nr(), 0 as usize);
}
"#,
	)
	.unwrap();

	let output = Command::new(QwTestEnv::qw_bin())
		.args([
			"compile",
			"--path",
			src.to_str().unwrap(),
			"--outdir",
			env.dir.to_str().unwrap(),
			"--out",
			out.to_str().unwrap(),
			"--target",
			"aarch64-linux-android",
			"--start-routine",
			"qrt",
			"--reloc",
			"static",
		])
		.output()
		.expect("failed to run qw compile");

	assert!(
		output.status.success(),
		"android aarch64 cross-compile failed:\nstdout:\n{}\nstderr:\n{}",
		String::from_utf8_lossy(&output.stdout),
		String::from_utf8_lossy(&output.stderr)
	);

	let elf = std::fs::read(&out).expect("failed to read compiled android ELF");
	assert!(elf.len() >= 64, "ELF too short");
	assert_eq!(&elf[0..4], b"\x7fELF", "not an ELF binary");
	assert_eq!(elf[4], 2, "expected 64-bit ELF (ELFCLASS64)");
	assert_eq!(elf[5], 1, "expected little-endian ELF");
	let e_machine = u16::from_le_bytes([elf[18], elf[19]]);
	assert_eq!(e_machine, 183, "expected EM_AARCH64 (183), got {e_machine}");

	// Verify 16KB (16384) PT_LOAD alignment required for Android 15+
	let e_phoff = u64::from_le_bytes(elf[32..40].try_into().unwrap()) as usize;
	let e_phentsize = u16::from_le_bytes([elf[54], elf[55]]) as usize;
	let e_phnum = u16::from_le_bytes([elf[56], elf[57]]) as usize;
	let mut load_segments = 0;
	for i in 0..e_phnum {
		let off = e_phoff + i * e_phentsize;
		let p_type = u32::from_le_bytes(elf[off..off + 4].try_into().unwrap());
		if p_type == 1 {
			// PT_LOAD
			let p_align = u64::from_le_bytes(elf[off + 48..off + 56].try_into().unwrap());
			assert_eq!(
				p_align, 16384,
				"expected 16KB (16384) alignment on PT_LOAD segment {i}, got {p_align}"
			);
			load_segments += 1;
		}
	}
	assert!(load_segments > 0, "expected at least one PT_LOAD segment");
}

#[test]
fn e2e_if_while_unary_not_condition() {
	let env = QwTestEnv::new("if_while_not");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

![entry]
pub fun main() {
	var consumed: bool = false;
	var sum: i32 = 0;

	if !consumed {
		var ei: i32 = 10;
		sum += ei;
	}

	var ci: i32 = 0;
	while ci < 4 && !consumed {
		let step: i32 = 5;
		sum += step;
		ci += 1;
		if ci == 3 {
			consumed = true;
		}
	}

	exit(sum);
}
"#,
	);
	assert_eq!(code, 25);
}

#[test]
fn e2e_hex_bin_oct_int_literals() {
	let env = QwTestEnv::new("radix_lits");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

![entry]
pub fun main() {
	let max_u32: u32 = 0xFFFFFFFF_u32;
	let sep_hex: u32 = 0x0000_0010_u32;
	let bin_val: u8 = 0b0001_0100_u8;
	let oct_val: u32 = 0o12_u32;

	if max_u32 == 4294967295_u32 && sep_hex == 16_u32 && bin_val == 20_u8 && oct_val == 10_u32 {
		exit(46);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 46);
}

#[test]
fn e2e_global_var_direct_read_write() {
	let env = QwTestEnv::new("global_var_rw");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

var g_hp: i32 = 10;
var g_bonus: f32 = 2.5;

![entry]
pub fun main() {
	let init_hp: i32 = g_hp;
	g_hp = init_hp + 15;
	g_hp += 12;
	g_bonus += 1.5;

	let via_ref: i32 = g_hp.&.^;
	if g_hp == 37 && via_ref == 37 && g_bonus == 4.0 {
		exit(g_hp);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 37);
}

#[test]
fn e2e_parser_block_error_recovery() {
	let env = QwTestEnv::new("block_recovery");
	let out = env.check(
		r#"
![entry]
pub fun main() {
	let broken = ;
	var a: i32 = 1;
	if a == 1 {
		a = 2;
	}
}
"#,
	);
	assert!(!out.status.success(), "expected parse error");
	let stderr = String::from_utf8_lossy(&out.stderr);
	assert!(
		!stderr.contains("unknown keyword"),
		"parser lost sync and emitted cascading `unknown keyword` errors:\n{stderr}"
	);
}

#[test]
fn e2e_primitive_math_methods() {
	let env = QwTestEnv::new("prim_math");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

![entry]
pub fun main() {
	let f_abs = (-9.0_f32).abs();
	let f_sqrt = (25.0_f32).sqrt();
	let f_min = (3.5_f32).min(1.5_f32);
	let f_max = (3.5_f32).max(7.5_f32);
	let f_clamp = (120.0_f32).clamp(0.0_f32, 100.0_f32);

	let d_sqrt = (16.0_f64).sqrt();
	let d_abs = (-4.0_f64).abs();

	let i_abs = (-12_i32).abs();
	let i_min = (10_i32).min(4_i32);
	let i_max = (10_i32).max(20_i32);
	let i_clamp = (-5_i32).clamp(0_i32, 10_i32);

	if f_abs == 9.0_f32
		&& f_sqrt == 5.0_f32
		&& f_min == 1.5_f32
		&& f_max == 7.5_f32
		&& f_clamp == 100.0_f32
		&& d_sqrt == 4.0_f64
		&& d_abs == 4.0_f64
		&& i_abs == 12
		&& i_min == 4
		&& i_max == 20
		&& i_clamp == 0
	{
		exit(42);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 42);
}

#[test]
fn e2e_array_repeat_propagate_init() {
	let env = QwTestEnv::new("arr_propagate");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

var g_buls: [u64; 4] = [0_u64; 4];

![entry]
pub fun main() {
	let local_arr: [i32; 4] = [7; 4];
	let pat_arr: [i32; 4] = [1, 2; 2];

	let g_ptr = unsafe { ((g_buls.& as ^[u64; 4]) as usize) as ^u64 };
	let l_ptr = unsafe { ((local_arr.& as ^[i32; 4]) as usize) as ^i32 };
	let p_ptr = unsafe { ((pat_arr.& as ^[i32; 4]) as usize) as ^i32 };

	let g0 = unsafe { g_ptr.^ };
	let l0 = unsafe { l_ptr.^ };
	let p0 = unsafe { p_ptr.^ };

	if g0 == 0_u64 && l0 == 7 && p0 == 1 {
		exit(33);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 33);
}

#[test]
fn e2e_kademe_a_literal_type_inference() {
	let env = QwTestEnv::new("kademe_a_infer");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

var g_buls: [u64; 4] = [0; 4];

fun takes_u8(v: u8) -> u8 {
	v + 5
}

fun takes_f64(v: f64) -> f64 {
	v + 1.5
}

![entry]
pub fun main() {
	// Backward & chained integer inference
	let x = 0;
	let y: u64 = x + 10;

	let a = 1;
	let b = a + 2;
	let r_u8 = takes_u8(b);

	// Unsuffixed hex inferred as u32 (fits u32, would overflow i32)
	let mask: u32 = 0xFFFFFFFF;

	// Backward float inference to f64
	let f = 2.5;
	let r_f64 = takes_f64(f);

	// Default unconstrained literals (i32 / f32)
	let def_i = 12;
	let def_f = 3.5;

	let g_ptr = unsafe { ((g_buls.& as ^[u64; 4]) as usize) as ^u64 };
	let g0 = unsafe { g_ptr.^ };

	if g0 == 0
		&& y == 10
		&& r_u8 == 8
		&& mask == 4294967295
		&& r_f64 == 4.0
		&& def_i == 12
		&& def_f == 3.5
	{
		exit(61);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 61);

	// Overflow detected during zonking when inferred type is too small
	env.check_err(
		r#"
![entry]
pub fun main() {
	let bad: u8 = 300;
}
"#,
		"cannot convert to int",
	);
}

#[test]
fn e2e_array_and_slice_indexing() {
	let env = QwTestEnv::new("arr_slice_index");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

var g_buls: [u64; 4] = [0; 4];

fun write_out(p: &uniq u64, v: u64) {
	p.^ = v;
}

![entry]
pub fun main() {
	var slot: usize = 2;
	g_buls[slot] = 10;
	g_buls[slot] += 5;

	var hits: [u64; 16] = [0; 16];
	write_out(hits[0].&uniq, 12);
	hits[3] = 8;

	let bytes = "hello".as_bytes();
	let h = bytes[0];
	let o = bytes[4];

	if g_buls[2] == 15 && hits[0] == 12 && hits[3] == 8 && h == 104 && o == 111 {
		exit((g_buls[2] + hits[0] + hits[3]) as i32);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 35);
}

#[test]
fn e2e_deref_and_deref_mut_traits() {
	let env = QwTestEnv::new("custom_deref");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

struct Point {
	pub x: i32;
	pub y: i32;
}

impl Point: core::marker::Copy {}

struct Holder {
	inner: Point;
}

impl Holder: core::ops::Deref(&self) {
	type Output = &Point;
	pub fun deref(&self) -> &Point {
		self.^.inner.&
	}
}

impl Holder: core::ops::Deref(&uniq self) {
	type Output = &uniq Point;
	pub fun deref(&uniq self) -> &uniq Point {
		self.^.inner.&uniq
	}
}

![entry]
pub fun main() {
	var h = Holder { inner: Point { x: 3, y: 4 } };
	h.^.x = 10;
	h.^.y += 1;
	let r: &uniq Point = h.^.&uniq;
	r.^.x += 20;
	let p = h.^;
	exit(p.x + p.y);
}
"#,
	);
	assert_eq!(code, 35);
}

#[test]
fn e2e_deref_mut_needs_a_mutable_place() {
	let env = QwTestEnv::new("deref_mut_immutable");
	env.check_err(
		r#"
struct Holder {
	inner: i32;
}

impl Holder: core::ops::Deref(&self) {
	type Output = &i32;
	pub fun deref(&self) -> &i32 {
		self.^.inner.&
	}
}

impl Holder: core::ops::Deref(&uniq self) {
	type Output = &uniq i32;
	pub fun deref(&uniq self) -> &uniq i32 {
		self.^.inner.&uniq
	}
}

pub fun f() {
	let h = Holder { inner: 1 };
	h.^ = 2;
}
"#,
		"E0009",
	);
}

#[test]
fn e2e_custom_index_and_index_mut_traits() {
	let env = QwTestEnv::new("custom_index");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

struct Pair {
	a: i32;
	b: i32;
}

impl Pair: core::ops::Index(&self, usize) {
	type Output = &i32;
	pub fun index(&self, idx: usize) -> &i32 {
		if idx == 0 {
			ret self.^.a.&;
		}
		self.^.b.&
	}
}

impl Pair: core::ops::Index(&uniq self, usize) {
	type Output = &uniq i32;
	pub fun index(&uniq self, idx: usize) -> &uniq i32 {
		if idx == 0 {
			ret self.^.a.&uniq;
		}
		self.^.b.&uniq
	}
}

struct Grid2x2 {
	data: [i32; 4];
}

impl Grid2x2: core::ops::Index(&self, (usize, usize)) {
	type Output = &i32;
	pub fun index(&self, idx: (usize, usize)) -> &i32 {
		let base = unsafe { ((idx.& as ^(usize, usize)) as usize) as ^usize };
		let r = unsafe { base.^ };
		let c = unsafe { ((base as usize + core::size_of::<usize>()) as ^usize).^ };
		let flat: usize = r * 2 + c;
		self.^.data[flat].&
	}
}

![entry]
pub fun main() {
	var p = Pair { a: 10, b: 20 };
	p[0] = 15;
	p[1] += 5;
	let r: &uniq i32 = p[0].&uniq;
	r.^ += 2;

	let g = Grid2x2 { data: [1, 2, 3, 9] };
	let cell = g[1, 1];

	exit(p[0] + p[1] + cell);
}
"#,
	);
	assert_eq!(code, 51);
}

#[test]
fn e2e_array_with_runtime_and_struct_elements() {
	let env = QwTestEnv::new("arr_runtime_elems");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

struct Vec2 {
	x: f32;
	y: f32;
}

![entry]
pub fun main() {
	let spread: [f32; 4] = [0.0, 0.5, -0.5, -1.5];
	let dirs: [Vec2; 2] = [
		Vec2 { x: 1.0, y: 0.0 },
		Vec2 { x: -2.0, y: 3.5 },
	];

	let a: i32 = 10;
	let dyn_arr: [i32; 3] = [a, a + 5, -a];
	let negs: [i32; 3] = [-4; 3];

	if spread[2] == -0.5
		&& spread[3] == -1.5
		&& dirs[0].x == 1.0
		&& dirs[1].x == -2.0
		&& dirs[1].y == 3.5
		&& dyn_arr[0] == 10
		&& dyn_arr[1] == 15
		&& dyn_arr[2] == -10
		&& negs[0] == -4
		&& negs[2] == -4
	{
		exit(44);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 44);
}

#[test]
fn e2e_global_struct_and_struct_array_init() {
	let env = QwTestEnv::new("global_struct_arr");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

struct Vec3 {
	x: f32;
	y: f32;
	z: f32;
}

var g_bul_prev: [Vec3; 4] = [Vec3 { x: 0.0, y: -1.0, z: 2.5 }; 4];
var g_single: Vec3 = Vec3 { x: -3.0, y: 4.0, z: 0.0 };

![entry]
pub fun main() {
	g_bul_prev[2].x = 9.0;

	if g_bul_prev[0].x == 0.0
		&& g_bul_prev[0].y == -1.0
		&& g_bul_prev[0].z == 2.5
		&& g_bul_prev[2].x == 9.0
		&& g_single.x == -3.0
		&& g_single.y == 4.0
	{
		exit(52);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 52);
}

#[test]
fn e2e_size_of_user_struct() {
	let env = QwTestEnv::new("size_of_user_struct");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

struct Pair {
	a: i64;
	b: i8;
}

![entry]
pub fun main() {
	let s = core::size_of::<Pair>();
	if core::size_of::<i32>() == 4 && core::align_of::<i64>() == 8 && s == 16 {
		exit(7);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 7);
}

#[test]
fn e2e_generic_without_turbofish_errors() {
	let env = QwTestEnv::new("generic_without_turbofish");
	let out = env.check(
		r#"
![entry]
pub fun main() {
	let s = core::size_of<i32>();
}
"#,
	);
	let stderr = String::from_utf8_lossy(&out.stderr);
	assert!(!out.status.success());
	assert!(
		!stderr.contains("internal compiler error"),
		"compiler crashed instead of emitting a diagnostic:\n{stderr}"
	);
	assert!(stderr.contains("E0033"), "expected E0033:\n{stderr}");
	assert!(
		stderr.contains("core::size_of::"),
		"expected turbofish suggestion:\n{stderr}"
	);
}

#[test]
fn e2e_field_auto_deref_through_ref() {
	let env = QwTestEnv::new("field_auto_deref");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

struct Inner {
	v: i32;
}

struct Player {
	hp: i32;
	inner: Inner;
}

struct Holder {
	p: &uniq Player;
}

fun update(this: &uniq Player, dt: i32) {
	this.hp = this.hp + dt;
	this.inner.v = this.inner.v * 2;
}

fun read(h: &Holder) -> i32 {
	ret h.p.hp + h.p.inner.v;
}

![entry]
pub fun main() {
	var p: Player = Player { hp: 10, inner: Inner { v: 3 } };
	update(p.&uniq, 5);
	let h: Holder = Holder { p: p.&uniq };
	exit(read(h.&));
}
"#,
	);
	assert_eq!(code, 21);
}

#[test]
fn e2e_field_auto_deref_respects_immutability() {
	let env = QwTestEnv::new("field_auto_deref_immut");
	env.check_err(
		r#"
struct Player {
	hp: i32;
}

fun bad(this: &Player) {
	this.hp = 1;
}

![entry]
pub fun main() {}
"#,
		"E0009",
	);
}

#[test]
fn e2e_ref_to_byte_ptr_and_int_cast() {
	let env = QwTestEnv::new("ref_to_byte_ptr");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

struct Player {
	hp: i32;
}

![entry]
pub fun main() {
	let p: Player = Player { hp: 9 };
	let r: &Player = p.&;
	unsafe {
		let a = r as usize;
		let b = r as ^u8 as usize;
		let c = r as ^Player as usize;
		if a == b && b == c && a != 0 {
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
fn e2e_ref_to_int_cast_requires_unsafe() {
	let env = QwTestEnv::new("ref_to_int_unsafe");
	env.check_err(
		r#"
struct Player {
	hp: i32;
}

![entry]
pub fun main() {
	let p: Player = Player { hp: 9 };
	let a = p.& as usize;
}
"#,
		"E002a",
	);
}

#[test]
fn e2e_ref_to_mismatched_ptr_cast_errors() {
	let env = QwTestEnv::new("ref_to_mismatched_ptr");
	env.check_err(
		r#"
struct Player {
	hp: i32;
}

struct Other {
	a: i64;
}

![entry]
pub fun main() {
	let p: Player = Player { hp: 9 };
	unsafe {
		let o = p.& as ^Other;
	}
}
"#,
		"E0017",
	);
}

#[test]
fn e2e_recursive_functions() {
	let env = QwTestEnv::new("recursive_functions");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

fun down(n: i32) -> i32 {
	if n <= 0 { ret 0; }
	ret down(n - 1) + 1;
}

fun is_even(n: i32) -> bool {
	if n == 0 { ret true; }
	ret is_odd(n - 1);
}

fun is_odd(n: i32) -> bool {
	if n == 0 { ret false; }
	ret is_even(n - 1);
}

![entry]
pub fun main() {
	if is_even(10) && !is_odd(4) {
		exit(down(7));
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 7);
}

#[test]
fn e2e_generic_functions() {
	let env = QwTestEnv::new("generic_functions");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

generic<T> {
	pub struct Pair {
		pub a: T;
		pub b: T;
	}
}

generic<T> reqs T: core::marker::Copy {
	pub fun first(p: &Pair<T>) -> T { ret p.a; }
	pub fun swap(p: &uniq Pair<T>) {
		let t: T = p.a;
		p.a = p.b;
		p.b = t;
	}
}

generic<T> {
	pub fun pass(x: T) -> T { let y: T = x; ret y; }
	pub fun twice(x: T) -> T { ret pass(pass(x)); }
}

generic<T> {
	pub fun id(x: T) -> T { ret x; }
}

generic<T> {
	pub fun via_id(x: T) -> T { ret id::<T>(x); }
}

generic<T> {
	pub fun count_down(n: i32) -> i32 {
		if n <= 0 { ret core::size_of::<T>() as i32; }
		ret count_down(n - 1) + 1;
	}
}

generic<T> {
	pub fun sum_sizes(n: i32) -> i32 {
		var acc = 0;
		var i = 0;
		while i < n {
			acc = acc + (core::size_of::<T>() as i32);
			i = i + 1;
		}
		ret acc;
	}
}

generic<T> {
	pub fun addr_nonzero(x: &T) -> bool {
		unsafe { ret (x as ^u8 as usize) != 0; }
	}
}

![entry]
pub fun main() {
	var p = Pair::<i32> { a: 1, b: 2 };
	swap::<i32>(p.&uniq);
	let q = Pair::<i64> { a: 7, b: 9 };

	if first::<i32>(p.&) == 2
		&& (first::<i64>(q.&) as i32) == 7
		&& twice::<i32>(3) == 3
		&& (via_id::<i64>(100) as i32) == 100
		&& count_down::<i64>(4) == 12
		&& sum_sizes::<i16>(5) == 10
		&& addr_nonzero::<Pair<i64>>(q.&)
	{
		exit(42);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 42);
}

#[test]
fn e2e_generic_type_args_on_non_generic_errors() {
	let env = QwTestEnv::new("generic_args_non_generic");
	env.check_err(
		r#"
generic<T> {
	pub fun pass(x: T) -> T { ret x; }
	pub fun twice(x: T) -> T { ret pass::<T>(x); }
}

![entry]
pub fun main() {}
"#,
		"E0034",
	);
}

#[test]
fn e2e_generic_functions_cross_crate() {
	let env = QwTestEnv::new("generic_cross_crate");
	let lib_src = env.write_src(
		"lib/lib.qw",
		r#"
generic<T> {
	pub struct Pair {
		pub a: T;
		pub b: T;
	}
}

generic<T> {
	pub fun id(x: T) -> T { ret x; }
}

generic<T> reqs T: core::marker::Copy {
	pub fun first(p: &Pair<T>) -> T { ret id::<T>(p.a); }
	pub fun size2() -> usize { ret core::size_of::<T>() * 2 + 1; }
	pub fun depth(n: i32) -> i32 { if n <= 0 { ret 0; } ret depth(n - 1) + 1; }
	pub fun make(v: T) -> Pair<T> { ret Pair::<T> { a: v, b: id::<T>(v) }; }
}

pub fun make_pair() -> Pair<i64> { ret Pair::<i64> { a: 40, b: 2 }; }
pub fun read_pair(p: &Pair<i64>) -> i64 { ret p.b; }
"#,
	);
	let lib_out = env.dir.join("lib_out");
	let lib = Command::new(QwTestEnv::qw_bin())
		.args([
			"compile",
			"--path",
			lib_src.to_str().unwrap(),
			"--outdir",
			lib_out.to_str().unwrap(),
			"--krate-name",
			"lib",
			"--no-link",
		])
		.output()
		.expect("failed to compile lib crate");
	assert!(
		lib.status.success(),
		"lib compile failed:\nstderr:\n{}",
		String::from_utf8_lossy(&lib.stderr)
	);

	let app_src = env.write_src(
		"app/main.qw",
		r#"
use lib::*;

![C]
fun exit(code: i32);

![entry]
pub fun main() {
	let p = Pair::<i64> { a: 30, b: 4 };
	let f = first::<i64>(p.&) as i32;
	let s = size2::<u32>() as i32;
	let d = depth::<u8>(3);
	let m: Pair<i16> = make::<i16>(2);

	// Instances built by the dependency and by this crate are the same type.
	let theirs: Pair<i64> = make_pair();
	let mine = Pair::<i64> { a: 1, b: 5 };
	let r = (read_pair(mine.&) + first::<i64>(theirs.&)) as i32;

	exit(f + s + d + (m.b as i32) + r);
}
"#,
	);
	let bin = env
		.dir
		.join(format!("app_bin{}", std::env::consts::EXE_SUFFIX));
	let app = Command::new(QwTestEnv::qw_bin())
		.args([
			"compile",
			"--path",
			app_src.to_str().unwrap(),
			"--outdir",
			env.dir.join("app_out").to_str().unwrap(),
			"-o",
			bin.to_str().unwrap(),
			"--dep",
			&format!("lib={}", lib_out.display()),
			"--rtl",
			QwTestEnv::rtl_dir().to_str().unwrap(),
		])
		.output()
		.expect("failed to compile app crate");
	assert!(
		app.status.success(),
		"app compile failed:\nstderr:\n{}",
		String::from_utf8_lossy(&app.stderr)
	);

	let run = Command::new(&bin).status().expect("failed to run app");
	// 30 + (4 * 2 + 1) + 3 + 2 + (5 + 40)
	assert_eq!(run.code(), Some(89));
}

#[test]
fn e2e_generic_instances_are_distinct_types() {
	let env = QwTestEnv::new("generic_instances_distinct");
	// `T` is not used by any field, yet `Tag<i32>` and `Tag<i64>` are different types.
	env.check_err(
		r#"
generic<T> {
	pub struct Tag {
		pub x: i32;
	}
}

![entry]
pub fun main() {
	let a: Tag<i32> = Tag::<i64> { x: 1 };
}
"#,
		"::Tag<i32>`, found `test_pkg::Tag<i64>",
	);
}

#[test]
fn e2e_generic_function_uses_plain_struct() {
	let env = QwTestEnv::new("generic_plain_struct");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

struct Player {
	hp: i32;
}

generic<T> {
	pub fun hp_of(p: &Player, x: T) -> i32 { ret p.hp; }
	pub fun spawn(x: T) -> Player { ret Player { hp: 5 }; }
}

fun take(p: Player) -> i32 {
	ret p.hp;
}

![entry]
pub fun main() {
	let p = Player { hp: 9 };
	let q: Player = spawn::<i64>(1);
	exit(hp_of::<i64>(p.&, 1) + take(spawn::<u8>(2)) + q.hp);
}
"#,
	);
	assert_eq!(code, 19);
}

#[test]
fn e2e_generic_default_type_params() {
	let env = QwTestEnv::new("generic_defaults");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

generic<T = i64> {
	pub struct Pair {
		pub a: T;
		pub b: T;
	}
}

generic<A, B = A> {
	pub struct Two {
		pub a: A;
		pub b: B;
	}
}

generic<T = i32> {
	pub fun size() -> i32 { ret core::size_of::<T>() as i32; }
}

generic<T = i64> {
	pub struct Box {
		pub v: T;
	}
	pub fun wrap(v: T) -> Box { ret Box { v: v }; }
	pub fun box_size() -> i32 { ret core::size_of::<Box>() as i32; }
}

fun take(p: &Pair) -> i64 { ret p.b; }

![entry]
pub fun main() {
	let p: Pair = Pair { a: 3, b: 4 };
	let q: Pair<i64> = p;
	let t = Two::<i16> { a: 1, b: 2 };
	let u = Two::<i8, i32> { a: 1, b: 2 };
	let w = wrap::<i8>(5);

	if take(q.&) == 4
		&& size() == 4
		&& size::<i16>() == 2
		&& core::size_of::<Pair>() == 16
		&& core::size_of::<Two<i16>>() == 4
		&& core::size_of::<Two<i8, i32>>() == 8
		&& (t.b as i32) == 2
		&& u.b == 2
		&& (w.v as i32) == 5
		&& box_size() == 8
		&& box_size::<i16>() == 2
	{
		exit(42);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 42);
}

#[test]
fn e2e_generic_defaults_cross_crate() {
	let env = QwTestEnv::new("generic_defaults_cross_crate");
	let lib_src = env.write_src(
		"lib/lib.qw",
		r#"
generic<T = i64> {
	pub struct Pair {
		pub a: T;
		pub b: T;
	}
}

generic<A, B = A> {
	pub fun size_b(a: A, b: B) -> i32 { ret core::size_of::<B>() as i32; }
}
"#,
	);
	let lib_out = env.dir.join("lib_out");
	let lib = Command::new(QwTestEnv::qw_bin())
		.args([
			"compile",
			"--path",
			lib_src.to_str().unwrap(),
			"--outdir",
			lib_out.to_str().unwrap(),
			"--krate-name",
			"lib",
			"--no-link",
		])
		.output()
		.expect("failed to compile lib crate");
	assert!(
		lib.status.success(),
		"lib compile failed:\nstderr:\n{}",
		String::from_utf8_lossy(&lib.stderr)
	);

	let app_src = env.write_src(
		"app/main.qw",
		r#"
use lib::*;

![C]
fun exit(code: i32);

fun take(p: &Pair) -> i64 { ret p.b; }

![entry]
pub fun main() {
	let p = Pair { a: 3, b: 4 };
	let q: Pair<i64> = p;
	exit((take(q.&) as i32) + size_b::<i16>(1, 2) * 10 + size_b::<i16, i8>(1, 2) * 100);
}
"#,
	);
	let bin = env
		.dir
		.join(format!("app_bin{}", std::env::consts::EXE_SUFFIX));
	let app = Command::new(QwTestEnv::qw_bin())
		.args([
			"compile",
			"--path",
			app_src.to_str().unwrap(),
			"--outdir",
			env.dir.join("app_out").to_str().unwrap(),
			"-o",
			bin.to_str().unwrap(),
			"--dep",
			&format!("lib={}", lib_out.display()),
			"--rtl",
			QwTestEnv::rtl_dir().to_str().unwrap(),
		])
		.output()
		.expect("failed to compile app crate");
	assert!(
		app.status.success(),
		"app compile failed:\nstderr:\n{}",
		String::from_utf8_lossy(&app.stderr)
	);

	let run = Command::new(&bin).status().expect("failed to run app");
	// 4 + 2 * 10 + 1 * 100
	assert_eq!(run.code(), Some(124));
}

#[test]
fn e2e_generic_default_must_be_trailing() {
	let env = QwTestEnv::new("generic_default_order");
	env.check_err(
		r#"
generic<T = i32, U> {
	pub struct S { pub a: T; pub b: U; }
}

![entry]
pub fun main() {}
"#,
		"E0039",
	);
}

#[test]
fn e2e_generic_default_cannot_use_later_param() {
	let env = QwTestEnv::new("generic_default_forward");
	env.check_err(
		r#"
generic<T = U, U = i32> {
	pub struct S { pub a: T; pub b: U; }
}

![entry]
pub fun main() {}
"#,
		"E003a",
	);
}

#[test]
fn e2e_generic_value_param_cannot_have_default() {
	let env = QwTestEnv::new("generic_default_value");
	env.check_err(
		r#"
generic<N = i32: usize> {
	pub struct S { pub a: i32; }
}

![entry]
pub fun main() {}
"#,
		"E003b",
	);
}

#[test]
fn e2e_generic_default_argument_count() {
	let env = QwTestEnv::new("generic_default_count");
	env.check_err(
		r#"
generic<A, B = A> {
	pub struct S { pub a: A; pub b: B; }
}

![entry]
pub fun main() {
	let _x = core::size_of::<S<i8, i8, i8>>();
}
"#,
		"E003c",
	);
}

#[test]
fn e2e_simd_vector_same_length_matches() {
	let env = QwTestEnv::new("simd_same_len");
	env.check_ok("fun f(a: [f32 * 3]) -> [f32 * 3] { a }\n");
}

#[test]
fn e2e_simd_vector_length_mismatch_error() {
	let env = QwTestEnv::new("simd_len_mismatch");
	env.check_err("fun f(a: [f32 * 3]) -> [f32 * 2] { a }\n", "E000c");
}

#[test]
fn e2e_lang_unknown_key_error() {
	let env = QwTestEnv::new("lang_unknown");
	env.check_err(
		"![lang = \"type::nope\"]\npub struct S { x: i32; }\n",
		"E003d",
	);
}

#[test]
fn e2e_lang_already_bound_error() {
	let env = QwTestEnv::new("lang_bound");
	env.check_err(
		"![lang = \"type::i32\"]\npub struct S { x: i32; }\n",
		"E003e",
	);
}

#[test]
fn e2e_lang_wrong_item_kind_error() {
	let env = QwTestEnv::new("lang_kind");
	env.check_err(
		"![lang = \"trait::Add\"]\npub struct S { x: i32; }\n",
		"E003f",
	);
	env.check_err("![lang = \"type::i32\"]\nfun f() {}\n", "E003f");
}

#[test]
fn e2e_lang_expects_string_error() {
	let env = QwTestEnv::new("lang_string");
	env.check_err("![lang = 5]\npub struct S { x: i32; }\n", "E0040");
}

#[test]
fn e2e_using_without_type_needs_lang_error() {
	let env = QwTestEnv::new("using_no_type");
	env.check_err("pub using x;\n", "E0041");
}

#[test]
fn e2e_using_without_type_needs_builtin_key_error() {
	let env = QwTestEnv::new("using_no_builtin");
	env.check_err("![lang = \"type::Ordering\"]\npub using O;\n", "E0042");
	env.check_err("![lang = \"trait::Add\"]\npub using A;\n", "E0042");
}

#[test]
fn e2e_using_without_type_binds_builtin() {
	let env = QwTestEnv::new("using_builtin");
	env.check_err("![lang = \"type::i32\"]\npub using myint;\n", "E003e");
}

#[test]
fn e2e_core_comes_from_qw_source() {
	let env = QwTestEnv::new("core_source");
	let core = env.dir.join("mycore");
	env.write_src(
		"mycore/qw.conf",
		"name: \"core\"\ndesc: \"\"\nvers: \"0.1.0\"\n",
	);
	env.write_src(
		"mycore/src/lib.qw",
		"pub mod types {\n\t![lang = \"type::i32\"]\n\tpub using int;\n}\n",
	);

	let out = env
		.check_cmd("fun f(x: int) -> int { x }\n")
		.env("QW_CORE", &core)
		.output()
		.unwrap();
	assert!(
		out.status.success(),
		"{}",
		String::from_utf8_lossy(&out.stderr)
	);

	let out = env
		.check_cmd("fun f(x: i32) {}\n")
		.env("QW_CORE", &core)
		.output()
		.unwrap();
	assert!(String::from_utf8_lossy(&out.stderr).contains("E0006"));
}

#[test]
fn e2e_core_not_found_error() {
	let env = QwTestEnv::new("core_missing");
	let missing = env.dir.join("nope");
	let out = env
		.check_cmd("fun f() {}\n")
		.env("QW_CORE", &missing)
		.output()
		.unwrap();
	let stderr = String::from_utf8_lossy(&out.stderr);
	assert!(!out.status.success());
	assert!(!stderr.contains("panicked at"), "{stderr}");
	assert!(stderr.contains("not found"), "{stderr}");
}

#[test]
fn e2e_core_traits_from_qw_source() {
	let env = QwTestEnv::new("core_traits");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

use core::ops::{Add, AddAssign, Neg, Index};
use core::cmp::{PartialEq, PartialOrd, Ordering};
use core::convert::From;
use core::marker::Copy;

struct V { x: i32; y: i32; }

impl V: Copy {}

impl V: Add<V> {
	type Output = V;
	pub fun add(self, rhs: V) -> V { V { x: self.x + rhs.x, y: self.y + rhs.y } }
}

impl V: AddAssign<i32> {
	pub fun add_assign(&uniq self, rhs: i32) { self.^.x += rhs; }
}

impl V: Neg {
	type Output = V;
	pub fun neg(self) -> V { V { x: 0 - self.x, y: 0 - self.y } }
}

impl V: PartialEq<V> {
	pub fun eq(&self, other: &V) -> bool { self.^.x == other.^.x && self.^.y == other.^.y }
	pub fun ne(&self, other: &V) -> bool { !(self.^.x == other.^.x && self.^.y == other.^.y) }
}

impl V: PartialOrd<V> {
	pub fun partial_cmp(&self, other: &V) -> ?Ordering { if true { Ordering::Less } }
	pub fun lt(&self, other: &V) -> bool { self.^.x < other.^.x }
	pub fun le(&self, other: &V) -> bool { self.^.x <= other.^.x }
	pub fun gt(&self, other: &V) -> bool { self.^.x > other.^.x }
	pub fun ge(&self, other: &V) -> bool { self.^.x >= other.^.x }
}

impl V: From<i32> {
	pub fun from(value: i32) -> V { V { x: value, y: value } }
}

![entry]
pub fun main() {
	let a = V { x: 1, y: 2 };
	let b = V { x: 10, y: 20 };
	var c = a + b;
	c += 5;
	let d = -c;
	let e = V::from(3);
	var r: i32 = 0;
	let t = V { x: 16, y: 22 };
	if c == t { r += 1; }
	if a < b { r += 2; }
	if d.x == -16 { r += 4; }
	if e.y == 3 { r += 8; }
	let o = Ordering::Greater;
	if o as i32 == 1 { r += 16; }
	exit(r);
}
"#,
	);
	assert_eq!(code, 31);
}

#[test]
fn e2e_lang_item_not_bound_error() {
	let env = QwTestEnv::new("lang_not_bound");
	let core = env.dir.join("mycore");
	env.write_src(
		"mycore/qw.conf",
		"name: \"core\"\ndesc: \"\"\nvers: \"0.1.0\"\n",
	);
	env.write_src(
		"mycore/src/lib.qw",
		"pub mod types {\n\t![lang = \"type::i32\"]\n\tpub using i32;\n}\n",
	);

	let out = env
		.check_cmd("struct S { x: i32; }\nfun f(a: S, b: S) { let c = a + b; }\n")
		.env("QW_CORE", &core)
		.output()
		.unwrap();
	let stderr = String::from_utf8_lossy(&out.stderr);
	assert!(!out.status.success());
	assert!(!stderr.contains("panicked at"), "{stderr}");
	assert!(stderr.contains("E0043"), "{stderr}");
}

#[test]
fn e2e_primitive_operators_from_core() {
	let env = QwTestEnv::new("prim_ops_core");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

use core::ops::*;
use core::cmp::*;

![entry]
pub fun main() {
	var x: u8 = 5;
	x += 3;
	x <<= 1;
	x ^= 1;
	let y: i64 = -(7 - 10);
	let a: i32 = 6;
	let b = a.add(4);
	let lt = a.lt(b.&);
	let t = true & !false;
	let f = 2.5 * 2.0;
	if x == 17 && y == 3 && b == 10 && lt && t && f > 4.9 && 'b' > 'a' {
		exit(42);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 42);
}

#[test]
fn e2e_cmp_and_partial_cmp_from_core() {
	let env = QwTestEnv::new("cmp_from_core");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

![entry]
pub fun main() {
	var r: i32 = 0;
	let a: i32 = 3;
	let b: i32 = 5;
	if a.cmp(b.&) as i32 == -1 { r = r + 1; }
	if b.cmp(a.&) as i32 == 1 { r = r + 2; }
	if a.cmp(a.&) as i32 == 0 { r = r + 4; }
	let c = 'q';
	if c.cmp('a'.&) as i32 == 1 { r = r + 8; }
	let p: u64 = 7;
	if p.cmp(9.&) as i32 == -1 { r = r + 16; }
	let x: f32 = 1.5;
	let _o = x.partial_cmp(x.&);
	let _q = a.partial_cmp(b.&);
	exit(r);
}
"#,
	);
	assert_eq!(code, 31);
}

#[test]
fn e2e_enum_eq_requires_partial_eq() {
	let env = QwTestEnv::new("enum_eq_impl");
	env.check_err(
		r#"
enum Color {
	Red,
	Blue,
}

fun f(c: Color) -> bool {
	c == Color::Red
}
"#,
		"E0016",
	);
}

#[test]
fn e2e_bodiless_function_needs_c_or_lang() {
	let env = QwTestEnv::new("bodiless_fun");
	env.check_err("fun ext(code: i32);\n", "E0045");
}

#[test]
fn e2e_literal_operator_checked_after_inference() {
	let env = QwTestEnv::new("lit_op_check");
	let core = env.dir.join("mycore");
	env.write_src(
		"mycore/qw.conf",
		"name: \"core\"\ndesc: \"\"\nvers: \"0.1.0\"\n",
	);
	env.write_src(
		"mycore/src/lib.qw",
		"pub mod types {\n\t![lang = \"type::i32\"]\n\tpub using i32;\n}\n\
		 pub mod ops {\n\tgeneric<Rhs> {\n\t\t![lang = \"trait::Add\"]\n\t\tpub trait Add {\n\t\t\ttype Output;\n\t\t\tfun add(self, rhs: Rhs) -> Output;\n\t\t}\n\t}\n}\n",
	);

	let out = env
		.check_cmd("fun f() { let x = 1 + 2; }\n")
		.env("QW_CORE", &core)
		.output()
		.unwrap();
	let stderr = String::from_utf8_lossy(&out.stderr);
	assert!(!out.status.success());
	assert!(!stderr.contains("panicked at"), "{stderr}");
	assert!(
		stderr.contains("E0016") && stderr.contains("i32"),
		"expected the inferred `i32` to miss `Add`:\n{stderr}"
	);
}

#[test]
fn e2e_derive_errors() {
	let env = QwTestEnv::new("derive_errors");
	env.check_err(
		"use core::cmp::*;\n![derive(PartialOrd)]\nenum C { A, B }\n",
		"E0048",
	);
	env.check_err(
		"use core::cmp::*;\n![derive(PartialEq)]\nvariant V { A, B(i32) }\n",
		"E0047",
	);
	env.check_err("![derive]\nenum C { A, B }\n", "E0046");
}

#[test]
fn e2e_generic_impl_methods() {
	let env = QwTestEnv::new("generic_impl_methods");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

generic<T> reqs T: core::marker::Copy {
	pub struct Box {
		pub v: T;
	}

	impl Box<T> {
		pub fun get(&self) -> T { ret self.v; }
		pub fun again(&self) -> T { ret self.get(); }
	}
}

generic<T> reqs T: core::marker::Copy {
	impl Box<T> {
		pub fun size(&self) -> usize { ret core::size_of::<T>(); }
	}
}

generic<T> reqs T: core::marker::Copy {
	impl [T] {
		pub fun count(&self) -> usize { ret self.len(); }
		pub fun first(&self) -> T { ret self[0]; }
	}
}

![entry]
pub fun main() {
	let b = Box::<i32> { v: 40 };
	let c = Box::<i64> { v: 2 };
	let s = "abc".as_bytes();

	if b.again() + (c.get() as i32) == 42
		&& b.size() == 4
		&& c.size() == 8
		&& s.count() == s.len()
		&& s.first() == 97
	{
		exit(42);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 42);
}

#[test]
fn e2e_generic_impl_operator_traits() {
	let env = QwTestEnv::new("generic_impl_traits");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

use core::ops::*;
use core::cmp::*;
use core::marker::Copy;

generic<T> reqs T: Copy {
	impl V2<T>: Copy {}
}

generic<T> {
	pub struct V2 {
		pub x: T;
		pub y: T;
	}

	impl V2<T>: Add<V2<T>> {
		type Output = V2;
		pub fun add(self, rhs: V2) -> V2 { ret V2 { x: rhs.x, y: self.y }; }
	}

	impl V2<T>: Neg {
		type Output = V2;
		pub fun neg(self) -> V2 { ret V2 { x: self.y, y: self.x }; }
	}

	impl V2<T>: PartialEq<V2<T>> {
		pub fun eq(&self, rhs: &V2) -> bool { ret core::size_of::<T>() == 4; }
		pub fun ne(&self, rhs: &V2) -> bool { ret !self.eq(rhs); }
	}
}

![entry]
pub fun main() {
	let a = V2::<i32> { x: 1, y: 2 };
	let b = V2::<i32> { x: 40, y: 3 };
	let c = -(a + b);
	let p = V2::<i64> { x: 1, y: 2 };
	if c.x == 2 && c.y == 40 && a == b && !(a != b) && p != p {
		exit(42);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 42);
}

#[test]
fn e2e_generic_impl_cross_crate() {
	let env = QwTestEnv::new("generic_impl_cross_crate");
	let lib_src = env.write_src(
		"lib/lib.qw",
		r#"
generic<T> reqs T: core::marker::Copy {
	pub struct Cell {
		pub v: T;
	}

	impl Cell<T> {
		pub fun new(v: T) -> Cell { ret Cell { v: v }; }
		pub fun get(&self) -> T { ret self.v; }
	}
}

generic<T> reqs T: core::marker::Copy {
	impl [T] {
		pub fun head(&self) -> T { ret self[0]; }
	}
}

pub fun mul(v: i32, ?by: i32, ?note: ?bool) -> i32 { v * by }
"#,
	);
	let lib_out = env.dir.join("lib_out");
	let lib = Command::new(QwTestEnv::qw_bin())
		.args([
			"compile",
			"--path",
			lib_src.to_str().unwrap(),
			"--outdir",
			lib_out.to_str().unwrap(),
			"--krate-name",
			"lib",
			"--no-link",
		])
		.output()
		.expect("failed to compile lib crate");
	assert!(
		lib.status.success(),
		"lib compile failed:\nstderr:\n{}",
		String::from_utf8_lossy(&lib.stderr)
	);

	let app_src = env.write_src(
		"app/main.qw",
		r#"
use lib::*;

![C]
fun exit(code: i32);

![entry]
pub fun main() {
	let c = Cell::<i16>::new(2);
	let s = "(".as_bytes();
	exit((c.get() as i32) * mul(1, by: 1) + (s.head() as i32));
}
"#,
	);
	let bin = env
		.dir
		.join(format!("app_bin{}", std::env::consts::EXE_SUFFIX));
	let app = Command::new(QwTestEnv::qw_bin())
		.args([
			"compile",
			"--path",
			app_src.to_str().unwrap(),
			"--outdir",
			env.dir.join("app_out").to_str().unwrap(),
			"-o",
			bin.to_str().unwrap(),
			"--dep",
			&format!("lib={}", lib_out.display()),
			"--rtl",
			QwTestEnv::rtl_dir().to_str().unwrap(),
		])
		.output()
		.expect("failed to compile app crate");
	assert!(
		app.status.success(),
		"app compile failed:\nstderr:\n{}",
		String::from_utf8_lossy(&app.stderr)
	);

	let run = Command::new(&bin).status().expect("failed to run app");
	// 2 + '(' (40)
	assert_eq!(run.code(), Some(42));
}

#[test]
fn e2e_primitive_methods_from_core() {
	let env = QwTestEnv::new("primitive_methods");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

![entry]
pub fun main() {
	let x: i64 = -7;
	let f: f64 = 16.0;
	let s = "hey";
	let b = s.as_bytes();
	var n = 0;
	if x.abs() == 7 { n = n + 1; }
	if x.min(2) == -7 && x.max(2) == 2 { n = n + 2; }
	if x.clamp(-3, 3) == -3 && 9.clamp(0, x.abs()) == 7 { n = n + 4; }
	if (-5).abs() == 5 && 3.min(x) == -7 { n = n + 8; }
	if f.sqrt() == 4.0 && (-2.5).abs() == 2.5 && f.clamp(0.0, 10.0) == 10.0 { n = n + 16; }
	if b.len() == s.len() && unsafe { b.ptr() as usize == s.ptr() as usize } { n = n + 32; }
	exit(n);
}
"#,
	);
	assert_eq!(code, 63);
}

#[test]
fn e2e_primitive_method_errors() {
	let env = QwTestEnv::new("primitive_method_errors");
	env.check_err("fun f(x: u32) -> u32 { x.abs() }\n", "E0012");
	env.check_err("fun f(x: u8) -> u8 { 3.abs() + x }\n", "E0012");
	env.check_err("fun f(x: i32) -> i32 { x.min() }\n", "E000f");
	env.check_err("fun f(s: &[u8]) -> ^u8 { s.ptr() }\n", "E002a");
}

#[test]
fn e2e_string_literal_length_excludes_nul() {
	let env = QwTestEnv::new("string_literal_length");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

![entry]
pub fun main() {
	let s = "abc";
	// The data still ends with a NUL for C functions.
	let nul = unsafe { ((s.ptr() as usize + 3) as ^u8).^ };
	if s.len() == 3 && s.as_bytes().len() == 3 && "".len() == 0 && nul == 0 {
		exit(42);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 42);
}

#[test]
fn e2e_raw_pointer_comparison() {
	let env = QwTestEnv::new("raw_pointer_comparison");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

![entry]
pub fun main() {
	let s = "abc";
	let a = unsafe { s.ptr() };
	let b = unsafe { (s.ptr() as usize + 1) as ^u8 };
	var x: i32 = 5;
	let m = unsafe { x.&uniq as ^mut i32 };
	if a == a && a != b && a < b && b >= a && m == m {
		exit(42);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 42);
}

#[test]
fn e2e_generic_impl_static_calls() {
	let env = QwTestEnv::new("generic_impl_static");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

generic<T> {
	pub struct Box {
		pub v: T;
	}

	impl Box<T> {
		pub fun new(v: T) -> Box { ret Box { v: v }; }
		pub fun size() -> usize { ret core::size_of::<T>(); }
	}
}

generic<T> {
	impl Box<T> {
		pub fun wrap(v: T) -> Box<T> { ret Box::<T>::new(v); }
	}
}

![entry]
pub fun main() {
	let a = Box::<i32>::new(40);
	let b = Box::<i64>::wrap(2);
	let s = "xyz";
	let bytes = unsafe { core::slice::from_raw::<u8>(s.ptr(), s.len()) };
	if a.v + (b.v as i32) == 42
		&& Box::<i16>::size() == 2
		&& Box::<i64>::size() == 8
		&& bytes.len() == 3
		&& bytes[2] == 122
	{
		exit(42);
	}
	exit(1);
}
"#,
	);
	assert_eq!(code, 42);
}

#[test]
fn e2e_float_math_from_core() {
	let env = QwTestEnv::new("float_math_core");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

![entry]
pub fun main() {
	var r: i32 = 0;
	let x: f32 = 2.7;
	if x.floor() == 2.0 { r = r + 1; }
	if x.ceil() == 3.0 { r = r + 2; }
	let y: f64 = -1.5;
	if y.floor() == -2.0 && y.ceil() == -1.0 { r = r + 4; }
	let s = (0.5_f32).sin();
	if s > 0.479 && s < 0.4795 { r = r + 8; }
	let c = (1.0_f64).cos();
	if c > 0.5403 && c < 0.5404 { r = r + 16; }
	let d = (180.0_f32).to_radians();
	if d > 3.1415 && d < 3.1417 { r = r + 32; }
	exit(r);
}
"#,
	);
	assert_eq!(code, 63);
}

#[test]
fn e2e_named_arguments() {
	let env = QwTestEnv::new("named_args");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

fun area(w, h: i32, ?scale: i32, ?bonus: ?i32, ?flag: ?bool) -> i32 {
	w * h * scale
}

struct Rect {
	pub w: i32;
	pub h: i32;
}

impl Rect {
	pub fun scaled(&self, ?by: i32, ?label: ?u8) -> i32 { self.w * self.h * by }
}

![entry]
pub fun main() {
	let a = area(2, 3, scale: 2);
	let b = area(1, 1, flag: true, scale: 3, bonus: 5);
	let r = Rect { w: 2, h: 3 };
	let c = r.scaled(by: 2, label: 7);
	exit(a + b + c);
}
"#,
	);
	assert_eq!(code, 27);
}

#[test]
fn e2e_named_argument_errors() {
	let env = QwTestEnv::new("named_arg_errors");
	let decl = "fun f(a: i32, ?b: i32, ?c: ?i32) -> i32 { a + b }\n";
	for (body, code) in [
		("fun g(?a: i32, b: i32) {}", "E0049"),
		("fun g() { let _x = f(1, d: 2); }", "E004a"),
		("fun g() { let _x = f(1, b: 2, b: 3); }", "E004b"),
		("fun g() { let _x = f(1); }", "E004c"),
		("fun g() { let _x = f(1, 2); }", "E004d"),
		("fun g() { let _x = f(b: 2, 1); }", "E004e"),
	] {
		env.check_err(&format!("{decl}{body}"), code);
	}
}

#[test]
fn e2e_properties() {
	let env = QwTestEnv::new("properties");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

struct Rect {
	w: i32;
	h: i32;
}

impl Rect {
	pub prop width: i32 {
		get(&self) { self.w }
		set(&uniq self, val: i32) { self.w = val; }
	}
	pub prop area: i32 => { self.w * self.h }
}

trait Sized2 {
	prop size: i32 { get(&self); }
}

impl Rect: Sized2 {
	prop size: i32 => { self.w + self.h }
}

generic<T> reqs T: core::marker::Copy {
	struct Boxed {
		v: T;
	}

	impl Boxed<T> {
		pub prop value: T {
			get(&self) { self.v }
			set(&uniq self, v: T) { self.v = v; }
		}
	}
}

![entry]
pub fun main() {
	var r = Rect { w: 2, h: 3 };
	r.:width = 4;
	var b = Boxed::<i32> { v: 1 };
	b.:value = 30;
	exit(r.:width + r.:area + r.:size + b.:value);
}
"#,
	);
	assert_eq!(code, 53);
}

#[test]
fn e2e_property_errors() {
	let env = QwTestEnv::new("property_errors");
	let decl = "struct S { v: i32; }\nimpl S {\n\tprop ro: i32 => { self.v }\n\tprop wo: i32 { set(&uniq self, x: i32) { self.v = x; } }\n}\n";
	for (body, code) in [
		("impl S { prop p: i32 { put(&self) {} } }", "E004f"),
		(
			"impl S { prop p: i32 { get(&self) { 1 } get(&self) { 2 } } }",
			"E0050",
		),
		(
			"impl S { prop p: i32 { get(&self, x: i32) { x } } }",
			"E0051",
		),
		("impl S { prop p: i32 { set(&uniq self) {} } }", "E0052"),
		("fun g(s: S) -> i32 { s.:nope }", "E0053"),
		("fun g() { var s = S { v: 1 }; s.:ro = 2; }", "E0054"),
		("fun g(s: S) -> i32 { s.:wo }", "E0055"),
		("fun g() { var s = S { v: 1 }; s.:ro += 2; }", "E0056"),
		("fun g(s: S) { let _r = s.:ro.&; }", "E0056"),
	] {
		env.check_err(&format!("{decl}{body}"), code);
	}
}

#[test]
fn e2e_variants_match_and_core_option() {
	let env = QwTestEnv::new("variants_match");
	let code = env.compile_and_run(
		r#"
use core::option::*;

![C]
fun exit(code: i32);

variant Shape {
	Dot,
	Circle(i32),
	Rect(i32, i32),
}

variant Flag {
	Off,
	On(u8),
}

fun area(s: Shape) -> i32 {
	match s {
		Dot => 1,
		Circle(r) => 3 * r * r,
		Rect(w, h) => w * h,
	}
}

fun flag(f: Flag) -> i32 {
	match f {
		On(7) => 70,
		On(n) => n as i32,
		Off => 0,
	}
}

fun half(v: i32) -> ?i32 {
	if v % 2 == 0 { v / 2 }
}

fun quarter(v: i32) -> ?i32 {
	let h = half(v)?;
	half(h)
}

fun parse(v: i32) -> <i32 ! u8> {
	if v < 0 {
		Result::<i32, u8>::Err(9)
	} else {
		Result::<i32, u8>::Ok(v + 1)
	}
}

fun twice(v: i32) -> Result<i32, u8> {
	let p = parse(v)?;
	Result::<i32, u8>::Ok(p * 2)
}

fun get(o: ?i32) -> i32 {
	match o {
		Some(x) => x,
		None => 100,
	}
}

![entry]
pub fun main() {
	// 1 + 12 + 12 = 25
	let shapes = area(Shape::Dot) + area(Shape::Circle(2)) + area(Shape::Rect(3, 4));
	// 70 + 5 + 0 = 75
	let fls = flag(Flag::On(7)) + flag(Flag::On(5)) + flag(Flag::Off);
	// 2 + 100 + 100 = 202 -> quarter(8)=2, quarter(6)=None, half(3)=None
	let opts = get(quarter(8)) + get(quarter(6)) + get(half(3));
	// twice(4) = 10; twice(-1) = Err(9)
	let res = match twice(4) { Ok(v) => v, Err(e) => e as i32 } + match twice(-1) { Ok(_) => 50, Err(e) => e as i32 };
	// 25 + 75 + 202 + 19 = 321 -> minus 300
	let sure = half(10)!!;
	exit(shapes + fls + opts + res - 300 + sure - 5);
}
"#,
	);
	assert_eq!(code, 21);
}

#[test]
fn e2e_unwrap_of_none_traps() {
	let env = QwTestEnv::new("unwrap_trap");
	let status = env.compile_and_status(
		r#"
![C]
fun exit(code: i32);

fun half(v: i32) -> ?i32 {
	if v % 2 == 0 { v / 2 }
}

![entry]
pub fun main() {
	exit(half(3)!!);
}
"#,
	);
	#[cfg(unix)]
	assert!(status.signal().is_some(), "expected a trap, got {status:?}");
	#[cfg(not(unix))]
	assert!(!status.success(), "expected a trap, got {status:?}");
}

#[test]
fn e2e_variant_and_match_errors() {
	let env = QwTestEnv::new("variant_errors");
	let decl = "variant V { A, B(i32) }\n";
	for (body, code) in [
		("fun g() { let _x = _; }", "E0057"),
		("fun g(v: V) -> i32 { match v { A => 1 } }", "E0058"),
		(
			"fun g(v: V) -> i32 { match v { A => 1, B(x, y) => x } }",
			"E0059",
		),
		("fun g(v: V) -> i32 { v!! }", "E005a"),
		("fun g(o: ?i32) -> i32 { let x = o?; x }", "E005b"),
	] {
		env.check_err(&format!("{decl}{body}"), code);
	}
}

#[test]
fn e2e_let_patterns() {
	let env = QwTestEnv::new("let_patterns");
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

fun pair() -> (i32, i32) { (3, 4) }

![entry]
pub fun main() {
	let (a, b) = pair();
	let (x, _, z) = (10, 20, 30);
	let [p, .., q] = [1, 2, 3, 4, 5];
	let [first, ..] = [7, 8];
	let ((m, n), k) = ((1, 2), 3);
	var (u, v) = (5, 6);
	u += v;
	let (s, t): (i64, u8) = (40, 2);
	let _ = pair();
	// 7 + 40 + 6 + 7 + 6 + 11 + 42 = 119
	exit(a + b + x + z + p + q + first + m + n + k + u + s as i32 + t as i32);
}
"#,
	);
	assert_eq!(code, 119);
}

#[test]
fn e2e_let_pattern_errors() {
	let env = QwTestEnv::new("let_pattern_errors");
	for (body, code) in [
		("fun g() { let (a, b) = 5; }", "E005c"),
		("fun g() { let [a] = (1, 2); }", "E005c"),
		("fun g() { let (a, b) = (1, 2, 3); }", "E005d"),
		("fun g() { let [a, b, c] = [1, 2]; }", "E005d"),
		("fun g() { let (a, .., b, ..) = (1, 2, 3); }", "E005e"),
		("fun g() { let .. = 1; }", "E005e"),
		("fun g() { var a = 1; var b = 2; a <- b; }", "E005f"),
	] {
		env.check_err(body, code);
	}
}

#[test]
fn e2e_for_loops() {
	let env = QwTestEnv::new("for_loops");
	let code = env.compile_and_run(
		r#"
use core::iter::*;
use core::option::*;

![C]
fun exit(code: i32);

struct Countdown { pub n: u8; }

impl Countdown: Iterator {
	type Item = u8;
	fun next(&uniq self) -> ?u8 {
		if self.n == 0 { ret Option::<u8>::None; }
		self.n = self.n - 1;
		Option::<u8>::Some(self.n)
	}
}

![entry]
pub fun main() {
	var sum = 0;
	for i in 0..5 {
		sum = sum + i;
	}
	if sum != 10 { exit(1); }

	let limit: u32 = 10;
	var evens: u32 = 0;
	for j in 0..limit {
		if j == 8 { break; }
		if j % 2 == 1 { continue; }
		evens = evens + 1;
	}
	if evens != 4 { exit(2); }

	var down: u8 = 0;
	let three = Countdown { n: 3 };
	for k in three {
		down = down * 10 + k;
	}
	if down != 210 { exit(3); }

	var count = 0;
	let r = 4..2;
	for _ in r {
		count = count + 1;
	}
	for _ in 2..4 {
		count = count + 1;
	}
	if count != 2 { exit(4); }
	exit(42);
}
"#,
	);
	assert_eq!(code, 42);
}

#[test]
fn e2e_method_through_index_mut() {
	let env = QwTestEnv::new("method_index_mut");
	let code = env.compile_and_run(
		r#"
use core::ops::*;

![C]
fun exit(code: i32);

struct Counter { pub n: i32; }

impl Counter {
	pub fun bump(&uniq self) { self.n = self.n + 1; }
}

struct Bank { pub slots: [Counter; 2]; }

impl Bank: Index(&self, usize) {
	type Output = &Counter;
	fun index(&self, i: usize) -> &Counter { self.slots[i].& }
}

impl Bank: Index(&uniq self, usize) {
	type Output = &uniq Counter;
	fun index(&uniq self, i: usize) -> &uniq Counter { self.slots[i].&uniq }
}

![entry]
pub fun main() {
	var bank = Bank { slots: [Counter { n: 0 }, Counter { n: 40 }] };
	bank[1].bump();
	bank[1].bump();
	exit(bank[1].n);
}
"#,
	);
	assert_eq!(code, 42);
}

#[test]
fn e2e_module_variable_errors() {
	let env = QwTestEnv::new("module_variable_errors");
	for (body, code) in [
		("var t: u32;", "E0070"),
		("![workgroup] var t: [u32; 4];", "E006f"),
	] {
		env.check_err(body, code);
	}
}

#[test]
fn e2e_for_loop_errors() {
	let env = QwTestEnv::new("for_loop_errors");
	for (body, code) in [
		("fun g() { for i in 5 {} }", "E0016"),
		(
			"fun g() { let a: u8 = 1; let b: u32 = 2; for i in a..b {} }",
			"E000c",
		),
		("fun g() { for i in 0..3 { i } }", "E000c"),
	] {
		env.check_err(body, code);
	}
}

#[test]
fn e2e_option_and_result_methods() {
	let env = QwTestEnv::new("option_methods");
	let code = env.compile_and_run(
		r#"
use core::option::*;

![C]
fun exit(code: i32);

fun half(v: i32) -> ?i32 {
	if v % 2 == 0 { v / 2 }
}

fun check(v: i32) -> <i32 ! u8> {
	if v > 0 { Result::<i32, u8>::Ok(v) } else { Result::<i32, u8>::Err(7) }
}

![entry]
pub fun main() {
	let a = half(4);
	let b = half(3);
	var n = 0;
	if a.is_some() { n += 1; }
	if b.is_none() { n += 2; }
	n += a.unwrap_or(100) + b.unwrap_or(100);   // 2 + 100
	let r = check(5);
	let e = check(-1);
	if r.is_ok() && e.is_err() { n += 4; }
	n += r.unwrap_or(0) + e.unwrap_or(10);      // 5 + 10
	n += r.ok().unwrap_or(0) + e.err().unwrap_or(0) as i32;   // 5 + 7
	exit(n);   // 3 + 102 + 4 + 15 + 12 = 136
}
"#,
	);
	assert_eq!(code, 136);
}


#[test]
fn e2e_gpu_vectors_and_matrices() {
	let env = QwTestEnv::new("gpu_vectors");
	let code = env.compile_and_run(
		r#"
use core::gpu::*;

![C]
fun exit(code: i32);

![entry]
pub fun main() {
	let a = vec3::new(1.0, 2.0, 3.0);
	let b = 2.0 * a + vec3::splat(1.0);             // 3 5 7
	var c = b; c -= a; c *= 2.0;                     // 4 6 8
	let m = mat4::<f32>::identity();
	let p = m * vec4::new(1.0, 2.0, 3.0, 4.0);      // 1 2 3 4
	let m3 = mat3::from(m);
	let q = m3 * a;                                  // 1 2 3
	var mm = m3;
	mm[1].y = 5.0;
	let r = mm * a;                                  // 1 10 3
	let n = vec3::new(0.0, 1.0, 0.0);
	let refl = vec3::new(1.0, -1.0, 0.0).reflect(n); // 1 1 0
	let fl = vec3::new(1.5, -1.5, 2.9).floor();      // 1 -2 2
	let h = (vec2::new(3.0, 4.0).normalize() * 10.0).length();  // 10
	let ab = vec3::new(-1.0, 4.0, -9.0).abs().sqrt();            // 1 2 3
	let cl = vec3::new(-1.0, 0.5, 9.0).clamp(vec3::splat(0.0), vec3::splat(1.0)); // 0 .5 1
	let bits = vec2::new(1.0, 0.0).to_bits();        // 0x3f800000, 0
	let back = vec2::from_bits(bits);
	let iv = ivec3 { x: 1, y: 2, z: 3 } * 3;         // 3 6 9
	let mt = (m3 * mat3::<f32>::identity()).transpose();
	let s = b.x + b.y + b.z                          // 15
		+ c.x + c.y + c.z                              // 18 -> 33
		+ p.w + q.z + r.y                              // 17 -> 50
		+ refl.y + fl.y + h                            // 9 -> 59
		+ ab.x + ab.y + ab.z + cl.y + cl.z             // 7.5 -> 66.5
		+ back.x + mt.c2.z                             // 2 -> 68.5
		+ a.cross(n).z + a.dot(n);                     // 1 + 2 -> 71.5
	exit(s as i32 + iv.z + (bits.x >> 24) as i32);   // 71 + 9 + 63 = 143
}
"#,
	);
	assert_eq!(code, 143);
}

#[test]
fn e2e_gpu_swizzle() {
	let env = QwTestEnv::new("gpu_swizzle");
	let code = env.compile_and_run(
		r#"
use core::gpu::*;

![C]
fun exit(code: i32);

![entry]
pub fun main() {
	var v = vec4::new(1.0, 2.0, 3.0, 4.0);
	let a = v.:wzyx;                 // 4 3 2 1
	let b = v.:xxy;                  // 1 1 2
	let c = v.:rgb + v.:stp;         // 2 4 6
	v.:zx = vec2::new(10.0, 20.0);   // v = 20 2 10 4
	v.:a = 7.0;                      // v = 20 2 10 7
	let s = a.x * 1000.0 + b.z * 100.0 + c.z * 10.0 + v.x + v.z + v.:q; // 4000+200+60+37
	exit((s as i32) % 256);          // 4297 % 256 = 201
}
"#,
	);
	assert_eq!(code, 201);
}

#[test]
fn e2e_gpu_errors() {
	let env = QwTestEnv::new("gpu_errors");
	for (body, code) in [
		(
			"use core::gpu::*;\nstruct S { a: i32; }\nfun g() { let v: vec3<S> = vec3::<S> { x: S { a: 1 }, y: S { a: 1 }, z: S { a: 1 } }; }",
			"E0061",
		),
		(
			"use core::gpu::*;\nfun g() { let v = ivec3 { x: 1, y: 2, z: 3 }.normalize(); }",
			"E0062",
		),
		(
			"use core::gpu::*;\nfun g() { let v = vec2::new(1.0, 2.0); let w = v.:xyz; }",
			"E0053",
		),
		(
			"![lang = \"type::vec3\"]\npub struct V { pub x: f32; }",
			"E003e",
		),
	] {
		env.check_err(body, code);
	}
}


#[test]
fn e2e_gpu_ggx_schlick() {
	let env = QwTestEnv::new("gpu_ggx");
	let code = env.compile_and_run(
		r#"
use core::gpu::*;

![C]
fun exit(code: i32);

// GGX normal distribution
fun ggx(n: vec3, h: vec3, roughness: f32) -> f32 {
	let a = roughness * roughness;
	let a2 = a * a;
	let nh = n.dot(h).max(0.0);
	let d = nh * nh * (a2 - 1.0) + 1.0;
	a2 / (3.14159265 * d * d)
}

// Schlick Fresnel
fun schlick(f0: vec3, cos: f32) -> vec3 {
	let k = 1.0 - cos.clamp(0.0, 1.0);
	let k5 = k * k * k * k * k;
	f0 + (vec3::splat(1.0) - f0) * k5
}

![entry]
pub fun main() {
	let n = vec3::new(0.0, 1.0, 0.0);
	let l = vec3::new(1.0, 1.0, 0.0).normalize();
	let v = vec3::new(-1.0, 1.0, 0.0).normalize();
	let h = (l + v).normalize();
	let d = ggx(n, h, 0.5);                          // 5.093
	let f = schlick(vec3::splat(0.04), v.dot(h));    // 0.0421
	exit((d * 10.0) as i32 + (f.:g * 1000.0) as i32);   // 50 + 42 = 92
}
"#,
	);
	assert_eq!(code, 92);
}

#[test]
fn e2e_simd_vector_has_no_gpu_methods() {
	let env = QwTestEnv::new("simd_no_gpu");
	for (body, code) in [
		("fun f(a: [f32 * 3]) -> [f32 * 2] { a.:xy }", "E0053"),
		("fun f(a: [f32 * 3]) -> f32 { a.dot(a) }", "E0012"),
		("fun f(a: [f32 * 3]) -> f32 { a.x }", "E0012"),
		("fun f() -> [f32 * 3] { [f32 * 3](1.0, 2.0, 3.0) }", "E0016"),
	] {
		env.check_err(body, code);
	}
}

#[test]
fn e2e_shader_stage_functions_are_gpu_only() {
	let env = QwTestEnv::new("stage_fns_gpu_only");
	for (body, code) in [
		("use core::gpu::*;\nfun f() -> u32 { vertex_id() }", "E0006"),
		("use core::gpu::*;\nfun f() { discard(); }", "E0006"),
		("fun f(v: f32) -> f32 { v.fwidth() }", "E0012"),
	] {
		env.check_err(body, code);
	}
}


#[test]
fn e2e_windows_exec_links_pe() {
	let env = QwTestEnv::new("win_exec");
	let exe = env.compile_windows(
		r#"
![C]
fun exit(code: i32);

![entry]
pub fun main() {
	exit(42);
}
"#,
		"exec",
		"prog.exe",
	);
	let (is_dll, _) = pe_exports(&fs::read(exe).unwrap());
	assert!(!is_dll);
}

#[test]
fn e2e_windows_shared_exports_only_pub() {
	let env = QwTestEnv::new("win_dll");
	let dll = env.compile_windows(
		r#"
pub fun add(a: i32, b: i32) -> i32 { a + b }

fun twice(a: i32) -> i32 { a * 2 }

pub fun quad(a: i32) -> i32 { twice(twice(a)) }

![C]
pub fun qw_c_add(a: i32, b: i32) -> i32 { a + b }
"#,
		"shared",
		"mylib.dll",
	);
	let (is_dll, mut exports) = pe_exports(&fs::read(&dll).unwrap());
	exports.sort();
	assert!(is_dll);
	assert_eq!(exports, ["qw_4main3add", "qw_4main4quad", "qw_c_add"]);
	assert!(
		dll.with_file_name("mylib.dll.a").is_file(),
		"import library missing"
	);
}

#[test]
fn e2e_windows_shared_links_what_llvm_calls() {
	let env = QwTestEnv::new("win_dll_memset");
	let dll = env.compile_windows(
		r#"
pub fun zeros() -> [u8; 4096] { [0; 4096] }

pub fun rest(a: f32, b: f32) -> f32 { a % b }
"#,
		"shared",
		"mylib.dll",
	);
	let bytes = fs::read(&dll).unwrap();
	for name in ["memmove", "fmodf"] {
		assert!(bytes.windows(name.len()).any(|w| w == name.as_bytes()), "{name} is not imported");
	}
	let mut exports = pe_exports(&bytes).1;
	exports.sort();
	assert_eq!(exports, ["qw_4main4rest", "qw_4main5zeros"]);
}

#[test]
fn e2e_windows_shared_rejects_so_name() {
	let env = QwTestEnv::new("win_dll_name");
	let main_path = env.write_src("main.qw", "pub fun f() {}\n");
	let out = Command::new(QwTestEnv::qw_bin())
		.args([
			"compile",
			"--path",
			main_path.to_str().unwrap(),
			"--target",
			"x86_64-windows-gnu",
			"--link",
			"shared",
			"-o",
			env.dir.join("libf.so").to_str().unwrap(),
		])
		.output()
		.expect("failed to execute QW compiler");
	assert!(!out.status.success());
	assert!(String::from_utf8_lossy(&out.stderr).contains("'.dll' extension"));
}


// `sys` shows only its platform-neutral face: `sys::IO` and `sys::Mem` come from a private
// module through `pub use`, so a dependent crate must see re-exports.
const SYS_USER: &str = r#"
use sys::{IO, Mem};
use sys::base::mem::{ProtFlags, MapFlags};

![C]
fun exit(code: i32);

![entry]
pub fun main() {
	let size: usize = 4096;
	let p = Mem::map(size, ProtFlags::Read | ProtFlags::Write, MapFlags::Private | MapFlags::Anonymous);
	unsafe { p.^ = 104 as u8; }
	let n = IO::write(IO::stdout(), unsafe { p as ^u8 }, 1 as usize);
	Mem::unmap(p, size);
	exit(n.unwrap_or(0 as usize) as i32 + 40);
}
"#;

impl QwTestEnv {
	/// Builds a copy of `libs/sys` for `target` and returns the directory dependents link against.
	fn build_sys(&self, target: &str) -> PathBuf {
		let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../libs/sys");
		let dir = self.dir.join("sys");
		fs::create_dir_all(&dir).unwrap();
		fs::copy(src.join("qw.conf"), dir.join("qw.conf")).unwrap();
		let status = Command::new("cp")
			.arg("-r")
			.arg(src.join("src"))
			.arg(&dir)
			.status()
			.unwrap();
		assert!(status.success());

		let out = Command::new(Self::qw_bin())
			.args(["build", "--target", target])
			.current_dir(&dir)
			.output()
			.expect("failed to execute qw build for sys");
		assert!(
			out.status.success(),
			"qw build of sys failed.\nstdout:\n{}\nstderr:\n{}",
			String::from_utf8_lossy(&out.stdout),
			String::from_utf8_lossy(&out.stderr)
		);
		dir.join("build").join(target).join("debug")
	}

	fn compile_against_sys(&self, target: &str, src: &str, out_name: &str) -> (Output, PathBuf) {
		let sys = self.build_sys(target);
		let main_path = self.write_src("main.qw", src);
		let outdir = self.dir.join("out");
		fs::create_dir_all(&outdir).unwrap();
		let out_path = self.dir.join(out_name);
		let rtl = Self::rtl_dir().parent().unwrap().join(target);

		let out = Command::new(Self::qw_bin())
			.args([
				"compile",
				"--path",
				main_path.to_str().unwrap(),
				"--outdir",
				outdir.to_str().unwrap(),
				"--target",
				target,
				"--link",
				"exec",
				"--start-routine",
				"cqrt",
				"--rtl",
				rtl.to_str().unwrap(),
				"--dep",
				&format!("sys={}", sys.display()),
				"-o",
				out_path.to_str().unwrap(),
			])
			.output()
			.expect("failed to execute QW compiler");
		(out, out_path)
	}

	fn compile_with_sys(&self, target: &str, out_name: &str) -> PathBuf {
		let (compile, out_path) = self.compile_against_sys(target, SYS_USER, out_name);
		assert!(
			compile.status.success(),
			"compilation failed.\nstdout:\n{}\nstderr:\n{}",
			String::from_utf8_lossy(&compile.stdout),
			String::from_utf8_lossy(&compile.stderr)
		);
		out_path
	}
}

// Runs a Linux executable.
#[cfg(target_os = "linux")]
#[test]
fn e2e_sys_reexports_platform_io_linux() {
	let env = QwTestEnv::new("sys_linux");
	let exe = env.compile_with_sys("x86_64-linux-gnu", "prog");
	let run = Command::new(&exe).output().unwrap();
	assert_eq!(run.stdout, b"h");
	assert_eq!(run.status.code(), Some(41));
}

#[test]
fn e2e_sys_windows_imports_kernel32() {
	let env = QwTestEnv::new("sys_windows");
	let exe = env.compile_with_sys("x86_64-windows-gnu", "prog.exe");
	let bytes = fs::read(&exe).unwrap();
	let (is_dll, _) = pe_exports(&bytes);
	assert!(!is_dll);
	for name in ["GetStdHandle", "WriteFile", "VirtualAlloc", "VirtualFree"] {
		assert!(
			bytes.windows(name.len()).any(|w| w == name.as_bytes()),
			"`{name}` is not imported"
		);
	}

	// Runs it too: directly on Windows, elsewhere where Wine is installed.
	let run = if cfg!(windows) {
		Command::new(&exe).output()
	} else {
		Command::new("wine")
			.arg(&exe)
			.env("WINEDEBUG", "-all")
			.output()
	};
	if let Ok(run) = run {
		assert_eq!(run.stdout, b"h");
		assert_eq!(run.status.code(), Some(41));
	}
}

#[test]
fn e2e_private_module_is_not_exported() {
	let env = QwTestEnv::new("sys_private");
	let (out, _) = env.compile_against_sys(
		"x86_64-linux-gnu",
		r#"
use sys::linux::IO;

![entry]
pub fun main() {
	IO::stdout();
}
"#,
		"prog",
	);
	let stderr = String::from_utf8_lossy(&out.stderr);
	assert!(!out.status.success());
	assert!(
		stderr.contains("E0006") && stderr.contains("`linux`"),
		"{stderr}"
	);
}

#[test]
fn e2e_phase1_uniq_copy_drop_unsafecell_linear() {
	let env = QwTestEnv::new("phase1_core_items");
	let code = env.compile_and_run(
		r#"
use core::marker::Copy;
use core::ops::Drop;
use core::cell::UnsafeCell;

![C]
fun exit(code: i32);

struct Point {
	x: i32;
	y: i32;
}

impl Point: Copy {}

![linear]
struct Token {
	code: i32;
}

impl Token {
	fun consume(self) -> i32 {
		self.code
	}
}

struct Guard {
	val: i32;
}

impl Guard: Drop {
	fun drop(self) {}
}

fun bump(p: &uniq i32) {
	p.^ += 10;
}

![entry]
pub fun main() {
	let cell = UnsafeCell::<i32>::new(20);
	unsafe {
		let ptr = cell.get();
		ptr.^ += 2;
	}
	var x = cell.into_inner();
	bump(x.&uniq);
	let tok = Token { code: 10 };
	let g = Guard { val: 0 };
	g.drop();
	let p = Point { x: x, y: tok.consume() };
	exit(p.x + p.y);
}
"#,
	);
	assert_eq!(code, 42);

	// Duplicate `![linear]` or `![linear = 1]` must be rejected.
	env.check_err("![linear] ![linear] struct S { a: i32; }", "E001a");
	env.check_err("![linear = 1] struct S { a: i32; }", "E0063");
}

#[test]
fn e2e_phase2_move_copy_linear_errors() {
	let env = QwTestEnv::new("phase2_move_linear");

	// Use of moved non-Copy struct must fail with E0071.
	env.check_err(
		r#"
struct Boxed { v: i32; }
fun take(b: Boxed) -> i32 { b.v }
pub fun main() {
	let b = Boxed { v: 1 };
	let _a = take(b);
	let _c = take(b);
}
"#,
		"E0071",
	);

	// Conditional move in `if` branch makes `b` maybe-moved after `if`.
	env.check_err(
		r#"
struct Boxed { v: i32; }
fun take(b: Boxed) -> i32 { b.v }
pub fun f(cond: bool) {
	let b = Boxed { v: 1 };
	if cond {
		let _a = take(b);
	}
	let _c = take(b);
}
"#,
		"E0071",
	);

	// Unconsumed `![linear]` local at scope exit must fail with E0072.
	env.check_err(
		r#"
![linear]
struct Handle { fd: i32; }
pub fun f() {
	let _h = Handle { fd: 3 };
}
"#,
		"E0072",
	);

	// Unconsumed `![linear]` temporary statement must fail with E0072.
	env.check_err(
		r#"
![linear]
struct Handle { fd: i32; }
pub fun f() {
	Handle { fd: 3 };
}
"#,
		"E0072",
	);

	// `![linear]` type cannot implement `Copy` or `Drop` (E0073).
	env.check_err(
		r#"
use core::marker::Copy;
![linear]
struct Handle { fd: i32; }
impl Handle: Copy {}
"#,
		"E0073",
	);
	env.check_err(
		r#"
use core::ops::Drop;
![linear]
struct Handle { fd: i32; }
impl Handle: Drop { fun drop(self) {} }
"#,
		"E0073",
	);

	// Type cannot implement both `Copy` and `Drop` (E0074).
	env.check_err(
		r#"
use core::marker::Copy;
use core::ops::Drop;
struct S { v: i32; }
impl S: Copy {}
impl S: Drop { fun drop(self) {} }
"#,
		"E0074",
	);
}

#[test]
fn e2e_phase3_borrow_checker() {
	let env = QwTestEnv::new("phase3_borrowck");

	// Valid: Polonius non-lexical borrow ends after last use, disjoint field borrows, and two-phase borrow.
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

struct Pair {
	a: i32;
	b: i32;
}

struct Bag {
	total: i32;
	count: i32;
}

impl Bag {
	fun len(&self) -> i32 { self.count }
	fun push(&uniq self, v: i32) {
		self.total += v;
		self.count += 1;
	}
}

fun read_two(x: &i32, y: &i32) -> i32 {
	x.^ + y.^
}

fun bump(p: &uniq i32, by: i32) {
	p.^ += by;
}

![entry]
pub fun main() {
	// 1. Non-lexical lifetime: `r` is dead after `bump`, so `x` can be mutated again.
	var x = 10;
	let r = x.&uniq;
	bump(r, 5);
	x += 5;

	// 2. Disjoint field borrows (`p.a.&uniq` and `p.b.&uniq` coexist).
	var p = Pair { a: 10, b: 11 };
	let pa = p.a.&uniq;
	let pb = p.b.&uniq;
	bump(pa, 1);
	bump(pb, 0);
	let sum_p = pa.^ + pb.^; // 11 + 11 = 22
	var bag = Bag { total: 0, count: 1 };
	// 3. Two-phase borrow: `bag.push(bag.len())`
	bag.push(bag.len()); // total = 1, count = 2
	exit(x + sum_p - bag.total + 1); // 20 + 22 - 1 + 1 = 42
}
"#,
	);
	assert_eq!(code, 42);

	// Conflicting unique + shared borrow while both are live (E0075).
	env.check_err(
		r#"
fun use_both(a: &i32, b: &uniq i32) -> i32 { a.^ + b.^ }
pub fun f() {
	var x = 1;
	let r1 = x.&;
	let r2 = x.&uniq;
	let _ = use_both(r1, r2);
}
"#,
		"E0075",
	);

	// Conflicting unique + unique borrow while both are live (E0075).
	env.check_err(
		r#"
fun use_both(a: &uniq i32, b: &uniq i32) -> i32 { a.^ + b.^ }
pub fun f() {
	var x = 1;
	let r1 = x.&uniq;
	let r2 = x.&uniq;
	let _ = use_both(r1, r2);
}
"#,
		"E0075",
	);

	// Mutating a borrowed variable while its reference is still live (E0076).
	env.check_err(
		r#"
pub fun f() -> i32 {
	var x = 1;
	let r = x.&;
	x = 2;
	r.^
}
"#,
		"E0076",
	);

	// Returning a reference to a local variable or by-value parameter (E0077).
	env.check_err(
		r#"
pub fun dangling() -> &i32 {
	let x = 42;
	x.&
}
"#,
		"E0077",
	);
	env.check_err(
		r#"
pub fun dangling_param(a: i32) -> &i32 {
	a.&
}
"#,
		"E0077",
	);
	env.check_err(
		r#"
pub fun dangling_reborrow() -> &uniq i32 {
	var x = 42;
	let r = x.&uniq;
	r
}
"#,
		"E0077",
	);
}

#[test]
fn e2e_phase4_lifetimes() {
	let env = QwTestEnv::new("phase4_lifetimes");

	// Valid: `&@x`, `&@(x, y)`, `&@self`, `&.a`, `&._`, and caller-side precision
	// (`first(a.&, b.&)` only borrows `a`, so `b` can be mutated while `r` is still live!).
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

struct Box2 {
	v: i32;
}

impl Box2 {
	fun get(&self) -> &@self i32 {
		self.v.&
	}
}

fun first(x: &i32, y: &i32) -> &@x i32 {
	let _ = y.^;
	x
}

fun pick(cond: bool, x: &i32, y: &i32) -> &@(x, y) i32 {
	if cond { x } else { y }
}

fun with_named(x: &.a i32) -> &.a i32 {
	x
}

![entry]
pub fun main() {
	var a = 20;
	var b = 10;
	let r = first(a.&, b.&);
	// `r` is bound only to `@x` (`a`), so mutating `b` while `r` is live MUST succeed!
	b = 22;
	let sum1 = r.^ + b; // 20 + 22 = 42

	let p = pick(true, a.&, b.&);
	let bx = Box2 { v: 0 };
	let _g = bx.get();
	let _n = with_named(p);
	exit(sum1);
}
"#,
	);
	assert_eq!(code, 42);

	// Callee violates declared `@x` lifetime by returning `y` (E0078).
	env.check_err(
		r#"
pub fun bad_first(x: &i32, y: &i32) -> &@x i32 {
	let _ = x.^;
	y
}
"#,
		"E0078",
	);

	// Callee violates declared `@x` lifetime by returning `if cond { x } else { y }` (E0078).
	env.check_err(
		r#"
pub fun bad_pick(cond: bool, x: &i32, y: &i32) -> &@x i32 {
	if cond { x } else { y }
}
"#,
		"E0078",
	);

	// Caller mutates `a` while `r = first(a.&, b.&)` (`&@x`) is still live (E0076).
	env.check_err(
		r#"
fun first(x: &i32, y: &i32) -> &@x i32 {
	let _ = y.^;
	x
}
pub fun f() -> i32 {
	var a = 1;
	var b = 2;
	let r = first(a.&, b.&);
	a = 99;
	r.^
}
"#,
		"E0076",
	);

	// Unknown `@param` name in return type (E0079).
	env.check_err(
		r#"
pub fun bad_name(x: &i32) -> &@nope i32 {
	x
}
"#,
		"E0079",
	);

	// Non-reference parameter (`c: bool`) cannot be named in `@(...)` (E007a).
	env.check_err(
		r#"
pub fun bad_non_ref(a: &i32, b: &i32, c: bool) -> &@(a, b, c) i32 {
	if c { a } else { b }
}
"#,
		"E007a",
	);
}


#[test]
fn e2e_phase5_partial_borrows() {
	let env = QwTestEnv::new("phase5_partial_borrows");

	// Positive: disjoint partial borrows, partial method receiver, auto-coercion, narrowing.
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

struct State {
	data: i32;
	stat: i32;
	extra: i32;
}

impl State {
	fun tick(&{data, uniq stat} self) {
		self.stat = self.stat + self.data;
	}
}

fun read_data(v: &{data} State) -> i32 {
	v.data
}

fun bump_stat(v: &{data, uniq stat} State) {
	v.stat = v.stat + read_data(v);
}

![entry]
pub fun main() {
	var s = State { data: 5, stat: 10, extra: 1 };

	// Simultaneous disjoint partial borrows sharing `data` and uniquely mutating `stat` & `extra`:
	{
		let v1 = s.&{data, uniq stat};
		let v2 = s.&{data, uniq extra};
		v1.stat = v1.stat + v1.data;
		v2.extra = v2.extra + v2.data;
	}

	// Calling partial-borrow method `tick(&{data, uniq stat} self)` while `s.extra` is uniquely borrowed:
	{
		let ex = s.extra.&uniq;
		s.tick();
		ex.^ = ex.^ + 2;
	}

	// Auto-coercion from `&uniq State` -> `&{data, uniq stat} State` and `&State` -> `&{data} State`:
	bump_stat(s.&uniq);
	let d = read_data(s.&);

	// Expected: stat = 10 + 5 + 5 + 5 = 25; extra = 1 + 5 + 2 = 8; d = 5 => total = 38
	exit(s.stat + s.extra + d);
}
"#,
	);
	assert_eq!(code, 38);

	// Negative 1: Accessing a field not listed in the partial borrow (E0081).
	env.check_err(
		r#"
struct State { data: i32; stat: i32; extra: i32; }
pub fun bad(v: &{data, uniq stat} State) -> i32 {
	v.extra
}
"#,
		"E0081",
	);

	// Negative 2: Mutating a shared field inside a partial borrow (E0009).
	env.check_err(
		r#"
struct State { data: i32; stat: i32; }
pub fun bad(v: &{data, uniq stat} State) {
	v.data = 99;
}
"#,
		"E0009",
	);

	// Negative 3: Dereferencing the whole struct through a partial borrow (E0082).
	env.check_err(
		r#"
struct State { data: i32; stat: i32; }
pub fun bad(v: &{data, uniq stat} State) {
	let _ = v.^;
}
"#,
		"E0082",
	);

	// Negative 4: Duplicate field in partial borrow (E0080).
	env.check_err(
		r#"
struct State { data: i32; stat: i32; }
pub fun bad(v: &{data, uniq data} State) -> i32 {
	v.data
}
"#,
		"E0080",
	);

	// Negative 5: Partial borrow on non-struct type (E007f).
	env.check_err(
		r#"
pub fun bad(v: &{x} i32) -> i32 {
	let _ = v;
	0
}
"#,
		"E007f",
	);

	// Negative 6: Mutating a field on the caller while it is in an active partial borrow (E0076).
	env.check_err(
		r#"
struct State { data: i32; stat: i32; }
pub fun bad() -> i32 {
	var s = State { data: 1, stat: 2 };
	let v = s.&{data, uniq stat};
	s.stat = 99;
	v.stat
}
"#,
		"E0076",
	);

	// Negative 7: Taking `&uniq` of a field that is shared-borrowed in a partial borrow (E0075).
	env.check_err(
		r#"
struct State { data: i32; stat: i32; }
pub fun bad() -> i32 {
	var s = State { data: 1, stat: 2 };
	let v = s.&{data, uniq stat};
	let _r = s.data.&uniq;
	v.data
}
"#,
		"E0075",
	);

	// Negative 8: Calling partial-borrow method when a conflicting field is borrowed (E0075).
	env.check_err(
		r#"
struct State { data: i32; stat: i32; extra: i32; }
impl State {
	fun tick(&{data, uniq stat} self) { self.stat = self.stat + self.data; }
}
pub fun bad() -> i32 {
	var s = State { data: 1, stat: 2, extra: 3 };
	let r = s.stat.&;
	s.tick();
	r.^
}
"#,
		"E0075",
	);

	// Negative 9: Widening a partial borrow `&{data} State` back to full `&State`.
	env.check_err(
		r#"
struct State { data: i32; stat: i32; }
fun need_full(s: &State) -> i32 { s.stat }
pub fun bad(v: &{data} State) -> i32 {
	need_full(v)
}
"#,
		"mismatched types",
	);
}


#[test]
fn e2e_mir_runtime_drop_and_drop_flags() {
	let env = QwTestEnv::new("mir_runtime_drop");

	// Verifies that `qwc_lir_gen` executes MIR-elaborated `Drop::drop(self)`:
	// 1. LIFO scope-exit drops (b then a)
	// 2. Overwrite drops previous value
	// 3. Conditional move uses runtime drop flag (no double-drop, no leak)
	// 4. Early return drops live locals before returning
	let code = env.compile_and_run(
		r#"
use core::ops::Drop;

![C]
fun exit(code: i32);

var SCORE: i32 = 0;

struct Guard {
	id: i32;
}

impl Guard: Drop {
	fun drop(self) {
		SCORE = SCORE + self.id;
	}
}

fun consume(_g: Guard) {}

fun maybe_consume(cond: bool, id: i32) {
	let g = Guard { id: id };
	if cond {
		consume(g);
	}
}

fun early_ret(id: i32) -> i32 {
	let g = Guard { id: id };
	ret 7;
}

![entry]
pub fun main() {
	// 1. Scope exit drops a (1) and b (2) -> +3
	{
		let _a = Guard { id: 1 };
		let _b = Guard { id: 2 };
	}

	// 2. Overwrite drops old (4), scope exit drops new (8) -> +12
	{
		var x = Guard { id: 4 };
		x = Guard { id: 8 };
	}

	// 3. Conditional drop flag:
	//    cond=true  -> consumed & dropped once (+16)
	//    cond=false -> dropped at scope exit once (+32)
	maybe_consume(true, 16);
	maybe_consume(false, 32);

	// 4. Early return drops g (+64) and returns 7
	let r = early_ret(64);

	// Total: 1 + 2 + 4 + 8 + 16 + 32 + 64 + 7 = 134
	exit(SCORE + r);
}
"#,
	);
	assert_eq!(code, 134);
}


#[test]
fn e2e_phase6_variant_and_array_drop() {
	let env = QwTestEnv::new("phase6_variant_array_drop");

	let code = env.compile_and_run(
		r#"
use core::ops::Drop;
use core::option::Option;

![C]
fun exit(code: i32);

var SCORE: i32 = 0;

struct Guard {
	id: i32;
}

impl Guard: Drop {
	fun drop(self) {
		SCORE = SCORE + self.id;
	}
}

variant Holder {
	Empty,
	One(Guard),
	Pair((Guard, Guard)),
}

![entry]
pub fun main() {
	// 1. Option<Guard>: Some(+1), None(+0)
	{
		let _a: ?Guard = Option::<Guard>::Some(Guard { id: 1 });
		let _b: ?Guard = Option::<Guard>::None;
	}

	// 2. Custom multi-case variant: One(+2), Pair(+4, +8), Empty(+0)
	{
		let _e = Holder::Empty;
		let _o = Holder::One(Guard { id: 2 });
		let _p = Holder::Pair(Guard { id: 4 }, Guard { id: 8 });
	}

	// 3. Fixed array [3]Guard: +16 + 32 + 64
	{
		let _arr: [Guard; 3] = [Guard { id: 16 }, Guard { id: 32 }, Guard { id: 64 }];
	}

	// Total: 1 + 2 + 4 + 8 + 16 + 32 + 64 = 127
	exit(SCORE);
}
"#,
	);
	assert_eq!(code, 127);
}


#[test]
fn e2e_phase6_unified_trait_and_dyn() {
	let env = QwTestEnv::new("phase6_unified_trait_dyn");

	// Positive: same `trait` used for static dispatch AND `&dyn Trait` / `&uniq dyn Trait`.
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

trait Counter {
	fun get(&self) -> i32;
	fun add(&uniq self, n: i32);
}

struct Boxed {
	val: i32;
}

impl Boxed: Counter {
	fun get(&self) -> i32 { self.val }
	fun add(&uniq self, n: i32) { self.val = self.val + n; }
}

generic<T> reqs T: Counter {
	fun accept_static(_x: &T) {}
}

fun read_dyn(x: &dyn Counter) -> i32 {
	x.get()
}

fun bump_dyn(x: &uniq dyn Counter, n: i32) {
	x.add(n);
}

![entry]
pub fun main() {
	var b = Boxed { val: 10 };
	accept_static::<Boxed>(b.&);
	let s = b.get();
	bump_dyn(b.&uniq as &uniq dyn Counter, 15);
	let d = read_dyn(b.& as &dyn Counter);
	// s = 10, d = 25 -> 35
	exit(s + d);
}
"#,
	);
	assert_eq!(code, 35);

	// Negative 1: `dyn` on a non-trait (E0084).
	env.check_err(
		r#"
struct Foo { x: i32; }
pub fun bad(x: &dyn Foo) {}
"#,
		"E0084",
	);

	// Negative 2: `dyn` on a trait with a by-value `self` method (E0085).
	env.check_err(
		r#"
trait Consumer {
	fun consume(self) -> i32;
}
pub fun bad(x: &dyn Consumer) {}
"#,
		"E0085",
	);

	// Negative 3: `dyn` on a trait with a method returning `Self` (E0085).
	env.check_err(
		r#"
trait Cloner {
	fun clone_me(&self) -> Self;
}
pub fun bad(x: &dyn Cloner) {}
"#,
		"E0085",
	);
}


#[test]
fn e2e_phase6_poly_mut_and_sam_traits() {
	let env = QwTestEnv::new("phase6_poly_mut_sam");

	// Positive: `&?uniq self`, `&?uniq` free fn, SAM `Trait(receiver?, Args...) -> Ret?` (with optional `-> ()`).
	let code = env.compile_and_run(
		r#"
![C]
fun exit(code: i32);

struct CellBox {
	x: i32;
}

impl CellBox {
	fun get(&?uniq self) -> &?uniq i32 {
		self.x.&?uniq
	}
}

fun id_ref(r: &?uniq i32) -> &?uniq i32 {
	r
}

generic<A, R = ()> {
	trait Mapper {
		fun call(&?uniq self, a: A) -> R;
	}
}

trait Action {
	fun run(&self);
}

struct AddK {
	k: i32;
}

impl AddK: Mapper<i32, i32> {
	fun call(&?uniq self, a: i32) -> i32 {
		self.k + a
	}
}

var ACTION_RAN: i32 = 0;

struct Ping {}

impl Ping: Action {
	fun run(&self) {
		ACTION_RAN = 5;
	}
}

generic<F> reqs F: Mapper(&, i32) -> i32 {
	fun check_map_bound(_f: &F) {}
}

generic<A> reqs A: Action(&) {
	fun check_action_bound(_a: &A) {}
}

fun invoke_dyn_map(f: &dyn Mapper(&, i32) -> i32, v: i32) -> i32 {
	f.call(v)
}

fun invoke_dyn_action(a: &dyn Action(&)) {
	a.run();
}

![entry]
pub fun main() {
	let imm = CellBox { x: 10 };
	let r1: &i32 = imm.get();
	let r1_id: &i32 = id_ref(r1);

	var mutb = CellBox { x: 20 };
	let r2: &uniq i32 = mutb.get();
	r2.^ = 30;
	let r2_id: &uniq i32 = id_ref(mutb.get());
	r2_id.^ = r2_id.^ + 2;

	// Explicit shared borrow of `var` via `&?uniq self`
	let r3: &i32 = mutb.&.get();

	let m = AddK { k: 7 };
	check_map_bound::<AddK>(m.&);
	let m1 = m.call(3);
	let m2 = invoke_dyn_map(m.& as &dyn Mapper(&, i32) -> i32, 8);

	let p = Ping {};
	check_action_bound::<Ping>(p.&);
	invoke_dyn_action(p.& as &dyn Action(&));

	// r1_id=10, r3=32, m1=10, m2=15, ACTION_RAN=5 -> 72
	exit(r1_id.^ + r3.^ + m1 + m2 + ACTION_RAN);
}
"#,
	);
	assert_eq!(code, 72);

	// Negative 1: Taking `&?uniq` of an immutable `let` variable (E0089).
	env.check_err(
		r#"
pub fun bad() {
	let x: i32 = 1;
	let _r = x.&?uniq;
}
"#,
		"E0089",
	);

	// Negative 2: Cannot mutate through `&?uniq self`.
	env.check_err(
		r#"
struct S { x: i32; }
impl S {
	fun bad(&?uniq self) {
		self.x = 5;
	}
}
"#,
		"immutable",
	);

	// Negative 3: SAM syntax on a non-trait (E0086).
	env.check_err(
		r#"
struct NotATrait { x: i32; }
pub fun bad(x: &NotATrait(i32)) {}
"#,
		"E0086",
	);

	// Negative 4: SAM syntax on a 2-method trait (E0087).
	env.check_err(
		r#"
trait TwoMethods {
	fun a(&self);
	fun b(&self);
}
pub fun bad(x: &dyn TwoMethods(&)) {}
"#,
		"E0087",
	);

	// Negative 5: Incompatible receiver in SAM syntax (E0088).
	env.check_err(
		r#"
trait ReadOnly {
	fun read(&self) -> i32;
}
pub fun bad(x: &dyn ReadOnly(&uniq) -> i32) {}
"#,
		"E0088",
	);
}

/// Integers of any width: arithmetic, casts, layout, struct fields and enum bases.
#[test]
#[cfg(target_os = "linux")]
fn e2e_phase7_int_widths() {
	let env = QwTestEnv::new("phase7_int_widths");
	let code = env.compile_and_run(
		r#"
use core::sync::atomic::*;
use core::ptr::Volatile;
![C] fun exit(code: i32);
enum Color: u12 { Red = 0, Big = 4000, }
![entry] pub fun main() {
	let one: u1 = 1;
	let m: i7 = -63;
	let big: u100 = 0x1_0000_0000_0000_0000_0000;
	let z = (big >> 80) as u32;
	if z != 1 { exit(1); }
	if (m as i32) != -63 { exit(2); }
	if one != 1 { exit(3); }
	if core::size_of::<u100>() != 16 { exit(4); }
	if core::size_of::<u12>() != 2 { exit(5); }
	if core::size_of::<?u12>() != 4 { exit(6); }
	let trunc = 0x1fff as u32 as u12;
	if trunc != 0xfff { exit(7); }
	let sx = (m as i12) as i32;
	if sx != -63 { exit(8); }
	let c = Color::Big;
	if (c as u12) != 4000 { exit(9); }
	if m > 3 { exit(10); }
	if (m >> 1) != -32 { exit(11); }
	if (-m) != 63 { exit(12); }
	exit(42);
}
"#,
	);
	assert_eq!(code, 42);
}

/// Odd widths in struct fields, with suffixes and compound assignment.
#[test]
#[cfg(target_os = "linux")]
fn e2e_phase7_int_width_fields() {
	let env = QwTestEnv::new("phase7_int_width_fields");
	let code = env.compile_and_run(
		r#"
![C] fun exit(code: i32);
struct S { a: u12; b: i48; }
![entry] pub fun main() {
	let x: u12 = 4000;
	let y: u12 = x + 95_u12;
	var n: i48 = -5;
	n += 10;
	let s = S { a: y, b: n };
	if s.a == 4095 && s.b == 5 && (y as i32) == 4095 { exit(42); }
	exit(1);
}
"#,
	);
	assert_eq!(code, 42);
}

/// Endian integers keep their byte order in memory.
#[test]
#[cfg(target_os = "linux")]
fn e2e_phase7_endian() {
	let env = QwTestEnv::new("phase7_endian");
	let code = env.compile_and_run(
		r#"
![C] fun exit(code: i32);
struct Hdr { len: u16be; sum: u16be; id: u32le; }
![entry] pub fun main() {
	let h = Hdr { len: u16be::from_native(0x1234), sum: u16be::from_native(1), id: u32le::from_native(0x11223344) };
	let p = unsafe { h.& as ^Hdr as ^u8 };
	let b0 = unsafe { p.^ };
	if b0 != 0x12 { exit(1); }
	if h.len.to_native() != 0x1234 { exit(2); }
	let q = unsafe { h.id.& as ^u32le as ^u8 };
	if unsafe { q.^ } != 0x44 { exit(3); }
	if h.id.to_native() != 0x11223344 { exit(4); }
	if h.sum == h.len { exit(5); }
	let i = i64be::from_native(-2);
	if i.to_native() != -2 { exit(6); }
	let s: u32 = 0x01020304;
	if s.swap_bytes() != 0x04030201 { exit(7); }
	exit(42);
}
"#,
	);
	assert_eq!(code, 42);
}

/// Widths out of range, and no implicit conversion between widths or byte orders.
#[test]
fn e2e_phase7_int_errors() {
	let env = QwTestEnv::new("phase7_int_errors");
	for (src, expected) in [
		(r#"pub fun f(c: u129) {}"#, "E008a"),
		(r#"pub fun f(c: i0) {}"#, "E008a"),
		(r#"pub fun f(c: u012) {}"#, "E0006"),
		(r#"pub fun f(a: u12) -> u13 { a }"#, "E000c"),
		(r#"pub fun f() -> u12 { 4096 }"#, "E0004"),
		(
			r#"pub fun f(a: u12) -> u12 { a.swap_bytes() }"#,
			"swap_bytes",
		),
		(
			r#"pub fun g(c: &u32) {} pub fun f(c: &u32be) { g(c); }"#,
			"E000c",
		),
		(r#"pub fun f(c: u32be) -> u32 { c }"#, "E000c"),
		(r#"pub fun f(c: u32) -> u32be { c }"#, "E000c"),
		(r#"pub fun f(c: u32be) -> u32be { c + c }"#, "E0016"),
	] {
		env.check_err(src, expected);
	}
}

/// Wrapping, saturating and checked arithmetic at the limits.
#[test]
#[cfg(target_os = "linux")]
fn e2e_phase7_overflow_arithmetic() {
	let env = QwTestEnv::new("phase7_overflow_arithmetic");
	let code = env.compile_and_run(
		r#"
![C] fun exit(code: i32);
![entry] pub fun main() {
	let a: u8 = 250;
	let b: i8 = -100;
	let z: u64 = 1;
	if a.saturating_add(10) != 255 { exit(1); }
	if a.wrapping_add(10) != 4 { exit(2); }
	if z.saturating_sub(5) != 0 { exit(3); }
	if b.saturating_sub(100) != -127 - 1 { exit(4); }
	if b.saturating_mul(2) != -127 - 1 { exit(5); }
	if b.saturating_mul(-2) != 127 { exit(6); }
	if a.saturating_mul(2) != 255 { exit(7); }
	match a.checked_add(10) { Some(v) => exit(8), None => {} };
	match a.checked_add(5) { Some(v) => { if v != 255 { exit(9); } }, None => exit(10) };
	match b.checked_mul(2) { Some(v) => exit(11), None => {} };
	match z.checked_sub(2) { Some(v) => exit(12), None => {} };
	let w: u12 = 4090;
	if w.saturating_add(100) != 4095 { exit(13); }
	if w.wrapping_add(10) != 4 { exit(14); }
	match w.checked_add(10) { Some(v) => exit(15), None => {} };
	let m: i128 = -7;
	if m.saturating_mul(3) != -21 { exit(16); }
	// Saturating operators `+|`, `-|`, `*|`
	if (a +| 10) != 255 { exit(17); }
	if (z -| 5) != 0 { exit(18); }
	if (b -| 100) != -127 - 1 { exit(19); }
	if (a *| 2) != 255 { exit(20); }
	if (b *| 2) != -127 - 1 { exit(21); }
	if (b *| -2) != 127 { exit(22); }
	if (w +| 100) != 4095 { exit(23); }
	exit(42);
}
"#,
	);
	assert_eq!(code, 42);
}

/// Checked arithmetic gives an option.
#[test]
fn e2e_phase7_overflow_errors() {
	let env = QwTestEnv::new("phase7_overflow_errors");
	env.check_err(r#"pub fun f(a: u8) -> u8 { a.checked_add(1) }"#, "E000c");
	env.check_err(r#"pub fun f(a: f32) -> f32 { a +| 1.0 }"#, "AddSat");
}

/// Volatile blocks and `Volatile<T>` registers, next to the niches.
#[test]
#[cfg(target_os = "linux")]
fn e2e_phase7_volatile() {
	let env = QwTestEnv::new("phase7_volatile");
	let code = env.compile_and_run(
		r#"
use core::num::NonZero;
use core::ptr::NonNull;
use core::ptr::Volatile;
![C] fun exit(code: i32);
struct Uart { data: Volatile<u32>; status: Volatile<u32>; }
![entry] pub fun main() {
	if core::size_of::<?NonZero<u32>>() != 4 { exit(1); }
	if core::size_of::<?NonNull<u32>>() != 8 { exit(2); }
	match NonZero::<u32>::new(0) { Some(v) => exit(3), None => {} };
	match NonZero::<u32>::new(9) { Some(v) => { if v.get() != 9 { exit(4); } }, None => exit(5) };
	var x: u32 = 7;
	let nn = NonNull::<u32>::from_ref(x.&uniq);
	if unsafe { nn.as_ptr().^ } != 7 { exit(6); }
	let u = Uart { data: Volatile::<u32>::new(1), status: Volatile::<u32>::new(2) };
	u.data.write(40);
	if u.data.read() + u.status.read() != 42 { exit(7); }
	let p = unsafe { x.&uniq as ^mut u32 };
	unsafe { volatile { p.^ = 11; } }
	let r = unsafe { volatile { p.^ } };
	if r != 11 { exit(8); }
	exit(42);
}
"#,
	);
	assert_eq!(code, 42);
}

/// Volatile accesses through fields and indices, in plain and generic functions.
#[test]
#[cfg(target_os = "linux")]
fn e2e_phase7_volatile_places() {
	let env = QwTestEnv::new("phase7_volatile_places");
	let code = env.compile_and_run(
		r#"
![C] fun exit(code: i32);
struct R { a: u32; arr: [u32; 4]; }
pub fun f(r: ^mut R, i: usize) -> u32 { unsafe { volatile { r.^.arr[i] = 5; r.^.a = 2; r.^.arr[i] + r.^.a } } }
generic<T> { pub fun g(r: ^mut R, i: usize, t: T) -> u32 { unsafe { volatile { r.^.arr[i] = 5; r.^.a = 2; r.^.arr[i] + r.^.a } } } }
pub fun h(r: &uniq R) -> u32 { unsafe { volatile { r.a = 3; r.a } } }
pub fun loc() -> u32 { var i: u32 = 0; volatile { while i < 10 { i += 1; } } i }
![entry] pub fun main() { 
	var r = R { a: 0, arr: [0, 0, 0, 0] };
	let p = unsafe { r.&uniq as ^mut R };
	if f(p, 1) + g::<u8>(p, 2, 1) + h(r.&uniq) + loc() != 27 { exit(1); }
	exit(42); }
"#,
	);
	assert_eq!(code, 42);
}

/// A `volatile` block does not make a dereference safe.
#[test]
fn e2e_phase7_volatile_errors() {
	let env = QwTestEnv::new("phase7_volatile_errors");
	env.check_err(r#"pub fun f(p: ^u32) -> u32 { volatile { p.^ } }"#, "E002a");
}

/// `?NonZero<T>` and `?NonNull<T>` take no more room than the value.
#[test]
#[cfg(target_os = "linux")]
fn e2e_phase7_niches() {
	let env = QwTestEnv::new("phase7_niches");
	let code = env.compile_and_run(
		r#"
use core::num::NonZero;
use core::ptr::*;
![C] fun exit(code: i32);
pub fun f(a: [u12; 3]) -> u12 { a[1] }
struct Pair { a: u32be; b: NonZero<u16>; }
![entry] pub fun main() {
	let a: [u12; 3] = [1, 2, 3];
	if f(a) != 2 { exit(1); }
	if core::size_of::<?NonZero<u8>>() != 1 { exit(2); }
	if core::size_of::<?NonZero<u64>>() != 8 { exit(3); }
	if core::size_of::<?NonZero<i128>>() != 16 { exit(4); }
	if core::size_of::<?NonZero<usize>>() != 8 { exit(5); }
	if core::size_of::<?Pair>() != 8 { exit(6); }
	let nul = NonNull::<u8>::new(unsafe { 0 as usize as ^mut u8 });
	match nul { Some(v) => exit(7), None => {} };
	let sp: ?NonZero<i16> = NonZero::<i16>::new(-4);
	match sp { Some(v) => { if v.get() != -4 { exit(8); } }, None => exit(9) };
	if core::size_of::<?NonZero<u12>>() != 2 { exit(10); }
	match NonZero::<u12>::new(0) { Some(v) => exit(11), None => {} };
	match NonZero::<u12>::new(4095) { Some(v) => { if v.get() != 4095 { exit(12); } }, None => exit(13) };
	exit(42);
}
"#,
	);
	assert_eq!(code, 42);
}

/// `NonZero` takes integers only.
#[test]
fn e2e_phase7_niche_errors() {
	let env = QwTestEnv::new("phase7_niche_errors");
	env.check_err(
		r#"use core::num::NonZero; pub fun f(c: NonZero<bool>) {}"#,
		"E008d",
	);
}

/// Atomics through shared references.
#[test]
#[cfg(target_os = "linux")]
fn e2e_phase7_atomics() {
	let env = QwTestEnv::new("phase7_atomics");
	let code = env.compile_and_run(
		r#"
use core::sync::atomic::{Atomic, Ordering, fence};
![C] fun exit(code: i32);
fun bump(c: &Atomic<u32>) { c.fetch_add(1, Ordering::Relaxed); }
![entry] pub fun main() {
	let c = Atomic::<u32>::new(5);
	bump(c.&);
	bump(c.&);
	if c.load(Ordering::Acquire) != 7 { exit(1); }
	c.store(12, Ordering::Release);
	if c.swap(10, Ordering::AcqRel) != 12 { exit(2); }
	if c.fetch_sub(2, Ordering::SeqCst) != 10 { exit(3); }
	if c.fetch_or(3, Ordering::SeqCst) != 8 { exit(4); }
	if c.fetch_and(6, Ordering::SeqCst) != 11 { exit(5); }
	if c.fetch_xor(3, Ordering::SeqCst) != 2 { exit(6); }
	match c.compare_exchange(0, 20, Ordering::SeqCst, Ordering::Relaxed) { Ok(v) => exit(7), Err(v) => { if v != 1 { exit(8); } } };
	exit(42);
}
"#,
	);
	assert_eq!(code, 42);
}

/// Atomics of every kind of value.
#[test]
#[cfg(target_os = "linux")]
fn e2e_phase7_atomic_types() {
	let env = QwTestEnv::new("phase7_atomic_types");
	let code = env.compile_and_run(
		r#"
use core::sync::atomic::*;
![C] fun exit(code: i32);
struct Shared { hits: Atomic<u64>; ready: Atomic<bool>; ptr: Atomic<^u32>; idx: Atomic<usize>; small: Atomic<i8>; }
![entry] pub fun main() {
	let v: u32 = 77;
	let w: u32 = 78;
	let s = Shared {
		hits: Atomic::<u64>::new(0), ready: Atomic::<bool>::new(false),
		ptr: Atomic::<^u32>::new(unsafe { v.& as ^u32 }), idx: Atomic::<usize>::new(3), small: Atomic::<i8>::new(-1),
	};
	s.hits.fetch_add(0x1_0000_0000, Ordering::Relaxed);
	if s.hits.load(Ordering::SeqCst) != 0x1_0000_0000 { exit(1); }
	if s.ready.swap(true, Ordering::AcqRel) { exit(2); }
	if !s.ready.load(Ordering::Acquire) { exit(3); }
	if !s.ready.fetch_and(false, Ordering::AcqRel) { exit(4); }
	match s.ready.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire) { Ok(v) => {}, Err(v) => exit(5) };
	let old = s.ptr.swap(unsafe { w.& as ^u32 }, Ordering::SeqCst);
	if unsafe { old.^ } != 77 { exit(6); }
	if unsafe { s.ptr.load(Ordering::SeqCst).^ } != 78 { exit(7); }
	match s.ptr.compare_exchange(old, old, Ordering::SeqCst, Ordering::SeqCst) { Ok(v) => exit(8), Err(v) => { if unsafe { v.^ } != 78 { exit(9); } } };
	if s.idx.fetch_sub(1, Ordering::Relaxed) != 3 { exit(10); }
	if s.small.fetch_add(3, Ordering::Relaxed) != -1 { exit(11); }
	if s.small.load(Ordering::Relaxed) != 2 { exit(12); }
	fence(Ordering::SeqCst);
	exit(42);
}
"#,
	);
	assert_eq!(code, 42);
}

/// The operations of phase 7 inside generic functions.
#[test]
#[cfg(target_os = "linux")]
fn e2e_phase7_generic_functions() {
	let env = QwTestEnv::new("phase7_generic_functions");
	let code = env.compile_and_run(
		r#"
use core::sync::atomic::*;
use core::ptr::Volatile;
use core::num::NonZero;
![C] fun exit(code: i32);
generic<T> {
	pub fun work(c: &Atomic<u32>, p: ^mut u32, t: T) -> u32 {
		c.fetch_add(2, Ordering::SeqCst);
		let was = match c.compare_exchange(5, 9, Ordering::SeqCst, Ordering::Relaxed) { Ok(v) => v, Err(v) => 1000 };
		unsafe { volatile { p.^ = 7; p.^ += 1; p.^ |= 16; } }
		let top: u32 = 0xffff_fff0;
		let s = top.saturating_add(100);
		let k = match top.checked_add(100) { Some(v) => 1, None => 0 };
		let e = u32be::from_native(3).to_native();
		fence(Ordering::SeqCst);
		if s != 0xffff_ffff || k != 0 || e != 3 { ret 500; }
		was + c.load(Ordering::SeqCst) + unsafe { p.^ }
	}
}
generic<T> { pub fun hold(v: T) -> T { let a = Atomic::<T>::new(v); a.load(Ordering::SeqCst) } }
![entry] pub fun main() {
	let c = Atomic::<u32>::new(3);
	var x: u32 = 0;
	let r = work::<u8>(c.&, unsafe { x.&uniq as ^mut u32 }, 1);
	if r != 5 + 9 + 24 { exit(1); }
	if hold::<i16>(-3) != -3 { exit(2); }
	exit(42);
}
"#,
	);
	assert_eq!(code, 42);
}

/// Orderings and value types atomics refuse.
#[test]
fn e2e_phase7_atomic_errors() {
	let env = QwTestEnv::new("phase7_atomic_errors");
	for (src, expected) in [
		(
			r#"use core::sync::atomic::*; pub fun f(c: &Atomic<u32>) -> u32 { c.load(Ordering::Release) }"#,
			"E008c",
		),
		(
			r#"use core::sync::atomic::*; pub fun f(c: &Atomic<u32>) { c.store(1, Ordering::Acquire); }"#,
			"E008c",
		),
		(
			r#"use core::sync::atomic::*; pub fun f(c: &Atomic<u32>) { c.compare_exchange(1, 2, Ordering::SeqCst, Ordering::Release); }"#,
			"E008c",
		),
		(
			r#"use core::sync::atomic::*; pub fun f() { fence(Ordering::Relaxed); }"#,
			"E008c",
		),
		(
			r#"use core::sync::atomic::*; pub fun f(c: &Atomic<u32>, o: Ordering) -> u32 { c.load(o) }"#,
			"E008b",
		),
		(
			r#"use core::sync::atomic::*; pub fun f(c: &Atomic<f32>) {}"#,
			"E008d",
		),
		(
			r#"use core::sync::atomic::*; pub fun f(c: &Atomic<bool>) { c.fetch_add(true, Ordering::SeqCst); }"#,
			"E008d",
		),
	] {
		env.check_err(src, expected);
	}
}

/// The LLVM instructions behind phase 7: volatile only through pointers, no byte swap for the
/// native order, and no `readonly` on what an atomic can change.
#[test]
#[cfg(target_os = "linux")]
fn e2e_phase7_llvm_ir() {
	let env = QwTestEnv::new("phase7_llvm_ir");
	let ir = env.llvm_ir(
		r#"
use core::sync::atomic::*;
use core::ptr::Volatile;
![C] fun exit(code: i32);
pub fun va(p: ^mut u32) -> u32 {
	var local: u32 = 3;
	unsafe { volatile { p.^ = 1; p.^ += 2; local = p.^; local += 1; } }
	local
}
pub fun plain(p: ^mut u32) -> u32 { unsafe { p.^ = 1; p.^ } }
pub fun reg(r: &Volatile<u32>) -> u32 { r.read() }
pub fun at(c: &Atomic<u32>) -> u32 { fence(Ordering::Release); c.store(3, Ordering::Release); c.fetch_add(1, Ordering::Relaxed) }
pub fun ro(c: &u32) -> u32 { c.^ }
pub fun be(x: u32be) -> u32 { x.to_native() }
pub fun le(x: u32le) -> u32 { x.to_native() }
pub fun sat(x: u12) -> u12 { x.saturating_add(3) }
![entry] pub fun main() { exit(0); }
"#,
	);
	let def = |name| QwTestEnv::ir_fn(&ir, name);

	assert_eq!(def("main2va(").matches("load volatile").count(), 2);
	assert_eq!(def("main2va(").matches("store volatile").count(), 2);
	assert!(!def("main5plain(").contains("volatile"));
	assert!(def("8Volatile").contains("load volatile i32"));

	assert!(def("main2be(").contains("@llvm.bswap.i32"));
	assert!(!def("main2le(").contains("bswap"));
	assert!(def("main3sat(").contains("@llvm.uadd.sat.i12"));

	let atomics = def("main2at(");
	assert!(atomics.contains("fence release"));
	assert!(atomics.contains("store atomic i32 3"));
	assert!(atomics.contains("atomicrmw add"));
	assert!(!atomics.contains("readonly"));
	assert!(def("main2ro(").contains("readonly"));
}

/// The types and operations of phase 7 across a crate boundary.
#[test]
#[cfg(target_os = "linux")]
fn e2e_phase7_cross_crate() {
	let env = QwTestEnv::new("phase7_cross_crate");
	let lib_src = env.write_src(
		"dep.qw",
		r#"
use core::sync::atomic::*;
use core::num::NonZero;
pub struct Counter { pub hits: Atomic<u32>; pub width: u12; }
pub fun make(w: u12) -> Counter { Counter { hits: Atomic::<u32>::new(0), width: w } }
pub fun next(x: u12) -> u12 { x + 1 }
pub fun nz(x: u32) -> ?NonZero<u32> { NonZero::<u32>::new(x) }
pub fun be(x: u16) -> u16be { u16be::from_native(x) }
generic<T> { pub fun poke(p: ^mut T, v: T, c: &Atomic<u32>) -> u32 { unsafe { volatile { p.^ = v; } } c.fetch_add(1, Ordering::AcqRel) } }
"#,
	);
	let lib_out = env.dir.join("dep_out");
	let lib = Command::new(QwTestEnv::qw_bin())
		.args([
			"compile",
			"--path",
			lib_src.to_str().unwrap(),
			"--krate-name",
			"dep",
			"--outdir",
			lib_out.to_str().unwrap(),
			"--no-link",
		])
		.output()
		.expect("failed to compile dep crate");
	assert!(
		lib.status.success(),
		"dep compile failed:\nstderr:\n{}",
		String::from_utf8_lossy(&lib.stderr)
	);

	let app_src = env.write_src(
		"app.qw",
		r#"
use dep::*;
use core::sync::atomic::*;
![C] fun exit(code: i32);
![entry] pub fun main() {
	let c = make(10);
	c.hits.fetch_add(5, Ordering::Relaxed);
	let w: u12 = next(c.width) + 2;
	if w != 13 { exit(1); }
	if w.saturating_add(4095) != 4095 { exit(2); }
	match nz(3) { Some(v) => { if v.get() != 3 { exit(3); } }, None => exit(4) };
	match nz(0) { Some(v) => exit(5), None => {} };
	if be(7).to_native() != 7 { exit(6); }
	var x: u12 = 0;
	if poke::<u12>(unsafe { x.&uniq as ^mut u12 }, 9, c.hits.&) != 5 || x != 9 { exit(7); }
	exit(42);
}
"#,
	);
	let bin = env.dir.join("app_bin");
	let app = Command::new(QwTestEnv::qw_bin())
		.args([
			"compile",
			"--path",
			app_src.to_str().unwrap(),
			"--outdir",
			env.dir.join("app_out").to_str().unwrap(),
			"-o",
			bin.to_str().unwrap(),
			"--dep",
			&format!("dep={}", lib_out.display()),
			"--rtl",
			QwTestEnv::rtl_dir().to_str().unwrap(),
		])
		.output()
		.expect("failed to compile app crate");
	assert!(
		app.status.success(),
		"app compile failed:\nstderr:\n{}",
		String::from_utf8_lossy(&app.stderr)
	);
	assert_eq!(Command::new(&bin).status().unwrap().code(), Some(42));
}


#[test]
fn e2e_masks_and_large_values_in_memory() {
	let env = QwTestEnv::new("masks_in_memory");
	let src = r#"
use core::marker::Copy;

![C] fun exit(code: i32);

using V4i = [i32 * 4];

struct Row { small: i32; mask: core::simd::Mask<V4i>; wide: i64; rest: [i64; 9]; last: i32; }
impl Row: Copy {}

fun moved(row: Row) -> Row { var it = row; it.last = it.last + 1; it }

![entry]
pub fun main() {
	let some = V4i::from_array([-1, 2, -3, 4]).simd_lt(V4i::splat(0));
	var row = Row { small: 7, mask: some, wide: 11, rest: [1; 9], last: 3 };
	let copy = moved(moved(row));
	row.small = 0;
	row.wide = 0;
	var code = copy.small + (copy.wide as i32) + copy.last;
	for i in 0..9 { code = code + (copy.rest[i] as i32); }
	if copy.mask.any() && !copy.mask.all() { code = code + 10; }
	exit(code);
}
"#;
	assert_eq!(env.compile_and_run(src), 42);
}

#[test]
fn e2e_phase8_fixed_simd_ops() {
	let env = QwTestEnv::new("phase8_fixed_simd");
	let code = env.compile_and_run(
		r#"
![C] fun exit(code: i32);

using V4i = [i32 * 4];
using V4u8 = [u8 * 4];
using V4f = [f32 * 4];

![entry]
pub fun main() {
	if V4i::lanes() != 4 { exit(1); }

	let a = V4i::from_array([10, -20, 30, -40]);
	let b = V4i::splat(5);
	let sum = a + b;
	if sum.reduce_sum() != 0 { exit(2); }
	if a.abs().reduce_sum() != 100 { exit(3); }
	if a.min(b).reduce_min() != -40 { exit(4); }
	if a.max(b).reduce_max() != 30 { exit(5); }

	let clamped = a.clamp(V4i::splat(-10), V4i::splat(15));
	let cl_arr = clamped.to_array();
	if cl_arr[0] != 10 || cl_arr[1] != -10 || cl_arr[2] != 15 || cl_arr[3] != -10 { exit(6); }

	// Saturating vector ops (`+|`, `-|`, `*|`)
	let u1 = V4u8::from_array([250, 10, 100, 200]);
	let u2 = V4u8::from_array([20, 20, 3, 2]);
	let usat_add = u1 +| u2;
	if usat_add.extract(0) != 255 || usat_add.extract(1) != 30 { exit(7); }
	let usat_sub = u1 -| u2;
	if usat_sub.extract(1) != 0 { exit(8); }
	let usat_mul = u1 *| u2;
	if usat_mul.extract(2) != 255 || usat_mul.extract(3) != 255 { exit(9); }

	// Mask comparisons, select, any, all, to_bitmask
	let m = a.simd_lt(V4i::splat(0));
	if !m.any() || m.all() { exit(10); }
	if m.to_bitmask() != 10 { exit(11); } // lanes 1 and 3 -> 0b1010 = 10
	let sel = m.select(V4i::splat(1), V4i::splat(0));
	if sel.reduce_sum() != 2 { exit(12); }

	// Bitwise & reductions
	let bits = V4i::from_array([3, 7, 15, 31]);
	if bits.reduce_and() != 3 { exit(13); }
	if bits.reduce_or() != 31 { exit(14); }
	let x = V4i::from_array([1, 2, 4, 8]);
	if x.reduce_xor() != 15 { exit(15); }
	let neg_a = -a;
	if neg_a.extract(0) != -10 || neg_a.extract(1) != 20 { exit(16); }

	// Float fma & sqrt
	let vf = V4f::from_array([4.0, 9.0, 16.0, 25.0]);
	let vs = vf.sqrt(); // [2, 3, 4, 5] -> sum = 14
	let fma_v = vs.fma(V4f::splat(2.0), V4f::splat(1.0)); // [5, 7, 9, 11] -> sum = 32
	if (fma_v.reduce_sum() as i32) != 32 { exit(17); }

	// Memory load/store & insert
	var buf: [i32; 4] = [0, 0, 0, 0];
	let v_ins = V4i::splat(1).insert(2, 9);
	unsafe {
		v_ins.store(buf[0].&uniq as ^mut i32);
		let loaded = V4i::load(buf[0].& as ^i32);
		if loaded.reduce_sum() != 12 { exit(18); }
	}

	// Compound assignment operators (`+=`, `-=`, `*=`, `&=`, `|=`)
	var cv = V4i::from_array([1, 2, 3, 4]);
	cv += V4i::splat(2); // [3, 4, 5, 6]
	cv -= V4i::splat(1); // [2, 3, 4, 5]
	cv *= V4i::splat(2); // [4, 6, 8, 10]
	if cv.reduce_sum() != 28 { exit(19); }
	cv &= V4i::splat(7); // [4, 6, 0, 2]
	cv |= V4i::splat(1); // [5, 7, 1, 3]
	if cv.reduce_sum() != 16 { exit(20); }
	var cm = m;
	cm &= m;
	if cm.to_bitmask() != 10 { exit(21); }

	// PartialEq / Eq (`==`, `!=`)
	if !(cv == V4i::from_array([5, 7, 1, 3])) { exit(22); }
	if cv != V4i::from_array([5, 7, 1, 3]) { exit(23); }
	if V4f::splat(1.5) != V4f::splat(1.5) { exit(24); }
	if cm != m { exit(25); }
	if cm == !m { exit(26); }

	exit(42);
}
"#,
	);
	assert_eq!(code, 42);
}


#[test]
fn e2e_phase8_scalable_vscale_loop() {
	let env = QwTestEnv::new("phase8_vscale_loop");
	let code = env.compile_and_run(
		r#"
![C] fun exit(code: i32);

using Vi = [i32 *];
using Vf = [f32 *];
using V4i = [i32 * 4];

// 100% safe portable SIMD dot product — zero `unsafe`, zero raw pointers, zero scalar tail loop.
fun dot_i32(a: &[i32], b: &[i32]) -> i32 {
	let n = a.len();
	let step = Vi::lanes();
	var acc = Vi::splat(0);
	var i: usize = 0;
	while i < n {
		let va = Vi::load_or_default(a.slice_from(i));
		let vb = Vi::load_or_default(b.slice_from(i));
		acc = va.fma(vb, acc);
		i = i + step;
	}
	acc.reduce_sum()
}

// 100% safe portable SIMD scale — zero `unsafe`.
fun scale_f32(dst: &uniq [f32], src: &[f32], k: f32) {
	let n = dst.len();
	let step = Vf::lanes();
	let vk = Vf::splat(k);
	var i: usize = 0;
	while i < n {
		let v = Vf::load_or(src.slice_from(i), Vf::splat(0.0));
		let out = v * vk;
		out.store_or_discard(dst.slice_from_mut(i));
		i = i + step;
	}
}

// 100% safe `from_slice` / `copy_to_slice` / `load_select` / `store_select`.
fun safe_fixed_slice_ops(src: &[i32], dst: &uniq [i32]) -> i32 {
	let v = V4i::from_slice(src);
	v.copy_to_slice(dst);
	let mask = V4i::while_lt(0, 2); // first 2 lanes enabled
	let sel_in = V4i::load_select(src, mask, V4i::splat(10));
	sel_in.store_select(dst, mask);
	sel_in.reduce_sum()
}

![entry]
pub fun main() {
	// 13 elements (not a power of two — exercises masked tail loop with zero scalar fallback)
	let a: [i32; 13] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13];
	let b: [i32; 13] = [1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1];
	let d = dot_i32(
		unsafe { core::slice::from_raw::<i32>(a[0].& as ^i32, 13) },
		unsafe { core::slice::from_raw::<i32>(b[0].& as ^i32, 13) },
	); // 1+2+...+13 = 91
	if d != 91 { exit(1); }

	let sf: [f32; 5] = [1.0, 2.0, 3.0, 4.0, 5.0];
	var df: [f32; 5] = [0.0, 0.0, 0.0, 0.0, 0.0];
	scale_f32(
		unsafe { core::slice::from_raw_uniq::<f32>(df[0].&uniq as ^mut f32, 5) },
		unsafe { core::slice::from_raw::<f32>(sf[0].& as ^f32, 5) },
		2.0,
	);
	let fsum = (df[0] + df[1] + df[2] + df[3] + df[4]) as i32; // 30
	if fsum != 30 { exit(2); }

	let s4: [i32; 4] = [3, 4, 5, 6];
	var d4: [i32; 4] = [0, 0, 0, 0];
	let ssum = safe_fixed_slice_ops(
		unsafe { core::slice::from_raw::<i32>(s4[0].& as ^i32, 4) },
		unsafe { core::slice::from_raw_uniq::<i32>(d4[0].&uniq as ^mut i32, 4) },
	); // [3, 4, 10, 10] -> sum = 27
	if ssum != 27 || d4[0] != 3 || d4[1] != 4 || d4[2] != 5 || d4[3] != 6 { exit(3); }

	if !(Vi::splat(3) == Vi::splat(3)) || Vi::splat(3) == Vi::splat(4) { exit(4); }
	if !(Vi::splat(3) != Vi::splat(4)) || Vi::splat(3) != Vi::splat(3) { exit(5); }

	exit(42);
}
"#,
	);
	assert_eq!(code, 42);
}


#[test]
fn e2e_phase8_vscale_portability_errors() {
	let env = QwTestEnv::new("phase8_vscale_errors");

	// [T *] forbidden in struct field (E0090)
	env.check_err(
		r#"
struct Bad { v: [i32 *]; }
"#,
		"E0090",
	);

	// [T *] forbidden in global variable (E0090)
	env.check_err(
		r#"
let G: [i32 *] = 0;
"#,
		"E0090",
	);

	// [T *] forbidden in array element (E0090)
	env.check_err(
		r#"
pub fun bad(a: [[i32 *]; 2]) {}
"#,
		"E0090",
	);

	// size_of<[T *]>() forbidden (E0091)
	env.check_err(
		r#"
pub fun bad() -> usize { core::size_of::<[i32 *]>() }
"#,
		"E0091",
	);

	// Non-scalar SIMD element forbidden (E0092)
	env.check_err(
		r#"
struct S { x: i32; }
pub fun bad(v: [S * 4]) {}
"#,
		"E0092",
	);

	// Float-only SIMD op on integer vector forbidden (E0093)
	env.check_err(
		r#"
using V4i = [i32 * 4];
pub fun bad(v: V4i) -> V4i { v.sqrt() }
"#,
		"E0093",
	);

	// [T *] forbidden in `![simd_dispatch]` function signature (ABI mismatch, E0090)
	env.check_err(
		r#"
![simd_dispatch]
pub fun bad(a: [f32 *], b: [f32 *]) -> [f32 *] { a * b }
"#,
		"E0090",
	);
}


#[test]
fn e2e_phase8_simd_dispatch_multiversion() {
	let env = QwTestEnv::new("phase8_simd_dispatch");
	let src = r#"
![C] fun exit(code: i32);

using Vi = [i32 *];

![simd_dispatch]
pub fun sum_slice(a: &[i32]) -> i32 {
	let n = a.len();
	let step = Vi::lanes();
	var acc = Vi::splat(0);
	var i: usize = 0;
	while i < n {
		let v = Vi::load_or_default(a.slice_from(i));
		acc += v;
		i = i + step;
	}
	acc.reduce_sum()
}

![entry]
pub fun main() {
	let data: [i32; 19] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19];
	// 1+2+...+19 = 190
	let total = sum_slice(unsafe { core::slice::from_raw::<i32>(data[0].& as ^i32, 19) });
	if total == 190 {
		exit(42);
	}
	exit(1);
}
"#;

	// 1. Runtime execution through the live CPUID + XGETBV dispatcher
	assert_eq!(env.compile_and_run(src), 42);

	// 2. Verify LLVM IR has all 3 tiers + target-features + CPUID dispatch on x86_64
	#[cfg(target_arch = "x86_64")]
	{
		let ir = env.llvm_ir(src);
		assert!(
			ir.contains("sum_slice__sse2"),
			"missing __sse2 clone:\n{ir}"
		);
		assert!(
			ir.contains("sum_slice__avx2"),
			"missing __avx2 clone:\n{ir}"
		);
		assert!(
			ir.contains("sum_slice__avx512"),
			"missing __avx512 clone:\n{ir}"
		);
		assert!(
			ir.contains("+avx2,+fma"),
			"missing +avx2,+fma target-features"
		);
		assert!(ir.contains("+avx512f"), "missing +avx512f target-features");
		assert!(ir.contains("cpuid"), "missing cpuid in dispatcher");
		assert!(ir.contains("xgetbv"), "missing xgetbv in dispatcher");
		assert!(
			ir.contains("<4 x i32>"),
			"missing 128-bit SSE2 vector width"
		);
		assert!(
			ir.contains("<8 x i32>"),
			"missing 256-bit AVX2 vector width"
		);
		assert!(
			ir.contains("<16 x i32>"),
			"missing 512-bit AVX-512 vector width"
		);
	}
}


// Generics
#[cfg(target_os = "linux")]
impl QwTestEnv {
	/// Runs each `(name, src)` and expects it to exit with 42.
	fn run_all(&self, programs: &[(&str, &str)]) {
		for (name, src) in programs {
			assert_eq!(self.compile_and_run(src), 42, "program `{name}`");
		}
	}

	/// Compiles `lib` as the crate `lib`, then runs `app` linked against it.
	fn run_with_lib(&self, lib: &str, app: &str) -> i32 {
		let bin = self
			.dir
			.join(format!("app_bin{}", std::env::consts::EXE_SUFFIX));
		let (lib_src, app_src) = (
			self.write_src("lib/lib.qw", lib),
			self.write_src("app/main.qw", app),
		);
		let (lib_out, app_out) = (self.dir.join("lib_out"), self.dir.join("app_out"));
		let compile = |src: &Path, outdir: &Path, args: &[&str]| {
			let out = Command::new(Self::qw_bin())
				.args(["compile", "--path", src.to_str().unwrap(), "--outdir"])
				.arg(outdir)
				.args(args)
				.output()
				.expect("failed to execute QW compiler");
			assert!(
				out.status.success(),
				"compiling {} failed.\nstderr:\n{}",
				src.display(),
				String::from_utf8_lossy(&out.stderr)
			);
		};
		compile(&lib_src, &lib_out, &["--krate-name", "lib", "--no-link"]);
		compile(
			&app_src,
			&app_out,
			&[
				"-o",
				bin.to_str().unwrap(),
				"--dep",
				&format!("lib={}", lib_out.display()),
				"--rtl",
				Self::rtl_dir().to_str().unwrap(),
			],
		);
		let run = Command::new(&bin).status().expect("failed to run app");
		run.code().expect("compiled binary terminated by signal")
	}
}

/// Value parameters: in arrays, returned, negative, computed, forwarded and shared by a group.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_value_params() {
	let env = QwTestEnv::new("generic_value_params");
	env.run_all(&[
		(
			"k_struct_arr",
			r#"
![C] fun exit(code: i32);
generic<T; N: usize> reqs T: core::marker::Copy {
	pub struct Arr { pub d: [T; N]; }
	impl Arr<T, {N},> { pub fun len(&self) -> usize { ret N; } pub fun at(&self, i: usize) -> T { ret self.d[i]; } }
}
![entry] pub fun main() {
	let a = Arr::<i32, 3,> { d: [10, 20, 12] };
	var s = 0; var i: usize = 0;
	while i < a.len() { s = s + a.at(i); i = i + 1; }
	exit(s);
}
"#,
		),
		(
			"k_method_ret_n",
			r#"
![C] fun exit(code: i32);
generic<N: usize> { pub struct S { pub x: i32; } impl S<{N},> { pub fun n(&self) -> usize { ret N; } } }
![entry] pub fun main() { let a = S::<42,> { x: 1 }; exit(a.n() as i32); }
"#,
		),
		(
			"k_fn_usize",
			r#"
![C] fun exit(code: i32);
generic<N: usize> { pub fun n() -> usize { ret N; } }
![entry] pub fun main() { exit(n::<42,>() as i32); }
"#,
		),
		(
			"k_group",
			r#"
![C] fun exit(code: i32);
generic<A, B: i32> { pub fun add() -> i32 { ret A * 10 + B; } }
![entry] pub fun main() { exit(add::<4, 2,>()); }
"#,
		),
		(
			"k_same_expr",
			r#"
![C] fun exit(code: i32);
generic<N: usize> { pub struct S { pub x: i32; } }
![entry] pub fun main() { let a: S<4,> = S::<{2 + 2},> { x: 42 }; exit(a.x); }
"#,
		),
		(
			"k_forward",
			r#"
![C] fun exit(code: i32);
generic<N: i32> { pub fun a() -> i32 { ret N; } }
generic<N: i32> { pub fun b() -> i32 { ret a::<{N},>() + a::<{N + 2},>(); } }
![entry] pub fun main() { exit(b::<20,>()); }
"#,
		),
		(
			"k_neg",
			r#"
![C] fun exit(code: i32);
generic<N: i32> { pub fun f() -> i32 { ret N; } }
![entry] pub fun main() { exit(f::<{-8},>() + 50); }
"#,
		),
		(
			"k_u8",
			r#"
![C] fun exit(code: i32);
generic<N: u8> { pub fun f() -> u8 { ret N; } }
![entry] pub fun main() { exit(f::<42,>() as i32); }
"#,
		),
		(
			"c_typepos_comma",
			r#"
![C] fun exit(code: i32);
generic<N: usize> { pub struct S { pub x: i32; } }
fun f(s: &S<3,>) -> i32 { ret s.x; }
![entry] pub fun main() { let a = S::<3,> { x: 42 }; exit(f(a.&)); }
"#,
		),
	]);
}

/// An impl on `[T; N]` fixes the element type from the receiver.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_array_impl() {
	let env = QwTestEnv::new("generic_array_impl");
	env.run_all(&[
		(
			"k_array_impl",
			r#"
![C] fun exit(code: i32);
generic<T; N: usize> { impl [T; N] { pub fun esz(&self) -> usize { ret core::size_of::<T>(); } } }
![entry] pub fun main() { let a: [i32; 3] = [1, 2, 3]; let b: [u8; 2] = [1, 2]; exit((a.esz() + b.esz()) as i32 + 37); }
"#,
		),
	]);
}

/// Value arguments of the wrong value, type or kind.
#[test]
fn e2e_generic_value_param_errors() {
	let env = QwTestEnv::new("generic_value_param_errors");
	for (src, expected) in [
		(
			r#"
![C] fun exit(code: i32);
generic<N: usize> { pub struct S { pub x: i32; } }
![entry] pub fun main() { let a: S<1,> = S::<2,> { x: 1 }; exit(a.x); }
"#,
			"E000c",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<N: usize> { pub fun f() -> usize { ret N; } }
![entry] pub fun main() { f::<"a",>(); }
"#,
			"E000c",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<N: u8> { pub fun f() -> u8 { ret N; } }
![entry] pub fun main() { exit(f::<300,>() as i32); }
"#,
			"E0004",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<N: usize> { pub fun f() -> usize { ret N; } }
![entry] pub fun main() { f::<i32>(); }
"#,
			"expected `expr`, but found `type`",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<T> { pub fun f() {} }
![entry] pub fun main() { f::<3,>(); }
"#,
			"expected `type`, but found `expr`",
		),
	] {
		env.check_err(src, expected);
	}
}

/// Every kind of type as an argument.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_type_arg_kinds() {
	let env = QwTestEnv::new("generic_type_arg_kinds");
	env.run_all(&[
		(
			"arr_arg",
			r#"
![C] fun exit(code: i32);
generic<T> { pub fun id(x: T) -> T { ret x; } }
![entry] pub fun main() { let a = id::<[i32; 3]>([1, 42, 3]); exit(a[1]); }
"#,
		),
		(
			"unit_arg",
			r#"
![C] fun exit(code: i32);
generic<T> { pub fun id(x: T) -> T { ret x; } }
![entry] pub fun main() { id::<()>(()); exit(42); }
"#,
		),
		(
			"str_arg",
			r#"
![C] fun exit(code: i32);
generic<T> { pub fun id(x: T) -> T { ret x; } }
![entry] pub fun main() { let s = id::<&str>("hello"); exit(s.len() as i32 + 37); }
"#,
		),
		(
			"type_hash",
			r#"
![C] fun exit(code: i32);
generic<T> { pub fun sz() -> i32 { ret core::size_of::<T>() as i32; } }
![entry] pub fun main() { exit(sz::<(i32, i64)>() + sz::<[i16; 3]>() + sz::<&i32>() + sz::<^mut i8>() + sz::<bool>() + sz::<f16>() + 1); }
"#,
		),
		(
			"tuple_let",
			r#"
![C] fun exit(code: i32);
generic<A, B> { pub fun mk(a: A, b: B) -> (A, B) { ret (a, b); } }
![entry] pub fun main() { let (a, b) = mk::<i32, i64>(40, 2); exit(a + (b as i32)); }
"#,
		),
		(
			"nested",
			r#"
![C] fun exit(code: i32);
generic<T> { pub struct B { pub v: T; } }
![entry] pub fun main() { let b = B::<B<B<i32>>> { v: B::<B<i32>> { v: B::<i32> { v: 42 } } }; exit(b.v.v.v); }
"#,
		),
		(
			"six_params",
			r#"
![C] fun exit(code: i32);
generic<A, B, C, D, E, F> { pub fun f(a: A, b: B, c: C, d: D, e: E, g: F) -> F { ret g; } }
![entry] pub fun main() { exit(f::<i8, i16, i32, i64, bool, i32>(1, 2, 3, 4, true, 42)); }
"#,
		),
		(
			"ptr_T",
			r#"
![C] fun exit(code: i32);
generic<T> { pub fun rd(p: ^T) -> T { ret unsafe { p.^ }; } pub fun wr(p: ^mut T, v: T) { unsafe { p.^ = v; } } }
![entry] pub fun main() { var x = 1; wr::<i32>(unsafe { x.&uniq as ^mut i32 }, 42); exit(rd::<i32>(unsafe { x.& as ^i32 })); }
"#,
		),
	]);
}

/// Each instance has its own layout.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_layout() {
	let env = QwTestEnv::new("generic_layout");
	env.run_all(&[
		(
			"sized_layout",
			r#"
![C] fun exit(code: i32);
generic<A, B> { pub struct P { pub a: A; pub b: B; } }
![entry] pub fun main() { if core::size_of::<P<i8, i64>>() == 16 && core::align_of::<P<i8, i64>>() == 8 && core::size_of::<P<i8, i8>>() == 2 && core::size_of::<P<P<i8, i32>, i8>>() == 12 { exit(42); } exit(core::size_of::<P<P<i8, i32>, i8>>() as i32); }
"#,
		),
	]);
}

/// Modules, aliases, shadowing, properties and calls inside one block.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_scoping() {
	let env = QwTestEnv::new("generic_scoping");
	env.run_all(&[
		(
			"module_gen",
			r#"
![C] fun exit(code: i32);
mod m { generic<T> { pub fun id(x: T) -> T { ret x; } pub struct B { pub v: T; } } }
![entry] pub fun main() { let b = m::B::<i32> { v: 40 }; exit(m::id::<i32>(2) + b.v); }
"#,
		),
		(
			"alias",
			r#"
![C] fun exit(code: i32);
generic<T> { pub struct B { pub v: T; } }
using I = B<i32>;
![entry] pub fun main() { let b: I = B::<i32> { v: 42 }; exit(b.v); }
"#,
		),
		(
			"alias_ref",
			r#"
![C] fun exit(code: i32);
generic<T> { pub using R = &T; }
fun f(r: R<i32>) -> i32 { r.^ }
![entry] pub fun main() { let x = 42; exit(f(x.&)); }
"#,
		),
		(
			"shadow_param",
			r#"
![C] fun exit(code: i32);
struct T { x: i32; }
generic<T> { pub fun sz() -> usize { core::size_of::<T>() } }
![entry] pub fun main() { exit(sz::<i16>() as i32 + 40); }
"#,
		),
		(
			"prop_gen",
			r#"
![C] fun exit(code: i32);
generic<T> reqs T: core::marker::Copy { pub struct B { v: T; } impl B<T> { pub prop val: T { get(&self) { self.v } set(&uniq self, x: T) { self.v = x; } } } }
![entry] pub fun main() { var b = B::<i32> { v: 1 }; b.:val = 42; exit(b.:val); }
"#,
		),
		(
			"mutual_rec",
			r#"
![C] fun exit(code: i32);
generic<T> {
	pub fun even(n: i32, x: T) -> i32 { if n == 0 { ret 42; } ret odd(n - 1, x); }
	pub fun odd(n: i32, x: T) -> i32 { if n == 0 { ret 1; } ret even(n - 1, x); }
}
![entry] pub fun main() { exit(even::<i64>(10, 1)); }
"#,
		),
		(
			"fwd_type_sig",
			r#"
![C] fun exit(code: i32);
generic<T> { pub fun f(b: B<T>) -> T { ret b.v; } }
generic<T> { pub struct B { pub v: T; } }
![entry] pub fun main() { exit(f::<i32>(B::<i32> { v: 42 })); }
"#,
		),
		(
			"fwd_nongen_in_generic",
			r#"
![C] fun exit(code: i32);
generic<T> { pub fun f(x: T) -> i32 { ret g(); } }
fun g() -> i32 { 42 }
![entry] pub fun main() { exit(f::<i32>(1)); }
"#,
		),
		(
			"slice_field",
			r#"
![C] fun exit(code: i32);
generic<T> { pub struct V { pub s: &[T]; } impl V<T> { pub fun last(&self) -> &T { ret self.s[self.s.len() - 1].&; } } }
![entry] pub fun main() { let v = V::<u8> { s: "ab*".as_bytes() }; exit(v.last().^ as i32); }
"#,
		),
	]);
}

/// Generic variants, options and results.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_variants() {
	let env = QwTestEnv::new("generic_variants");
	env.run_all(&[
		(
			"variant2",
			r#"
![C] fun exit(code: i32);
generic<L, R> { pub variant Either { Left(L), Right(R), Neither }
	impl Either<L, R> { pub fun code(&self) -> i32 { match self.^ { Left(_) => 1, Right(_) => 2, Neither => 3 } } } }
![entry] pub fun main() {
	let a = Either::<i32, i64>::Left(5); let b = Either::<i32, i64>::Right(7); let c = Either::<i32, i64>::Neither;
	let k = a.code() + b.code() * 10 + c.code() * 5;
	let v = match a { Left(x) => x, _ => 0 };
	exit(k + v + 1);
}
"#,
		),
		(
			"variant_T_payloads",
			r#"
![C] fun exit(code: i32);
generic<T; N: usize> { pub variant V { Many([T; N]), One(T), Two(T, T) } }
generic<T> { pub fun pick(v: V<T, 2,>, d: T) -> T { match v { Two(_, b) => b, One(a) => a, Many(_) => d } } }
![entry] pub fun main() { exit(pick::<i32>(V::<i32, 2,>::Two(1, 30), 0) + pick::<i32>(V::<i32, 2,>::One(10), 0) + pick::<i32>(V::<i32, 2,>::Many([1, 2]), 2)); }
"#,
		),
		(
			"opt_t",
			r#"
![C] fun exit(code: i32);
use core::option::*;
generic<T> { pub fun wrap(x: T) -> ?T { ret Option::<T>::Some(x); } pub fun none() -> ?T { ret Option::<T>::None; } }
![entry] pub fun main() { exit(wrap::<i32>(40).unwrap_or(0) + none::<i32>().unwrap_or(2)); }
"#,
		),
		(
			"try_t",
			r#"
![C] fun exit(code: i32);
use core::option::*;
generic<T, E> { pub fun pass(r: <T ! E>) -> <T ! E> { let v = r?; ret Result::<T, E>::Ok(v); } }
![entry] pub fun main() { let a = Result::<i32, i8>::Ok(40); let b = Result::<i32, i8>::Err(1); exit(pass::<i32, i8>(a).unwrap_or(0) + pass::<i32, i8>(b).unwrap_or(2)); }
"#,
		),
		(
			"match_T",
			r#"
![C] fun exit(code: i32);
use core::option::*;
generic<T> { pub fun f(x: ?T, d: T) -> T { match x { Some(v) => v, None => d } } }
![entry] pub fun main() { exit(f::<i32>(Option::<i32>::Some(40), 1) + f::<i32>(Option::<i32>::None, 2)); }
"#,
		),
	]);
}

/// An impl for one instance, and a pattern that repeats a parameter.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_impl_selection() {
	let env = QwTestEnv::new("generic_impl_selection");
	env.run_all(&[
		(
			"specialise_overlap",
			r#"
![C] fun exit(code: i32);
generic<T> { pub struct B { pub v: T; } }
impl B<i32> { pub fun only(&self) -> i32 { self.v } }
impl B<i64> { pub fun only(&self) -> i64 { self.v } }
![entry] pub fun main() { let a = B::<i32> { v: 40 }; let b = B::<i64> { v: 2 }; exit(a.only() + (b.only() as i32)); }
"#,
		),
		(
			"repeat_T",
			r#"
![C] fun exit(code: i32);
generic<A, B> { pub struct P { pub a: A; pub b: B; } }
generic<T> { impl P<T, T> { pub fun swap(self) -> P<T, T> { ret P::<T, T> { a: self.b, b: self.a }; } } }
![entry] pub fun main() { let p = P::<i32, i32> { a: 1, b: 42 }; exit(p.swap().a); }
"#,
		),
	]);
}

/// Methods stay on the instances their impl names.
#[test]
fn e2e_generic_impl_selection_errors() {
	let env = QwTestEnv::new("generic_impl_selection_errors");
	for (src, expected) in [
		(
			r#"
![C] fun exit(code: i32);
generic<T> { pub struct B { pub v: T; } }
impl B<i32> { pub fun only(&self) -> i32 { self.v } }
![entry] pub fun main() { let b = B::<i64> { v: 2 }; exit(b.only()); }
"#,
			"E0012",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<A, B> { pub struct P { pub a: A; pub b: B; } }
generic<T> { impl P<T, T> { pub fun one(&self) -> i32 { ret 1; } } }
![entry] pub fun main() { let p = P::<i32, i64> { a: 1, b: 42 }; exit(p.one()); }
"#,
			"E0012",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<A, B: usize> { pub struct M { pub x: i32; } }
generic<N: usize> { impl M<{N}, {N},> { pub fun sq(&self) -> i32 { ret self.x; } } }
![entry] pub fun main() { let m = M::<2, 3,> { x: 42 }; exit(m.sq()); }
"#,
			"E0012",
		),
	] {
		env.check_err(src, expected);
	}
}

/// Generic traits, static and `dyn`, and one type with two instances of a trait.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_traits() {
	let env = QwTestEnv::new("generic_traits");
	env.run_all(&[
		(
			"trait_generic_two",
			r#"
![C] fun exit(code: i32);
generic<T> { pub trait Conv { fun conv(&self) -> T; } }
struct S { x: i32; }
impl S: Conv<i32> { fun conv(&self) -> i32 { self.x } }
![entry] pub fun main() { let s = S { x: 42 }; exit(s.conv()); }
"#,
		),
		(
			"generic_dyn",
			r#"
![C] fun exit(code: i32);
generic<T> { pub trait Get { fun get(&self) -> T; } }
struct S { x: i32; }
impl S: Get<i32> { fun get(&self) -> i32 { self.x } }
fun f(g: &dyn Get<i32>) -> i32 { g.get() }
![entry] pub fun main() { let s = S { x: 42 }; exit(f(s.& as &dyn Get<i32>)); }
"#,
		),
		(
			"assoc_const_T_trait",
			r#"
![C] fun exit(code: i32);
generic<T> { pub trait Conv { fun conv(&self) -> T; } }
struct S { x: i32; }
impl S: Conv<i32> { fun conv(&self) -> i32 { self.x } }
impl S: Conv<i64> { fun conv(&self) -> i64 { 2 } }
fun a(s: &dyn Conv<i32>) -> i32 { s.conv() }
fun b(s: &dyn Conv<i64>) -> i64 { s.conv() }
![entry] pub fun main() { let s = S { x: 40 }; exit(a(s.& as &dyn Conv<i32>) + (b(s.& as &dyn Conv<i64>) as i32)); }
"#,
		),
		(
			"inst_dyn",
			r#"
![C] fun exit(code: i32);
pub trait Size { fun sz(&self) -> i32; }
generic<T> { pub struct B { pub v: T; } }
impl B<i32>: Size { fun sz(&self) -> i32 { self.v } }
fun f(g: &dyn Size) -> i32 { g.sz() }
![entry] pub fun main() { let a = B::<i32> { v: 42 }; exit(f(a.& as &dyn Size)); }
"#,
		),
	]);
}

/// `for` over an instance, through an impl for it and a generic one.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_iterators() {
	let env = QwTestEnv::new("generic_iterators");
	env.run_all(&[
		(
			"inst_iter",
			r#"
![C] fun exit(code: i32);
use core::iter::*; use core::option::*;
generic<T> { pub struct Rep { pub v: T; pub n: i32; } }
impl Rep<i32>: Iterator { type Item = i32; fun next(&uniq self) -> ?i32 { if self.n == 0 { ret Option::<i32>::None; } self.n = self.n - 1; ret Option::<i32>::Some(self.v); } }
![entry] pub fun main() { var s = 0; let r = Rep::<i32> { v: 14, n: 3 }; for x in r { s = s + x; } exit(s); }
"#,
		),
		(
			"gen_iter",
			r#"
![C] fun exit(code: i32);
use core::iter::*; use core::option::*;
generic<T> { pub struct Rep { pub v: T; pub n: i32; } }
generic<T> reqs T: core::marker::Copy { impl Rep<T>: Iterator { type Item = T; fun next(&uniq self) -> ?T { if self.n == 0 { ret Option::<T>::None; } self.n = self.n - 1; ret Option::<T>::Some(self.v); } } }
![entry] pub fun main() { var s = 0; let r = Rep::<i32> { v: 14, n: 3 }; for x in r { s = s + x; } exit(s); }
"#,
		),
	]);
}

/// Values held by an instance, or passed through one, are dropped once.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_drop_outside() {
	let env = QwTestEnv::new("generic_drop_outside");
	env.run_all(&[
		(
			"T_drop_box",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + self.x; } }
generic<T> { pub struct B { pub v: T; } }
![entry] pub fun main() { { let _b = B::<D> { v: D { x: 42 } }; } exit(C); }
"#,
		),
		(
			"T_drop_moved_once",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + 1; } }
generic<T> { pub fun mv(x: T) -> T { let y: T = x; ret y; } }
![entry] pub fun main() { { let _a = mv::<D>(D { x: 1 }); } if C == 1 { exit(42); } exit(C); }
"#,
		),
		(
			"inst_drop",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
generic<T> { pub struct B { pub v: T; } }
impl B<i32>: Drop { fun drop(self) { C = C + self.v; } }
![entry] pub fun main() { { let _a = B::<i32> { v: 42 }; } exit(C); }
"#,
		),
	]);
}

/// Several requirements, on several parameters.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_reqs_syntax() {
	let env = QwTestEnv::new("generic_reqs_syntax");
	env.run_all(&[
		(
			"req_plus_two",
			r#"
![C] fun exit(code: i32);
pub trait A { fun f(&self); } pub trait B { fun g(&self); }
struct S { x: i32; } impl S: A { fun f(&self) {} } impl S: B { fun g(&self) {} }
generic<T, U> reqs T: A + B, U: A { pub fun h(x: &T, y: &U) -> i32 { 42 } }
![entry] pub fun main() { let a = S { x: 42 }; exit(h::<S, S>(a.&, a.&)); }
"#,
		),
		(
			"T_copy_bound",
			r#"
![C] fun exit(code: i32);
use core::marker::Copy;
generic<T> reqs T: Copy { pub fun dup(x: T) -> T { let _a = x; x } }
![entry] pub fun main() { exit(dup::<i32>(42)); }
"#,
		),
	]);
}

/// Wrong uses of generics.
#[test]
fn e2e_generic_usage_errors() {
	let env = QwTestEnv::new("generic_usage_errors");
	for (src, expected) in [
		(
			r#"
![C] fun exit(code: i32);
generic<A, B> { pub fun f(a: A, b: B) {} }
![entry] pub fun main() { f::<i32>(1, 2); }
"#,
			"E000f",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<A> { pub fun f(a: A) {} }
![entry] pub fun main() { f::<i32, i32>(1); }
"#,
			"E000f",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<A> { pub fun f(a: i32) {} }
![entry] pub fun main() { f(1); }
"#,
			"E0033",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<A> { pub fun f(a: A) {} }
![entry] pub fun main() { f::<Nope>(1); }
"#,
			"E0006",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<T> { pub fun add(a: T, b: T) -> T { a + b } }
![entry] pub fun main() { exit(add::<i32>(40, 2)); }
"#,
			"E0016",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<T> { pub fun f(a: &T) -> i32 { a.nope() } }
![entry] pub fun main() { exit(42); }
"#,
			"E0012",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<A> { pub struct S { pub a: A; } }
fun f(s: S) -> i32 { 1 }
![entry] pub fun main() { exit(f(S::<i32> { a: 1 })); }
"#,
			"E0033",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<T> { pub struct B { pub v: B<T>; } }
![entry] pub fun main() { exit(42); }
"#,
			"cyclic type definition",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<T> { pub fun f(a: T, b: T) -> T { let y = a; y = b; y } }
![entry] pub fun main() { exit(f::<i32>(1, 42)); }
"#,
			"E0009",
		),
	] {
		env.check_err(src, expected);
	}
}

/// A generic body follows the ownership rules of any other.
#[test]
fn e2e_generic_body_borrow_check() {
	let env = QwTestEnv::new("generic_body_borrow_check");
	for (src, expected) in [
		(
			r#"
![C] fun exit(code: i32);
generic<T> { pub fun dup(x: T) -> T { let _a = x; x } }
struct N { x: i32; }
![entry] pub fun main() { let r = dup::<N>(N { x: 42 }); exit(r.x); }
"#,
			"E0071",
		),
		(
			r#"
![C] fun exit(code: i32);
struct D { x: i32; }
fun eat(x: D) {}
generic<T> { pub fun twice(t: T, x: D) { eat(x); eat(x); } }
![entry] pub fun main() { twice::<i32>(1, D { x: 1 }); exit(1); }
"#,
			"E0071",
		),
		(
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + 1; } }
generic<T> { pub fun eat(x: T) {} }
generic<T> { pub fun twice(x: T) { eat::<T>(x); eat::<T>(x); } }
![entry] pub fun main() { twice::<D>(D { x: 1 }); exit(C); }
"#,
			"E0071",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<T> { pub fun two(a: &uniq T, b: &uniq T) {} pub fun f(x: T) { var y = x; let p = y.&uniq; let q = y.&uniq; two(p, q); } }
![entry] pub fun main() { f::<i32>(1); exit(1); }
"#,
			"E007",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<T> { pub fun f(x: T) -> &T { x.& } }
struct N { x: i32; }
![entry] pub fun main() { exit(f::<i32>(42).^); }
"#,
			"E007",
		),
	] {
		env.check_err(src, expected);
	}
}

/// Locals and parameters of a generic body are dropped.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_body_drops() {
	let env = QwTestEnv::new("generic_body_drops");
	env.run_all(&[
		(
			"T_drop_once",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + 1; } }
generic<T> { pub fun eat(x: T) {} }
![entry] pub fun main() { eat::<D>(D { x: 1 }); if C == 1 { exit(42); } exit(C); }
"#,
		),
		(
			"generic_local_drop",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + 42; } }
generic<T> { pub fun f(x: T) { let _d = D { x: 1 }; } }
![entry] pub fun main() { f::<i32>(1); exit(C); }
"#,
		),
		(
			"generic_method_drop",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + 42; } }
generic<T> { pub struct B { pub v: T; } impl B<T> { pub fun f(&self) { let _d = D { x: 1 }; } } }
![entry] pub fun main() { let b = B::<i32> { v: 1 }; b.f(); exit(C); }
"#,
		),
	]);
}

/// A generic `Drop` impl runs for every instance.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_drop_impl() {
	let env = QwTestEnv::new("generic_drop_impl");
	env.run_all(&[
		(
			"generic_drop",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
generic<T> { pub struct B { pub v: T; } impl B<T>: Drop { fun drop(self) { C = C + (core::size_of::<T>() as i32); } } }
![entry] pub fun main() { { let _a = B::<i32> { v: 1 }; let _b = B::<i16> { v: 2 }; } exit(C + 36); }
"#,
		),
		(
			"generic_drop_pat",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
generic<T> { pub struct B { pub v: T; } }
generic<T> { impl B<T>: Drop { fun drop(self) { C = C + 42; } } }
![entry] pub fun main() { { let _a = B::<i32> { v: 42 }; } exit(C); }
"#,
		),
	]);
}

/// A generic can be used before the block that declares it.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_forward_references() {
	let env = QwTestEnv::new("generic_forward_references");
	env.run_all(&[
		(
			"fwd_nongeneric_caller",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { exit(g::<i32>(42)); }
generic<T> { pub fun g(x: T) -> T { ret x; } }
"#,
		),
		(
			"fwd_concrete",
			r#"
![C] fun exit(code: i32);
generic<T> { pub fun f(x: T) -> T { let _y = g::<i32>(1); x } }
generic<T> { pub fun g(x: T) -> T { ret x; } }
![entry] pub fun main() { exit(42); }
"#,
		),
		(
			"fwd_diffname",
			r#"
![C] fun exit(code: i32);
generic<T> { pub fun f(x: T) -> T { ret g::<T>(x); } }
generic<U> { pub fun g(x: U) -> U { ret x; } }
![entry] pub fun main() { exit(f::<i32>(42)); }
"#,
		),
		(
			"fwd_type",
			r#"
![C] fun exit(code: i32);
generic<T> { pub fun f(x: T) -> T { let b = B::<T> { v: x }; ret b.v; } }
generic<T> { pub struct B { pub v: T; } }
![entry] pub fun main() { exit(f::<i32>(42)); }
"#,
		),
	]);
}

/// A generic trait impl also makes `&dyn`.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_dyn_from_generic_impl() {
	let env = QwTestEnv::new("generic_dyn_from_generic_impl");
	env.run_all(&[
		(
			"generic_struct_dyn",
			r#"
![C] fun exit(code: i32);
pub trait Size { fun sz(&self) -> i32; }
generic<T> { pub struct B { pub v: T; } impl B<T>: Size { fun sz(&self) -> i32 { core::size_of::<T>() as i32 } } }
fun f(g: &dyn Size) -> i32 { g.sz() }
![entry] pub fun main() { let a = B::<i32> { v: 1 }; let b = B::<i16> { v: 1 }; exit(f(a.& as &dyn Size) * 10 + f(b.& as &dyn Size)); }
"#,
		),
	]);
}

/// A repeated parameter accepts equal arrays and tuples.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_impl_repeated_structural() {
	let env = QwTestEnv::new("generic_impl_repeated_structural");
	env.run_all(&[
		(
			"repeat_T_array",
			r#"
![C] fun exit(code: i32);
generic<A, B> { pub struct P { pub a: A; pub b: B; } }
generic<T> { impl P<T, T> { pub fun fst(&self) -> &T { ret self.a.&; } } }
![entry] pub fun main() { let p = P::<[i32; 2], [i32; 2]> { a: [42, 0], b: [1, 2] }; let r = p.fst(); exit(r[0]); }
"#,
		),
		(
			"repeat_T_tuple",
			r#"
![C] fun exit(code: i32);
generic<A, B> { pub struct P { pub a: A; pub b: B; } }
generic<T> { impl P<T, T> { pub fun k(&self) -> i32 { ret 42; } } }
![entry] pub fun main() { let p = P::<(i32, i8), (i32, i8)> { a: (1, 2), b: (1, 2) }; exit(p.k()); }
"#,
		),
	]);
}

/// An impl pattern over value parameters.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_impl_value_patterns() {
	let env = QwTestEnv::new("generic_impl_value_patterns");
	env.run_all(&[
		(
			"k_repeat",
			r#"
![C] fun exit(code: i32);
generic<A, B: usize> { pub struct M { pub x: i32; } }
generic<N: usize> { impl M<{N}, {N},> { pub fun sq(&self) -> i32 { ret self.x; } } }
![entry] pub fun main() { let m = M::<2, 2,> { x: 42 }; exit(m.sq()); }
"#,
		),
		(
			"const_impl_pattern",
			r#"
![C] fun exit(code: i32);
generic<T; N: usize> { impl [T; N] { pub fun cnt(&self) -> usize { ret N; } } }
![entry] pub fun main() { let a: [i32; 40] = [0; 40]; let b: [u8; 2] = [1, 2]; exit((a.cnt() + b.cnt()) as i32); }
"#,
		),
	]);
}

/// Requirements are checked.
#[test]
fn e2e_generic_reqs_enforced() {
	let env = QwTestEnv::new("generic_reqs_enforced");
	for (src, expected) in [
		(
			r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
generic<T> reqs T: Tr { pub fun g(x: &T) {} }
![entry] pub fun main() { let a = 1; g::<i32>(a.&); exit(42); }
"#,
			"E0016",
		),
		(
			r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
generic<T> reqs Q: Tr { pub fun g(x: &T) {} }
![entry] pub fun main() { exit(42); }
"#,
			"E0006",
		),
		(
			r#"
![C] fun exit(code: i32);
struct Foo { x: i32; }
generic<T> reqs T: Foo { pub fun g(x: &T) {} }
![entry] pub fun main() { exit(42); }
"#,
			"`",
		),
	] {
		env.check_err(src, expected);
	}
}

/// A requirement can name the parameters of its block.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_reqs_name_params() {
	let env = QwTestEnv::new("generic_reqs_name_params");
	env.run_all(&[(
		"req_generic_trait_param",
		r#"
![C] fun exit(code: i32);
generic<T> { pub trait Conv { fun conv(&self) -> T; } }
struct S { x: i32; } impl S: Conv<i32> { fun conv(&self) -> i32 { self.x } }
generic<T, U> reqs T: Conv<U> { pub fun h(x: &T, y: U) -> U { y } }
![entry] pub fun main() { let a = S { x: 1 }; exit(h::<S, i32>(a.&, 42)); }
"#,
	)]);
}

/// A generic body can call the methods its requirements promise.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_reqs_in_body() {
	let env = QwTestEnv::new("generic_reqs_in_body");
	env.run_all(&[(
		"req_method",
		r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
struct S { x: i32; } impl S: Tr { fun f(&self) -> i32 { self.x } }
generic<T> reqs T: Tr { pub fun g(x: &T) -> i32 { x.f() } }
![entry] pub fun main() { let a = S { x: 42 }; exit(g::<S>(a.&)); }
"#,
	)]);
}

/// A generic type needs its arguments, in the header of an impl of its own block too.
#[test]
fn e2e_generic_bare_type_errors() {
	let env = QwTestEnv::new("generic_bare_type_errors");
	for src in [
		r#"
generic<A> { pub struct S { pub a: A; } }
fun f(s: &S) {}
"#,
		r#"
generic<A> { pub struct S { pub a: A; } }
pub struct Q { pub s: S; }
"#,
		r#"
generic<A> { pub struct S { pub a: A; } }
pub fun f() -> usize { core::size_of::<S>() }
"#,
		r#"
use core::marker::Copy;
generic<T> { pub struct Vec2 { pub x: T; } }
impl Vec2: Copy {}
"#,
		r#"
use core::marker::Copy;
generic<T> {
	pub struct Vec2 { pub x: T; }
	impl Vec2: Copy {}
}
"#,
		r#"
generic<T> {
	pub trait Tr { fun f(&self, x: T); }
	pub struct B { pub v: T; }
	impl B<T>: Tr<B> { fun f(&self, x: B<T>) {} }
}
"#,
	] {
		env.check_err(src, "E0033");
	}

	// The type is named as written, not as the compiler keeps it.
	let out = env.check(
		r#"
mod math { pub mod vec2 { generic<T> { pub struct Vec2 { pub x: T; } } } }
fun f(v: math::vec2::Vec2) {}
"#,
	);
	let stderr = String::from_utf8_lossy(&out.stderr);
	assert!(
		stderr.contains("`math::vec2::Vec2` needs type arguments"),
		"{stderr}"
	);
	assert!(!stderr.contains("<raw"), "{stderr}");
}

/// Inside its own block a type takes the parameters, or other arguments.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_own_block_arguments() {
	let env = QwTestEnv::new("generic_own_block_arguments");
	env.run_all(&[
		(
			"own_args",
			r#"
![C] fun exit(code: i32);
generic<T> { pub struct Box { pub v: T; } impl Box<T> { pub fun get(&self) -> &T { ret self.v.&; } pub fun nest(self) -> Box<Box<T>> { ret Box::<Box<T>> { v: self }; } } }
![entry] pub fun main() { let b = Box::<i32> { v: 42 }; exit(b.nest().v.get().^); }
"#,
		),
		(
			"own_n",
			r#"
![C] fun exit(code: i32);
generic<T; N: usize> { pub struct A { pub d: [T; N]; } impl A<T, {N},> { pub fun n(&self) -> usize { N } } }
![entry] pub fun main() { let a = A::<i32, 42,> { d: [0; 42] }; exit(a.n() as i32); }
"#,
		),
		(
			"own_n_bare",
			r#"
![C] fun exit(code: i32);
generic<T; N: usize> { pub struct A { pub d: [T; N]; } impl A<T, N> { pub fun n(&self) -> usize { N } } }
![entry] pub fun main() { let a = A::<i32, 42,> { d: [0; 42] }; exit(a.n() as i32); }
"#,
		),
		(
			"own_expr_id",
			r#"
![C] fun exit(code: i32);
generic<T> { pub struct Box { pub v: T; } impl Box<T> { pub fun new(v: T) -> Box<T> { ret Box::<T> { v: v }; } } }
![entry] pub fun main() { exit(Box::<i32>::new(42).v); }
"#,
		),
		(
			"default_out",
			r#"
![C] fun exit(code: i32);
generic<T = i32> { pub struct Box { pub v: T; } }
impl Box { pub fun get(&self) -> i32 { ret self.v; } }
![entry] pub fun main() { let b = Box { v: 42 }; exit(b.get()); }
"#,
		),
		(
			"k_pat",
			r#"
![C] fun exit(code: i32);
generic<T; N: usize> { pub struct A { pub d: [T; N]; } }
generic<T; N: usize> { impl A<T, {N},> { pub fun sz(&self) -> usize { ret core::size_of::<T>(); } } }
![entry] pub fun main() { let m = A::<i64, 2,> { d: [1, 2] }; exit(m.sz() as i32 + 34); }
"#,
		),
	]);
}

/// `f::<40>()` and `S<3>` close after a literal.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_value_args_without_comma() {
	let env = QwTestEnv::new("generic_value_args_without_comma");
	env.run_all(&[
		(
			"c_brace",
			r#"
![C] fun exit(code: i32);
generic<N: i32> { pub fun get() -> i32 { ret N; } }
![entry] pub fun main() { exit(get::<{40}>() + get::<{2}>()); }
"#,
		),
		(
			"const_fn",
			r#"
![C] fun exit(code: i32);
generic<N: i32> { pub fun get() -> i32 { ret N; } }
![entry] pub fun main() { exit(get::<40>() + get::<2>()); }
"#,
		),
		(
			"const_struct_arr",
			r#"
![C] fun exit(code: i32);
generic<T; N: usize> reqs T: core::marker::Copy {
	pub struct Arr { pub d: [T; N]; }
	impl Arr<T, {N},> { pub fun len(&self) -> usize { ret N; } pub fun at(&self, i: usize) -> T { ret self.d[i]; } }
}
![entry] pub fun main() {
	let a = Arr::<i32, 3> { d: [10, 20, 12] };
	var s = 0; var i: usize = 0;
	while i < a.len() { s = s + a.at(i); i = i + 1; }
	exit(s);
}
"#,
		),
		(
			"c_typepos_let",
			r#"
![C] fun exit(code: i32);
generic<N: usize> { pub struct S { pub x: i32; } }
![entry] pub fun main() { let a: S<3> = S::<3,> { x: 42 }; exit(a.x); }
"#,
		),
	]);
}

/// Value parameters, variants, traits and iterators of a dependency, instantiated here.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_kinds_cross_crate() {
	let env = QwTestEnv::new("generic_kinds_cross_crate");
	let code = env.run_with_lib(
		r#"
use core::iter::*;
use core::option::*;
generic<T; N: usize> reqs T: core::marker::Copy {
	pub struct Arr { pub d: [T; N]; }
	impl Arr<T, {N},> {
		pub fun len(&self) -> usize { ret N; }
		pub fun at(&self, i: usize) -> T { ret self.d[i]; }
	}
}
generic<L, R> {
	pub variant Either { Left(L), Right(R) }
	impl Either<L, R> { pub fun is_left(&self) -> bool { match self.^ { Left(_) => true, Right(_) => false } } }
}
generic<T> { pub trait Get { fun get(&self) -> T; } }
generic<T> { pub struct Rep { pub v: T; pub n: i32; } }
generic<T> reqs T: core::marker::Copy {
	impl Rep<T>: Iterator {
		type Item = T;
		fun next(&uniq self) -> ?T {
			if self.n == 0 { ret Option::<T>::None; }
			self.n = self.n - 1;
			ret Option::<T>::Some(self.v);
		}
	}
}
"#,
		r#"
use lib::*;
![C] fun exit(code: i32);
struct S { x: i32; }
impl S: Get<i32> { fun get(&self) -> i32 { self.x } }
fun dyn_get(g: &dyn Get<i32>) -> i32 { g.get() }
![entry]
pub fun main() {
	let a = Arr::<i32, 3,> { d: [1, 2, 7] };
	let l = Either::<i32, i64>::Left(5);
	let s = S { x: 10 };
	var sum = a.at(2) + (a.len() as i32);
	if l.is_left() { sum = sum + 2; }
	sum = sum + dyn_get(s.& as &dyn Get<i32>);
	let r = Rep::<i32> { v: 5, n: 4 };
	for x in r { sum = sum + x; }
	exit(sum);
}
"#,
	);
	// 7 + 3 + 2 + 10 + 4 * 5
	assert_eq!(code, 42);
}

/// `[a, b]` and `[x; N]` are vectors where a vector is expected.
#[test]
#[cfg(target_os = "linux")]
fn e2e_sequence_literal_vectors() {
	let env = QwTestEnv::new("sequence_literal_vectors");
	env.run_all(&[
		(
			"annotated",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a: [i32 * 2] = [0, 0]; let v: [f32 * 8] = [1.0; 8]; exit(a.reduce_sum() + v.reduce_sum() as i32 + 34); }
"#,
		),
		(
			"list",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let x = 10; let v: [i32 * 4] = [x, 11, x + 2, 9]; exit(v.reduce_sum()); }
"#,
		),
		(
			"pattern",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let v: [i64 * 4] = [1, 20; 2]; exit(v.reduce_sum() as i32); }
"#,
		),
		(
			"argument",
			r#"
![C] fun exit(code: i32);
fun f(v: [i64 * 2]) -> i64 { v.reduce_sum() }
![entry] pub fun main() { exit(f([20, 22]) as i32); }
"#,
		),
		(
			"returned",
			r#"
![C] fun exit(code: i32);
fun f(c: bool) -> [i32 * 2] { if c { ret [20, 22]; } ret [1; 2]; }
![entry] pub fun main() { exit(f(true).reduce_sum() + f(false).reduce_sum() - 2); }
"#,
		),
		(
			"branches",
			r#"
![C] fun exit(code: i32);
fun f(c: bool, x: i32) -> [i32 * 2] { if c { [x, 22] } else { [x; 2] } }
![entry] pub fun main() { let v: [i32 * 2] = if f(true, 20).reduce_sum() == 42 { [40, 1] } else { [0, 0] }; exit(v.reduce_sum() + f(false, 1).reduce_sum() - 1); }
"#,
		),
		(
			"matched",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let k = 2; let v: [i32 * 2] = match k { 1 => [0, 0], 2 => [21; 2], _ => [k, 1] }; exit(v.reduce_sum()); }
"#,
		),
		(
			"operators",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { var v: [i32 * 4] = [3; 4]; v = v * [2; 4] + [4, 4, 4, 4]; v += [1, 0, 0, 1]; exit(v.reduce_sum()); }
"#,
		),
		(
			"field_tuple",
			r#"
![C] fun exit(code: i32);
struct S { v: [i32 * 2]; }
![entry] pub fun main() { let s = S { v: [20, 1] }; let t: ([i32 * 2], i32) = ([10, 1], 10); let (a, b) = t; exit(s.v.reduce_sum() + a.reduce_sum() + b); }
"#,
		),
		(
			"nested",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let m: [[i32 * 2]; 2] = [[1, 2], [30, 9]]; let r: [[i32 * 2]; 3] = [[1; 2]; 3]; exit(m[0].reduce_sum() + m[1].reduce_sum() + r[2].reduce_sum() - 2); }
"#,
		),
		(
			"bools",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let v: [bool * 4] = [true, false, true, false]; let w: [bool * 4] = [true, false; 2]; if v == w { exit(42); } exit(1); }
"#,
		),
		(
			"global",
			r#"
![C] fun exit(code: i32);
var A: [i32 * 4] = [10, 11, 12, 9]; var B: [f32 * 2] = [1.5; 2]; let C: [i64 * 2] = [-1, -2];
![entry] pub fun main() { if B.reduce_sum() == 3.0 && C.reduce_sum() == -3 { exit(A.reduce_sum()); } exit(1); }
"#,
		),
		(
			"generic_t",
			r#"
![C] fun exit(code: i32);
generic<T> reqs T: core::marker::Copy { pub fun f(x: T, y: T) -> [T * 4] { let v: [T * 4] = [x, y; 2]; v } }
![entry] pub fun main() { exit(f::<i32>(20, 1).reduce_sum() + f::<i8>(0, 0).reduce_sum() as i32); }
"#,
		),
		(
			"block_tail",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let v: [i32 * 2] = { let a = 20; [a, 22] }; exit(v.reduce_sum()); }
"#,
		),
		(
			"option_v",
			r#"
![C] fun exit(code: i32);
use core::option::*;
![entry] pub fun main() { let o = Option::<[i32 * 2]>::Some([20, 22]); exit(match o { Some(v) => v.reduce_sum(), None => 1 }); }
"#,
		),
		(
			"method_arg",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let v: [i32 * 2] = [3, 50]; exit(v.min([40, 39]).reduce_sum()); }
"#,
		),
		(
			"ref_lit",
			r#"
![C] fun exit(code: i32);
fun f(v: &[i32 * 2]) -> i32 { v.^.reduce_sum() }
![entry] pub fun main() { exit(f([20, 22].&)); }
"#,
		),
	]);
}

/// Without a vector to fill, a literal is an array.
#[test]
#[cfg(target_os = "linux")]
fn e2e_sequence_literal_arrays() {
	let env = QwTestEnv::new("sequence_literal_arrays");
	env.run_all(&[
		(
			"stays_array",
			r#"
![C] fun exit(code: i32);
fun g(a: [i32; 2]) -> i32 { a[0] + a[1] }
![entry] pub fun main() { let a = [10, 11]; let b: [i32; 2] = [1; 2]; let i = [5, 6][1]; exit(g(a) + g(b) + g([5, 6]) + g([a[0] * 0, 1]) + i + 1); }
"#,
		),
		(
			"mul_elem",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = 21; let x = [a * 2]; exit(x[0]); }
"#,
		),
	]);
}

/// Only the literal itself becomes a vector, and only one that fits.
#[test]
fn e2e_sequence_literal_errors() {
	let env = QwTestEnv::new("sequence_literal_errors");
	for (src, expected) in [
		(
			r#"
![C] fun exit(code: i32);
fun f(v: [i32 * 2]) {}
![entry] pub fun main() { let a = [1, 2]; f(a); exit(1); }
"#,
			"E000c",
		),
		(
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a: [i32; 2] = [1, 2]; let v: [i32 * 2] = a; exit(1); }
"#,
			"E000c",
		),
		(
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = [1, 2]; let c = true; let v: [i32 * 2] = if c { [1, 2] } else { a }; exit(1); }
"#,
			"E000c",
		),
		(
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let v: [i32 * 4] = [1, 2, 3]; exit(1); }
"#,
			"E000c",
		),
		(
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let v: [f32 * 8] = [1.0; 4]; exit(1); }
"#,
			"E000c",
		),
		(
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let v: [i32 * 2] = [1.0, 2.0]; exit(1); }
"#,
			"E000c",
		),
		(
			r#"
![C] fun exit(code: i32);
struct S { x: i32; }
generic<T> { pub fun f(x: T) -> i32 { let v: [T * 1] = [x]; 1 } }
![entry] pub fun main() { exit(f::<S>(S { x: 1 })); }
"#,
			"E0092",
		),
		(
			r#"
![C] fun exit(code: i32);
fun f(v: [i32 * 0]) {}
![entry] pub fun main() { exit(1); }
"#,
			"a vector of 0 lanes",
		),
	] {
		env.check_err(src, expected);
	}
}

/// `[x; N]` evaluates `x` once and copies it.
#[test]
#[cfg(target_os = "linux")]
fn e2e_repeat_literal() {
	let env = QwTestEnv::new("repeat_literal");
	env.run_all(&[
		(
			"once",
			r#"
![C] fun exit(code: i32);
var C: i32 = 0;
fun g() -> i32 { C = C + 1; 10 }
![entry] pub fun main() { let v: [i32; 4] = [g(); 4]; exit(C + v[0] + v[3] + 21); }
"#,
		),
		(
			"once_vec",
			r#"
![C] fun exit(code: i32);
var C: i32 = 0;
fun g() -> i32 { C = C + 1; 10 }
![entry] pub fun main() { let v: [i32 * 4] = [g(); 4]; exit(C + v.reduce_sum() + 1); }
"#,
		),
		(
			"once_pat",
			r#"
![C] fun exit(code: i32);
var C: i32 = 0;
fun g() -> i32 { C = C + 1; C }
![entry] pub fun main() { let v = [g(), g() * 10; 3]; exit(C + v[0] + v[1] + v[4] + v[5] - 2); }
"#,
		),
		(
			"once_zero",
			r#"
![C] fun exit(code: i32);
var C: i32 = 41;
fun g() -> i32 { C = C + 1; 10 }
![entry] pub fun main() { let v: [i32; 0] = [g(); 0]; exit(C); }
"#,
		),
		(
			"global",
			r#"
![C] fun exit(code: i32);
var A: [i32; 4] = [-1; 4]; var B: [i32; 4] = [20, 1; 2]; let M: [[i32; 2]; 2] = [[1; 2]; 2];
![entry] pub fun main() { exit(A[3] + B[2] * 2 + B[3] + M[1][1] + 1); }
"#,
		),
		(
			"nested",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let x = 7; let m = [[x; 3]; 2]; exit(m[0][0] * 5 + m[1][2]); }
"#,
		),
		(
			"tuple_e",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let x = 7; let m = [(x, 14); 2]; let (p, q) = m[1]; exit(p * 4 + q); }
"#,
		),
		(
			"unit_e",
			r#"
![C] fun exit(code: i32);
fun u() {}
![entry] pub fun main() { let m = [u(); 3]; let k = [(); 2]; exit(42); }
"#,
		),
		(
			"mutate",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { var a = [1; 4]; a[0] = 39; exit(a[0] + a[1] + a[2] + a[3]); }
"#,
		),
		(
			"refs",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let x = 21; let a = [x.&; 2]; exit(a[0].^ + a[1].^); }
"#,
		),
		(
			"nc_one",
			r#"
![C] fun exit(code: i32);
struct D { x: i32; }
![entry] pub fun main() { let d = D { x: 42 }; let a: [D; 1] = [d; 1]; exit(a[0].x); }
"#,
		),
		(
			"copy_i",
			r#"
![C] fun exit(code: i32);
struct D { x: i32; }
impl D: core::marker::Copy {}
![entry] pub fun main() { let a: [D; 2] = [D { x: 21 }; 2]; exit(a[0].x + a[1].x); }
"#,
		),
		(
			"none",
			r#"
![C] fun exit(code: i32);
use core::option::*;
![entry] pub fun main() { let a: [?i32; 3] = [Option::<i32>::None; 3]; exit(match a[2] { Some(x) => x, _ => 42 }); }
"#,
		),
		(
			"big",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let x = 42; let a: [i32; 5000] = [x; 5000]; let b = [1; 5000]; exit(a[4999] * b[4999]); }
"#,
		),
		(
			"calc_len",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a: [i32; 6] = [21; {2 * 3}]; exit(a[5] * 2); }
"#,
		),
		(
			"empty_rep",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a: [i32; 0] = [1; 0]; exit(42); }
"#,
		),
		(
			"drop_one",
			r#"
![C] fun exit(code: i32);
use core::ops::Drop;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + self.x; } }
![entry] pub fun main() { { let a = [D { x: 40 }; 1]; } { let b = [D { x: 2 }; 0]; } exit(C); }
"#,
		),
		(
			"vec_global",
			r#"
![C] fun exit(code: i32);
var A: [i32 * 4] = [10, 11; 2];
![entry] pub fun main() { exit(A.reduce_sum()); }
"#,
		),
		(
			"cross_block",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let c = true; let a = [if c { 21 } else { 1 }; 2]; exit(a[0] + a[1]); }
"#,
		),
		(
			"zero_named",
			r#"
![C] fun exit(code: i32);
use core::ops::Drop;
var C: i32 = 40;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + self.x; } }
![entry] pub fun main() { { let d = D { x: 2 }; let b = [d; 0]; } exit(C); }
"#,
		),
	]);
}

/// The count of `[x; N]` may be a value parameter.
#[test]
#[cfg(target_os = "linux")]
fn e2e_repeat_literal_generic() {
	let env = QwTestEnv::new("repeat_literal_generic");
	env.run_all(&[
		(
			"gen_n",
			r#"
![C] fun exit(code: i32);
generic<N: usize> { pub fun f(x: i32) -> [i32; N] { [x; N] } }
![entry] pub fun main() { let a = f::<3,>(14); exit(a[0] + a[1] + a[2]); }
"#,
		),
		(
			"gen_tn",
			r#"
![C] fun exit(code: i32);
generic<T; N: usize> reqs T: core::marker::Copy { pub fun f(x: T) -> [T; N] { let a: [T; N] = [x; N]; a } }
![entry] pub fun main() { exit(f::<i32, 2,>(21)[1] * 2 + f::<i64, 5,>(0)[4] as i32); }
"#,
		),
		(
			"gen_vec",
			r#"
![C] fun exit(code: i32);
generic<T; N: usize> reqs T: core::marker::Copy { pub fun f(x: T) -> [T * N] { let a: [T * N] = [x; N]; a } }
![entry] pub fun main() { exit(f::<i32, 2,>(21).reduce_sum()); }
"#,
		),
		(
			"gen_once",
			r#"
![C] fun exit(code: i32);
var C: i32 = 0;
fun g() -> i32 { C = C + 1; 10 }
generic<N: usize> { pub fun f() -> [i32; N] { [g(); N] } }
![entry] pub fun main() { let a = f::<4,>(); exit(C + a[3] + 31); }
"#,
		),
		(
			"gen_pat",
			r#"
![C] fun exit(code: i32);
generic<N: usize> { pub fun f(x: i32) -> i32 { let a = [x, 1; N]; a[2] + a[3] } }
![entry] pub fun main() { exit(f::<2,>(41)); }
"#,
		),
		(
			"gen_const",
			r#"
![C] fun exit(code: i32);
generic<N: usize> { pub fun f() -> i32 { let a = [7; N]; a[5] } }
![entry] pub fun main() { exit(f::<6,>() * 6); }
"#,
		),
		(
			"gen_struct",
			r#"
![C] fun exit(code: i32);
generic<T; N: usize> reqs T: core::marker::Copy { struct A { v: [T; N]; } impl A<T, N> { pub fun fill(x: T) -> A<T, N> { A::<T, N> { v: [x; N] } } } }
![entry] pub fun main() { let a = A::<i32, 3,>::fill(14); exit(a.v[0] + a.v[1] + a.v[2]); }
"#,
		),
		(
			"index_direct",
			r#"
![C] fun exit(code: i32);
generic<N: usize> { pub fun f(x: i32) -> i32 { [x; N][1] } }
![entry] pub fun main() { let x = 21; exit([x; 3][2] + f::<2,>(21)); }
"#,
		),
		(
			"call_index",
			r#"
![C] fun exit(code: i32);
fun g() -> [i32; 2] { [1, 42] }
generic<T> { pub fun f(x: T) -> i32 { g()[1] } }
![entry] pub fun main() { exit(f::<i32>(1)); }
"#,
		),
	]);
}

#[test]
fn e2e_repeat_literal_errors() {
	let env = QwTestEnv::new("repeat_literal_errors");
	for (src, expected) in [
		(
			r#"
![C] fun exit(code: i32);
generic<N: usize, M: usize> { pub fun f() -> [i32; N] { [1; M] } }
![entry] pub fun main() { let a = f::<2, 2,>(); exit(1); }
"#,
			"E000c",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<N: usize> { pub fun f() -> [i32; N] { [1; 3] } }
![entry] pub fun main() { let a = f::<3,>(); exit(1); }
"#,
			"E000c",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<N: usize> { pub fun f() -> [i32; N] { [1, 2; N] } }
![entry] pub fun main() { let a = f::<3,>(); exit(1); }
"#,
			"E000c",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<N: usize> { pub fun f() -> i32 { let v: [i32 * N] = [1; N]; 1 } }
![entry] pub fun main() { exit(f::<0,>()); }
"#,
			"a vector of 0 lanes",
		),
		(
			r#"
![C] fun exit(code: i32);
fun g() -> i32 { 1 }
var A: [i32; 4] = [g(); 4];
![entry] pub fun main() { exit(1); }
"#,
			"E0029",
		),
		(
			r#"
![C] fun exit(code: i32);
struct D { x: i32; }
![entry] pub fun main() { let d = D { x: 1 }; let a: [D; 2] = [d; 2]; exit(1); }
"#,
			"E0094",
		),
		(
			r#"
![C] fun exit(code: i32);
struct D { x: i32; }
![entry] pub fun main() { let a: [D; 2] = [D { x: 21 }; 2]; exit(a[0].x + a[1].x); }
"#,
			"E0094",
		),
		(
			r#"
![C] fun exit(code: i32);
struct D { x: i32; }
fun mk() -> D { D { x: 1 } }
![entry] pub fun main() { let a = [mk(); 2]; exit(1); }
"#,
			"E0094",
		),
		(
			r#"
![C] fun exit(code: i32);
use core::option::*;
struct D { x: i32; }
![entry] pub fun main() { let a: [?D; 3] = [Option::<D>::None; 3]; exit(1); }
"#,
			"E0094",
		),
		(
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { var x = 1; let a = [x.&uniq; 2]; exit(1); }
"#,
			"E0094",
		),
		(
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = [21; -1]; exit(1); }
"#,
			"E0028",
		),
		(
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let n = 3; let a = [21; n]; exit(1); }
"#,
			"E0028",
		),
		(
			r#"
![C] fun exit(code: i32);
fun f(a: [i32; -1]) {}
![entry] pub fun main() { exit(1); }
"#,
			"E0028",
		),
		(
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = [21; true]; exit(1); }
"#,
			"E0028",
		),
		(
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = [1, 2; 18446744073709551615]; exit(1); }
"#,
			"E0028",
		),
	] {
		env.check_err(src, expected);
	}
}

/// The impl of a super-trait may be in any block, or be concrete.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_super_trait_in_other_block() {
	let env = QwTestEnv::new("generic_super_trait_in_other_block");
	env.run_all(&[
		(
			"eq_same",
			r#"
![C] fun exit(code: i32);
use core::cmp::{PartialEq, Eq};
generic<T> { pub struct Vec2 { x: T; y: T; } impl Vec2<T>: PartialEq<Vec2<T>> { fun eq(&self, o: &Vec2<T>) -> bool { true } fun ne(&self, o: &Vec2<T>) -> bool { false } } impl Vec2<T>: Eq<Vec2<T>> {} }
![entry] pub fun main() { exit(42); }
"#,
		),
		(
			"eq_eq_apart",
			r#"
![C] fun exit(code: i32);
use core::cmp::{PartialEq, Eq};
generic<T> { pub struct Vec2 { x: T; y: T; } impl Vec2<T>: PartialEq<Vec2<T>> { fun eq(&self, o: &Vec2<T>) -> bool { true } fun ne(&self, o: &Vec2<T>) -> bool { false } } }
generic<T> { impl Vec2<T>: Eq<Vec2<T>> {} }
![entry] pub fun main() { exit(42); }
"#,
		),
		(
			"eq_three",
			r#"
![C] fun exit(code: i32);
use core::cmp::{PartialEq, Eq};
generic<T> { pub struct Vec2 { x: T; y: T; } }
generic<T> { impl Vec2<T>: PartialEq<Vec2<T>> { fun eq(&self, o: &Vec2<T>) -> bool { true } fun ne(&self, o: &Vec2<T>) -> bool { false } } }
generic<T> { impl Vec2<T>: Eq<Vec2<T>> {} }
![entry] pub fun main() { exit(42); }
"#,
		),
		(
			"eq_eq_first",
			r#"
![C] fun exit(code: i32);
use core::cmp::{PartialEq, Eq};
generic<T> { pub struct Vec2 { x: T; y: T; } }
generic<T> { impl Vec2<T>: Eq<Vec2<T>> {} }
generic<T> { impl Vec2<T>: PartialEq<Vec2<T>> { fun eq(&self, o: &Vec2<T>) -> bool { true } fun ne(&self, o: &Vec2<T>) -> bool { false } } }
![entry] pub fun main() { exit(42); }
"#,
		),
		(
			"eq_same_impl_block",
			r#"
![C] fun exit(code: i32);
use core::cmp::{PartialEq, Eq};
generic<T> { pub struct Vec2 { x: T; y: T; } }
generic<T> { impl Vec2<T>: PartialEq<Vec2<T>> { fun eq(&self, o: &Vec2<T>) -> bool { true } fun ne(&self, o: &Vec2<T>) -> bool { false } } impl Vec2<T>: Eq<Vec2<T>> {} }
![entry] pub fun main() { exit(42); }
"#,
		),
		(
			"eq_concrete_eq",
			r#"
![C] fun exit(code: i32);
use core::cmp::{PartialEq, Eq};
generic<T> { pub struct Vec2 { x: T; y: T; } impl Vec2<T>: PartialEq<Vec2<T>> { fun eq(&self, o: &Vec2<T>) -> bool { true } fun ne(&self, o: &Vec2<T>) -> bool { false } } }
impl Vec2<i32>: Eq<Vec2<i32>> {}
![entry] pub fun main() { exit(42); }
"#,
		),
	]);
}

/// A body uses the methods, operators and super-traits its requirements promise.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_reqs_bodies() {
	let env = QwTestEnv::new("generic_reqs_bodies");
	env.run_all(&[
		(
			"byval",
			r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
struct S { x: i32; } impl S: Tr { fun f(&self) -> i32 { self.x } }
generic<T> reqs T: Tr { pub fun g(x: T) -> i32 { x.f() } }
![entry] pub fun main() { exit(g::<S>(S { x: 42 })); }
"#,
		),
		(
			"add",
			r#"
![C] fun exit(code: i32);
use core::ops::Add;
generic<T> reqs T: Add(self, T) -> T { pub fun g(a: T, b: T) -> T { a + b } }
![entry] pub fun main() { exit(g::<i32>(40, 2)  + g::<i64>(0, 0) as i32 + g::<f32>(0.5, -0.5) as i32); }
"#,
		),
		(
			"add_assoc",
			r#"
![C] fun exit(code: i32);
use core::ops::Add;
generic<T> reqs T: Add<T> { pub fun g(a: T, b: T) { let c = a + b; } }
![entry] pub fun main() { g::<i32>(40, 2); exit(42); }
"#,
		),
		(
			"user_add",
			r#"
![C] fun exit(code: i32);
use core::ops::Add;
struct A { x: i32; } impl A: Add<A> { type Output = A; fun add(self, o: A) -> A { A { x: self.x + o.x } } }
generic<T> reqs T: Add(self, T) -> T { pub fun g(a: T, b: T) -> T { a + b } }
![entry] pub fun main() { exit(g::<A>(A { x: 40 }, A { x: 2 }).x); }
"#,
		),
		(
			"eq",
			r#"
![C] fun exit(code: i32);
use core::cmp::PartialEq;
generic<T> reqs T: PartialEq<T> { pub fun g(a: &T, b: &T) -> bool { a.^ == b.^ } }
![entry] pub fun main() { let a = 1; let b = 1; if g::<i32>(a.&, b.&) { exit(42); } exit(1); }
"#,
		),
		(
			"super",
			r#"
![C] fun exit(code: i32);
use core::cmp::*;
generic<T> reqs T: PartialOrd<T> { pub fun mx(a: T, b: T) -> bool { a < b && a != b && !(a == b) } }
![entry] pub fun main() { if mx::<i32>(1, 2) && !mx::<f64>(2.0, 1.0) { exit(42); } exit(1); }
"#,
		),
		(
			"conv",
			r#"
![C] fun exit(code: i32);
generic<T> { pub trait Conv { fun conv(&self) -> T; } }
struct S { x: i32; } impl S: Conv<i32> { fun conv(&self) -> i32 { self.x } }
generic<T, U> reqs T: Conv<U> { pub fun h(x: &T, y: U) -> U { x.conv() } }
![entry] pub fun main() { let a = S { x: 42 }; exit(h::<S, i32>(a.&, 1)); }
"#,
		),
		(
			"multi",
			r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
struct S { x: i32; } impl S: Tr { fun f(&self) -> i32 { self.x } }
pub trait Tw { fun w(&uniq self, n: i32); } impl S: Tw { fun w(&uniq self, n: i32) { self.x += n; } }
generic<T, U> reqs T: Tr + Tw, U: Tr { pub fun h(x: &uniq T, y: &U) -> i32 { x.w(y.f()); x.f() } }
![entry] pub fun main() { var a = S { x: 40 }; let b = S { x: 2 }; exit(h::<S, S>(a.&uniq, b.&)); }
"#,
		),
		(
			"static",
			r#"
![C] fun exit(code: i32);
pub trait Def { fun def() -> Self; }
impl i32: Def { fun def() -> i32 { 42 } }
generic<T> reqs T: Def { pub fun h() -> T { T::def() } }
![entry] pub fun main() { exit(h::<i32>()); }
"#,
		),
		(
			"call_generic",
			r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
struct S { x: i32; } impl S: Tr { fun f(&self) -> i32 { self.x } }
generic<T> reqs T: Tr { pub fun g(x: &T) -> i32 { x.f() } }
generic<U> reqs U: Tr { pub fun h(x: &U) -> i32 { g::<U>(x) } }
![entry] pub fun main() { let a = S { x: 42 }; exit(h::<S>(a.&)); }
"#,
		),
		(
			"struct_req",
			r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
struct S { x: i32; } impl S: Tr { fun f(&self) -> i32 { self.x } }
generic<T> reqs T: Tr { pub struct B { v: T; } impl B<T> { pub fun g(&self) -> i32 { self.v.f() } } }
![entry] pub fun main() { let b = B::<S> { v: S { x: 42 } }; exit(b.g()); }
"#,
		),
		(
			"copy",
			r#"
![C] fun exit(code: i32);
use core::marker::Copy;
struct C { x: i32; } impl C: Copy {}
generic<T> reqs T: Copy { pub fun d(x: T) -> T { let a = x; x } }
![entry] pub fun main() { let t = d::<(i32, [u8; 2])>((1, [1, 1])); let r = 1; d::<&i32>(r.&); exit(d::<i32>(41) + d::<C>(C { x: 1 }).x); }
"#,
		),
	]);
}

/// An impl applies where the requirements of its block hold.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_reqs_on_impls() {
	let env = QwTestEnv::new("generic_reqs_on_impls");
	env.run_all(&[
		(
			"cond_impl",
			r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
struct S { x: i32; } impl S: Tr { fun f(&self) -> i32 { self.x } }
generic<T> { pub struct B { v: T; } }
generic<T> reqs T: Tr { impl B<T>: Tr { fun f(&self) -> i32 { self.v.f() } } }
generic<T> reqs T: Tr { pub fun g(x: &T) -> i32 { x.f() } }
![entry] pub fun main() { let b = B::<B<S>> { v: B::<S> { v: S { x: 42 } } }; exit(g::<B<B<S>>>(b.&)); }
"#,
		),
		(
			"two_cond",
			r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
struct S { x: i32; } impl S: Tr { fun f(&self) -> i32 { self.x } }
pub trait Ts { fun q(&self) -> i32; } impl i32: Ts { fun q(&self) -> i32 { self.^ } }
generic<T> { pub struct B { v: T; } }
generic<T> reqs T: Tr { impl B<T> { fun get(&self) -> i32 { self.v.f() } } }
generic<T> reqs T: Ts { impl B<T> { fun get(&self) -> i32 { self.v.q() } } }
![entry] pub fun main() { let b = B::<i32> { v: 2 }; let c = B::<S> { v: S { x: 40 } }; exit(b.get() + c.get()); }
"#,
		),
		(
			"blanket",
			r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
struct S { x: i32; } impl S: Tr { fun f(&self) -> i32 { self.x } }
pub trait Dbl { fun d(&self) -> i32; }
generic<T> reqs T: Tr { impl T: Dbl { fun d(&self) -> i32 { self.f() * 2 } } }
![entry] pub fun main() { let a = S { x: 21 }; exit(a.d()); }
"#,
		),
		(
			"eq_generic",
			r#"
![C] fun exit(code: i32);
use core::cmp::PartialEq;
generic<T> { pub struct V { x: T; y: T; } }
generic<T> reqs T: PartialEq<T> { impl V<T>: PartialEq<V<T>> { fun eq(&self, o: &V<T>) -> bool { self.x == o.x && self.y == o.y } fun ne(&self, o: &V<T>) -> bool { !(self.^ == o.^) } } }
![entry] pub fun main() { let a = V::<i32> { x: 1, y: 2 }; let b = V::<i32> { x: 1, y: 2 }; if a == b && !(a != b) { exit(42); } exit(1); }
"#,
		),
		(
			"dyn_gen",
			r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
struct S { x: i32; } impl S: Tr { fun f(&self) -> i32 { self.x } }
generic<T> { pub struct B { v: T; } }
generic<T> reqs T: Tr { impl B<T>: Tr { fun f(&self) -> i32 { self.v.f() } } }
fun g(x: &dyn Tr) -> i32 { x.f() }
![entry] pub fun main() { let b = B::<S> { v: S { x: 42 } }; exit(g(b.& as &dyn Tr)); }
"#,
		),
		(
			"fwd_reqs",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let s = S { x: 42 }; exit(g::<S>(s.&)); }
generic<T> reqs T: Tr { pub fun g(x: &T) -> i32 { h::<T>(x) } }
generic<U> reqs U: Tr { pub fun h(x: &U) -> i32 { x.f() } }
struct S { x: i32; } impl S: Tr { fun f(&self) -> i32 { self.x } }
pub trait Tr { fun f(&self) -> i32; }
"#,
		),
	]);
}

/// What a body, an impl or a caller cannot rely on.
#[test]
fn e2e_generic_reqs_errors() {
	let env = QwTestEnv::new("generic_reqs_errors");
	for (src, expected) in [
		(
			r#"
![C] fun exit(code: i32);
use core::cmp::{PartialEq, Eq};
generic<T> { pub struct Vec2 { x: T; y: T; } impl Vec2<T>: Eq<Vec2<T>> {} }
![entry] pub fun main() { exit(42); }
"#,
			"E0016",
		),
		(
			r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
struct S { x: i32; } impl S: Tr { fun f(&self) -> i32 { self.x } }
generic<T> reqs T: Tr { pub fun g(x: &T) -> i32 { x.f() } }
![entry] pub fun main() { let a = 1; exit(g::<i32>(a.&)); }
"#,
			"E0016",
		),
		(
			r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
struct S { x: i32; } impl S: Tr { fun f(&self) -> i32 { self.x } }
generic<T> { pub fun g(x: &T) -> i32 { x.f() } }
![entry] pub fun main() { let a = S { x: 42 }; exit(g::<S>(a.&)); }
"#,
			"E0012",
		),
		(
			r#"
![C] fun exit(code: i32);
use core::ops::Add;
generic<T> reqs T: Add<T> { pub fun g(a: T, b: T) -> T { a + b } }
![entry] pub fun main() { exit(g::<i32>(40, 2)); }
"#,
			"E000c",
		),
		(
			r#"
![C] fun exit(code: i32);
use core::ops::Add;
struct A { x: i32; } impl A: Add<A> { type Output = i32; fun add(self, o: A) -> i32 { 1 } }
generic<T> reqs T: Add(self, T) -> T { pub fun g(a: T, b: T) -> T { a + b } }
![entry] pub fun main() { g::<A>(A { x: 1 }, A { x: 1 }); exit(1); }
"#,
			"E000c",
		),
		(
			r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
struct S { x: i32; } impl S: Tr { fun f(&self) -> i32 { self.x } }
generic<T> reqs T: Tr { pub fun g(x: &T) -> i32 { x.f() } }
generic<U> { pub fun h(x: &U) -> i32 { g::<U>(x) } }
![entry] pub fun main() { let a = S { x: 42 }; exit(h::<S>(a.&)); }
"#,
			"E0016",
		),
		(
			r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
struct S { x: i32; } impl S: Tr { fun f(&self) -> i32 { self.x } }
generic<T> reqs T: Tr { pub struct B { v: T; } }
fun q(b: &B<i32>) {}
![entry] pub fun main() { exit(1); }
"#,
			"E0016",
		),
		(
			r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
struct S { x: i32; } impl S: Tr { fun f(&self) -> i32 { self.x } }
generic<T> { pub struct B { v: T; } }
generic<T> reqs T: Tr { impl B<T>: Tr { fun f(&self) -> i32 { self.v.f() } } }
generic<T> reqs T: Tr { pub fun g(x: &T) -> i32 { x.f() } }
![entry] pub fun main() { let b = B::<i32> { v: 1 }; exit(g::<B<i32>>(b.&)); }
"#,
			"E0016",
		),
		(
			r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
struct S { x: i32; } impl S: Tr { fun f(&self) -> i32 { self.x } }
generic<T> { pub struct B { v: T; } }
generic<T> reqs T: Tr { impl B<T>: Tr { fun f(&self) -> i32 { self.v.f() } } }
![entry] pub fun main() { let b = B::<i32> { v: 1 }; exit(b.f()); }
"#,
			"E0012",
		),
		(
			r#"
![C] fun exit(code: i32);
pub trait A {} pub trait B {}
generic<T> reqs T: A { impl T: B {} }
generic<T> reqs T: B { impl T: A {} }
generic<T> reqs T: A { pub fun g(x: T) {} }
![entry] pub fun main() { g::<i32>(1); exit(1); }
"#,
			"E0016",
		),
		(
			r#"
![C] fun exit(code: i32);
use core::marker::Copy;
struct C { x: i32; }
generic<T> reqs T: Copy { pub fun d(x: T) -> T { let a = x; x } }
![entry] pub fun main() { exit(d::<C>(C { x: 1 }).x); }
"#,
			"E0016",
		),
		(
			r#"
![C] fun exit(code: i32);
pub trait A { fun f(&self); } pub trait B { fun f(&self); }
generic<T> reqs T: A + B { pub fun g(x: &T) { x.f(); } }
![entry] pub fun main() { exit(1); }
"#,
			"E0021",
		),
	] {
		env.check_err(src, expected);
	}
}

/// Counts are compared as sums and products of value parameters.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_value_arithmetic() {
	let env = QwTestEnv::new("generic_value_arithmetic");
	env.run_all(&[
		(
			"n2",
			r#"
![C] fun exit(code: i32);
generic<T; N: usize> reqs T: core::marker::Copy { pub fun f(a: T, b: T) -> [T; N * 2] { let r: [T; N + N] = [a, b; N]; r } }
![entry] pub fun main() { let r = f::<i32, 3>(20, 1); exit(r[0] + r[4] + r[1] + r[5]); }
"#,
		),
		(
			"nested_gt",
			r#"
![C] fun exit(code: i32);
generic<T; N: usize> { pub struct A { pub d: [T; N]; } }
generic<T> { pub struct W { pub v: T; } }
fun g(w: W<A<i32, 2>>) -> i32 { w.v.d[1] }
![entry] pub fun main() { let w = W::<A<i32, 2>> { v: A::<i32, 2> { d: [1, 42] } }; exit(g(w)); }
"#,
		),
		(
			"gt_expr",
			r#"
![C] fun exit(code: i32);
generic<B: i32> { pub fun k() -> i32 { B } }
![entry] pub fun main() { let a = 5; if a > 3 && k::<3>() > 2 { exit(k::<{ 40 + 2 }>()); } exit(1); }
"#,
		),
		(
			"arith_arg",
			r#"
![C] fun exit(code: i32);
generic<B: i32> { pub fun k() -> i32 { B } }
![entry] pub fun main() { exit(k::<40 + 2>()); }
"#,
		),
		(
			"impl_n_only",
			r#"
![C] fun exit(code: i32);
generic<N: usize> { impl [i32; N] { pub fun cnt(&self) -> usize { N } } }
![entry] pub fun main() { let a = [0; 42]; exit(a.cnt() as i32); }
"#,
		),
	]);
}

/// Counts and patterns that differ.
#[test]
fn e2e_generic_value_mismatch() {
	let env = QwTestEnv::new("generic_value_mismatch");
	for (src, expected) in [
		(
			r#"
![C] fun exit(code: i32);
generic<T; N: usize> reqs T: core::marker::Copy { pub fun f(a: T, b: T) -> [T; N] { [a, b; N] } }
![entry] pub fun main() { let r = f::<i32, 3>(20, 1); exit(r[0]); }
"#,
			"E000c",
		),
		(
			r#"
![C] fun exit(code: i32);
generic<A: usize, B: usize> { pub struct M { pub x: i32; } }
generic<N: usize> { impl M<N, N> { pub fun sq(&self) -> i32 { self.x } } }
![entry] pub fun main() { let m = M::<2, 3> { x: 42 }; exit(m.sq()); }
"#,
			"E0012",
		),
	] {
		env.check_err(src, expected);
	}
}

/// `match` on a place moves only what a pattern binds.
#[test]
#[cfg(target_os = "linux")]
fn e2e_match_looks_in_place() {
	let env = QwTestEnv::new("match_looks_in_place");
	env.run_all(&[
		(
			"ref_match",
			r#"
![C] fun exit(code: i32);
variant V { A(i32), B }
fun f(v: &V) -> i32 { match v.^ { A(x) => x, B => 0 } }
![entry] pub fun main() { let v = V::A(42); exit(f(v.&)); }
"#,
		),
		(
			"kept",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + self.x; } }
variant V { A(D), B }
![entry] pub fun main() { { let v = V::A(D { x: 21 }); match v { A(_) => { C = C + 21; }, B => {} } if C != 21 { exit(1); } match v { A(_) => {}, B => { exit(2); } } } exit(C); }
"#,
		),
		(
			"moved",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + self.x; } }
variant V { A(D), B }
fun eat(d: D) {}
![entry] pub fun main() { { let v = V::A(D { x: 42 }); match v { A(d) => { eat(d); }, B => {} } } exit(C); }
"#,
		),
		(
			"option",
			r#"
![C] fun exit(code: i32);
use core::option::*;
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + self.x; } }
fun f(o: &?D) -> bool { o.is_some() }
![entry] pub fun main() { { let o: ?D = Option::<D>::Some(D { x: 42 }); if !f(o.&) { exit(1); } if C != 0 { exit(2); } } exit(C); }
"#,
		),
	]);
}

/// Every value that reaches a generic body is dropped once.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_drops_once() {
	let env = QwTestEnv::new("generic_drops_once");
	env.run_all(&[
		(
			"returned",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + self.x; } }
generic<T> { pub fun id(x: T) -> T { x } }
![entry] pub fun main() { { let _d = id::<D>(id::<D>(D { x: 42 })); if C != 0 { exit(1); } } exit(C); }
"#,
		),
		(
			"conditional",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + self.x; } }
generic<T> { pub fun f(x: T, keep: bool) { if keep { let _y = x; } } }
![entry] pub fun main() { f::<D>(D { x: 21 }, true); f::<D>(D { x: 21 }, false); exit(C); }
"#,
		),
		(
			"unwrap_or",
			r#"
![C] fun exit(code: i32);
use core::option::*;
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + self.x; } }
![entry] pub fun main() { { let o: ?D = Option::<D>::Some(D { x: 20 }); let _d = o.unwrap_or(D { x: 22 }); if C != 22 { exit(1); } } exit(C); }
"#,
		),
		(
			"field",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + self.x; } }
generic<T> { pub struct B { pub v: T; } }
![entry] pub fun main() { { let _b = B::<B<D>> { v: B::<D> { v: D { x: 42 } } }; } exit(C); }
"#,
		),
		(
			"reqs_drop",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + self.x; } }
pub trait Tr {} impl i32: Tr {}
generic<T> { pub struct B { pub v: T; } }
generic<T> reqs T: Tr { impl B<T>: Drop { fun drop(self) { C = C + 42; } } }
![entry] pub fun main() { { let _a = B::<i32> { v: 1 }; let _b = B::<i64> { v: 1 }; } exit(C); }
"#,
		),
	]);
}

/// Operators, iterators, properties and recursion through requirements.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_reqs_operators() {
	let env = QwTestEnv::new("generic_reqs_operators");
	env.run_all(&[
		(
			"iter",
			r#"
![C] fun exit(code: i32);
use core::iter::*;
generic<I> reqs I: Iterator { pub fun count(it: I) -> i32 { var n = 0; for _ in it { n += 1; } n } }
![entry] pub fun main() { exit(count::<Range<i32>>(0..42)); }
"#,
		),
		(
			"neg",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
generic<T> reqs T: Neg(self) -> T { pub fun n(a: T) -> T { -a } }
![entry] pub fun main() { exit(n::<i32>(-42)); }
"#,
		),
		(
			"addassign",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
generic<T> reqs T: AddAssign<T> { pub fun n(a: &uniq T, b: T) { a.^ += b; } }
![entry] pub fun main() { var x = 40; n::<i32>(x.&uniq, 2); exit(x); }
"#,
		),
		(
			"assoc_named",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
generic<T> reqs T: Add<T> { pub fun pick(a: T, b: T) -> i32 { let c = a + b; let d = c; 42 } }
![entry] pub fun main() { exit(pick::<i32>(1, 2)); }
"#,
		),
		(
			"mixed_ops",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
use core::marker::Copy;
generic<T> reqs T: Copy + Add(self, T) -> T + Mul(self, T) -> T { pub struct V { pub x: T; pub y: T; } impl V<T> { pub fun dot(&self, o: &V<T>) -> T { self.x * o.x + self.y * o.y } } }
![entry] pub fun main() { let a = V::<f64> { x: 4.0, y: 5.0 }; let b = V::<f64> { x: 3.0, y: 6.0 }; exit(a.dot(b.&) as i32); }
"#,
		),
		(
			"sam",
			r#"
![C] fun exit(code: i32);
pub trait Mapper { fun map(&self, x: i32) -> i32; }
struct A { k: i32; } impl A: Mapper { fun map(&self, x: i32) -> i32 { x + self.k } }
generic<F> reqs F: Mapper(&, i32) -> i32 { pub fun ap(f: &F) -> i32 { f.map(40) } }
![entry] pub fun main() { let a = A { k: 2 }; exit(ap::<A>(a.&)); }
"#,
		),
		(
			"prop_req",
			r#"
![C] fun exit(code: i32);
pub trait P { prop v: i32 { get(&self); } }
struct S { x: i32; } impl S: P { prop v: i32 { get(&self) { self.x } } }
generic<T> reqs T: P { pub fun g(x: &T) -> i32 { x.:v } }
![entry] pub fun main() { let s = S { x: 42 }; exit(g::<S>(s.&)); }
"#,
		),
		(
			"recursion",
			r#"
![C] fun exit(code: i32);
pub trait Tr { fun f(&self) -> i32; }
struct S { x: i32; } impl S: Tr { fun f(&self) -> i32 { self.x } }
generic<T> reqs T: Tr { pub fun g(x: &T, n: i32) -> i32 { if n == 0 { x.f() } else { g(x, n - 1) } } }
![entry] pub fun main() { let s = S { x: 42 }; exit(g::<S>(s.&, 5)); }
"#,
		),
	]);
}

/// A field or a payload that was moved out is not dropped again, the rest is.
#[test]
#[cfg(target_os = "linux")]
fn e2e_partial_moves_drop_once() {
	let env = QwTestEnv::new("partial_moves_drop_once");
	env.run_all(&[
		(
			"partial_drop",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + self.x; } }
struct P { a: D; b: D; }
fun eat(d: D) {}
![entry] pub fun main() { { let p = P { a: D { x: 40 }, b: D { x: 2 } }; eat(p.a); } exit(C); }
"#,
		),
		(
			"partial_drop_cond",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + self.x; } }
struct P { a: D; b: D; }
fun eat(d: D) {}
fun f(c: bool) { let p = P { a: D { x: 20 }, b: D { x: 1 } }; if c { eat(p.a); } }
![entry] pub fun main() { f(true); f(false); exit(C); }
"#,
		),
		(
			"local_match",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + self.x; } }
variant V { A(D), B }
fun mk() -> V { V::A(D { x: 42 }) }
fun eat(d: D) {}
![entry] pub fun main() { match mk() { A(d) => { eat(d); }, B => {} } exit(C); }
"#,
		),
		(
			"whole_or_field",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + self.x; } }
struct P { a: D; b: D; }
fun eat(d: D) {}
fun eatp(d: P) {}
fun f(n: i32) { let p = P { a: D { x: 10 }, b: D { x: 4 } }; if n == 0 { eat(p.a); } else { if n == 1 { eatp(p); } } }
![entry] pub fun main() { f(0); f(1); f(2); exit(C); }
"#,
		),
		(
			"param_loop",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
var C: i32 = 0;
struct D { x: i32; }
impl D: Drop { fun drop(self) { C = C + self.x; } }
fun eat(d: D) {}
struct P { a: D; b: D; }
fun f(p: P, c: bool) { if c { eat(p.b); } }
![entry] pub fun main() { var i = 0; while i < 2 { let q = P { a: D { x: 5 }, b: D { x: 6 } }; if i == 1 { eat(q.a); } i += 1; } f(P { a: D { x: 5 }, b: D { x: 5 } }, true); f(P { a: D { x: 5 }, b: D { x: 5 } }, false); exit(C); }
"#,
		),
	]);
}

/// A `Copy` impl with requirements holds only where they do.
#[test]
fn e2e_generic_conditional_copy() {
	let env = QwTestEnv::new("generic_conditional_copy");
	for (src, expected) in [
		(
			r#"
![C] fun exit(code: i32);
struct N { x: i32; }
generic<T> { pub struct B { pub v: T; } }
generic<T> reqs T: core::marker::Copy { impl B<T>: core::marker::Copy {} }
fun e(b: B<N>) {}
![entry] pub fun main() { let b = B::<N> { v: N { x: 1 } }; e(b); e(b); exit(1); }
"#,
			"E0071",
		),
		(
			r#"
![C] fun exit(code: i32);
use core::option::*;
struct N { x: i32; }
fun e(b: ?N) {}
![entry] pub fun main() { let b = Option::<N>::Some(N { x: 1 }); e(b); e(b); exit(1); }
"#,
			"E0071",
		),
	] {
		env.check_err(src, expected);
	}
}

/// Requirements, generic `Drop` impls and `&dyn` from a generic impl work across crates.
#[test]
#[cfg(target_os = "linux")]
fn e2e_generic_reqs_cross_crate() {
	let env = QwTestEnv::new("generic_reqs_cross_crate");
	let lib = r#"
use core::ops::*;
pub var C: i32 = 0;
pub trait Tr { fun f(&self) -> i32; }
generic<T> { pub struct B { pub v: T; } impl B<T>: Drop { fun drop(self) { C = C + 1; } } }
generic<T> reqs T: Tr { impl B<T>: Tr { fun f(&self) -> i32 { let r = self.v.f(); r } } }
generic<T> reqs T: Tr { pub fun g(x: &T) -> i32 { x.f() } }
generic<T> reqs T: Add(self, T) -> T { pub fun sum(a: T, b: T) -> T { let s = a + b; s } }
pub fun make() -> B<i32> { B::<i32> { v: 5 } }
"#;
	let app = |body: &str| {
		format!(
			"![C] fun exit(code: i32);\nuse lib::*;\nstruct S {{ x: i32; }}\nimpl S: Tr {{ fun f(&self) -> i32 {{ self.x }} }}\nfun d(x: &dyn Tr) -> i32 {{ x.f() }}\n![entry] pub fun main() {{ {body} }}\n"
		)
	};
	for body in [
		"let b = B::<S> { v: S { x: 42 } }; exit(g::<B<S>>(b.&));",
		"let b = B::<S> { v: S { x: 42 } }; exit(d(b.& as &dyn Tr));",
		"exit(sum::<i32>(40, 2));",
		"{ let _a = make(); let _b = B::<S> { v: S { x: 1 } }; } exit(lib::C + 40);",
	] {
		assert_eq!(env.run_with_lib(lib, &app(body)), 42, "{body}");
	}
}

/// What is wrong with a generic body is reported once, however many instances it has.
#[test]
fn e2e_generic_errors_not_repeated() {
	let env = QwTestEnv::new("generic_errors_not_repeated");
	let out = env.check(
		r#"
struct N { x: i32; }
generic<T> { pub fun dup(x: T) -> T { let _a = x; x } }
pub fun f() { dup::<N>(N { x: 1 }); dup::<i32>(1); dup::<i64>(1); }
"#,
	);
	let stderr = String::from_utf8_lossy(&out.stderr);
	assert_eq!(stderr.matches("E0071").count(), 2, "{stderr}");
	assert!(stderr.contains("due to 1 error"), "{stderr}");
}

/// A `![linear]` value cannot end in a generic body.
#[test]
fn e2e_generic_linear_argument() {
	let env = QwTestEnv::new("generic_linear_argument");
	env.check_ok(
		r#"
![linear] struct L { x: i32; }
impl L { pub fun close(self) {} }
generic<T> { pub fun id(x: T) -> T { x } }
pub fun f() { id::<L>(L { x: 1 }).close(); }
"#,
	);
	env.check_err(
		r#"
![linear] struct L { x: i32; }
generic<T> { pub fun eat(x: T) {} }
pub fun f() { eat::<L>(L { x: 1 }); }
"#,
		"E007",
	);
}

/// The receiver of `Trait(&self, T)` repeats the one the trait declares.
#[test]
#[cfg(target_os = "linux")]
fn e2e_sam_receiver_repeats_the_method() {
	let env = QwTestEnv::new("sam_receiver_repeats_the_method");
	let code = env.compile_and_run(
		r#"
![C] fun exit(code: i32);
pub trait M { fun m(&?uniq self, x: i32) -> i32; }
struct A { k: i32; } impl A: M { fun m(&?uniq self, x: i32) -> i32 { x + self.k } }
generic<F> reqs F: M(&, i32) -> i32 { pub fun ap(f: &F) -> i32 { f.m(40) } }
![entry] pub fun main() { let a = A { k: 2 }; exit(ap::<A>(a.&)); }
"#,
	);
	assert_eq!(code, 42);
	for (code, src) in [
		(
			"E0088",
			r#"
![C] fun exit(code: i32);
pub trait M { fun m(&self, x: i32) -> i32; }
struct A { k: i32; } impl A: M { fun m(&self, x: i32) -> i32 { x + self.k } }
generic<F> reqs F: M(self, i32) -> i32 { pub fun ap(f: &F) -> i32 { f.m(40) } }
![entry] pub fun main() { let a = A { k: 2 }; exit(ap::<A>(a.&)); }
"#,
		),
		(
			"E0099",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
generic<T> reqs T: Add(T) -> T { fun g(a: T) {} }
![entry] pub fun main() { exit(1); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}

/// Each impl of a trait in a `generic<self>` block chooses how it takes `self`.
#[test]
#[cfg(target_os = "linux")]
fn e2e_open_receiver_operators() {
	let env = QwTestEnv::new("open_receiver_operators");
	for (name, code, src) in [
		(
			"add_self",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Add(self, V) { type Output = Self; fun add(self, o: V) -> Output { V { a: self.a + o.a, b: self.b + o.b } } }
![entry] pub fun main() { exit((V { a: 40, b: 1 } + V { a: 2, b: 2 }).a); }
"#,
		),
		(
			"add_old",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Add<V> { type Output = Self; fun add(self, o: V) -> Output { V { a: self.a + o.a, b: self.b + o.b } } }
![entry] pub fun main() { exit((V { a: 40, b: 1 } + V { a: 2, b: 2 }).a); }
"#,
		),
		(
			"add_ref_auto",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Add(&self, V) { type Output = i32; fun add(&self, o: V) -> Output { self.a * 100 + o.a } }
![entry] pub fun main() { let v = V { a: 0, b: 1 }; let r = v + V { a: 41, b: 0 }; exit(r + v.b); }
"#,
		),
		(
			"add_both_value",
			43,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Add(self, V) { type Output = Self; fun add(self, o: V) -> Output { V { a: self.a + o.a, b: self.b + o.b } } }
impl V: Add(&self, V) { type Output = i32; fun add(&self, o: V) -> Output { self.a * 100 + o.a } }
![entry] pub fun main() { let v = V { a: 40, b: 1 }; let r = v + V { a: 3, b: 0 }; exit(r.a); }
"#,
		),
		(
			"add_both_ref",
			103,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Add(self, V) { type Output = Self; fun add(self, o: V) -> Output { V { a: self.a + o.a, b: self.b + o.b } } }
impl V: Add(&self, V) { type Output = i32; fun add(&self, o: V) -> Output { self.a * 100 + o.a } }
![entry] pub fun main() { let v = V { a: 1, b: 0 }; let r = v.& + V { a: 2, b: 0 }; exit(r + v.a); }
"#,
		),
		(
			"neg_ref",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Neg(&self) { type Output = i32; fun neg(&self) -> i32 { self.a + 2 } }
![entry] pub fun main() { let v = V { a: 40, b: 1 }; let r = -v; exit(r); }
"#,
		),
		(
			"neg_plain",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Neg { type Output = i32; fun neg(self) -> i32 { self.a + 2 } }
![entry] pub fun main() { exit(-V { a: 40, b: 1 }); }
"#,
		),
		(
			"user_trait",
			42,
			r#"
![C] fun exit(code: i32);
generic<self, A> { trait Call { type Out; fun call(self, a: A) -> Out; } }
struct K { k: i32; }
impl K: Call(&self, i32) { type Out = i32; fun call(&self, a: i32) -> i32 { self.k + a } }
impl K: Call(&uniq self, i32) { type Out = (); fun call(&uniq self, a: i32) { self.k = a; } }
generic<F> reqs F: Call(&self, i32) -> i32 { fun ap(f: &F, x: i32) -> i32 { f.call(x) } }
![entry] pub fun main() { var k = K { k: 0 }; k.&uniq.call(2); exit(ap::<K>(k.&, 40)); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{name}");
	}
	for (code, src) in [
		(
			"E0071",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Add(self, V) { type Output = Self; fun add(self, o: V) -> Output { V { a: self.a + o.a, b: self.b + o.b } } }
impl V: Add(&self, V) { type Output = i32; fun add(&self, o: V) -> Output { self.a * 100 + o.a } }
![entry] pub fun main() { let v = V { a: 40, b: 1 }; let r = v + V { a: 2, b: 2 }; exit(r.a + v.a); }
"#,
		),
		(
			"E000c",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Add(self, V) { type Output = Self; fun add(&self, o: V) -> Output { V { a: self.a + o.a, b: self.b + o.b } } }
![entry] pub fun main() { exit(1); }
"#,
		),
		(
			"E000c",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Add(self, V) -> i32 { type Output = Self; fun add(self, o: V) -> Output { V { a: self.a + o.a, b: self.b + o.b } } }
![entry] pub fun main() { exit(1); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}

/// `a[i]` reads through `&self` and writes through `&uniq self`.
#[test]
#[cfg(target_os = "linux")]
fn e2e_open_receiver_index() {
	let env = QwTestEnv::new("open_receiver_index");
	for (name, code, src) in [
		(
			"index_rw",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Index(&self, usize) { type Output = &i32; fun index(&self, i: usize) -> &i32 { if i == 0 { ret self.a.&; } self.b.& } }
impl V: Index(&uniq self, usize) { type Output = &uniq i32; fun index(&uniq self, i: usize) -> &uniq i32 { if i == 0 { ret self.a.&uniq; } self.b.&uniq } }
![entry] pub fun main() { var v = V { a: 1, b: 2 }; v[0] = 30; v[1] += 8; let r = v[1].&uniq; r.^ += 2; exit(v[0] + v[1]); }
"#,
		),
		(
			"index_ro",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Index(&self, usize) { type Output = &i32; fun index(&self, i: usize) -> &i32 { if i == 0 { ret self.a.&; } self.b.& } }
![entry] pub fun main() { let v = V { a: 40, b: 2 }; exit(v[0] + v[1]); }
"#,
		),
		(
			"index_two_reads",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Index(&self, usize) { type Output = &i32; fun index(&self, i: usize) -> &i32 { if i == 0 { ret self.a.&; } self.b.& } }
impl V: Index(&uniq self, usize) { type Output = &uniq i32; fun index(&uniq self, i: usize) -> &uniq i32 { if i == 0 { ret self.a.&uniq; } self.b.&uniq } }
![entry] pub fun main() { var v = V { a: 40, b: 2 }; let p = v[0].&; let q = v[1].&; exit(p.^ + q.^); }
"#,
		),
		(
			"index_through_ref",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Index(&self, usize) { type Output = &i32; fun index(&self, i: usize) -> &i32 { if i == 0 { ret self.a.&; } self.b.& } }
impl V: Index(&uniq self, usize) { type Output = &uniq i32; fun index(&uniq self, i: usize) -> &uniq i32 { if i == 0 { ret self.a.&uniq; } self.b.&uniq } }
fun f(v: &uniq V) { v[0] = 40; v[1] = v[0] - 38; }
fun g(v: &V) -> i32 { v[0] + v[1] }
![entry] pub fun main() { var v = V { a: 0, b: 0 }; f(v.&uniq); exit(g(v.&)); }
"#,
		),
		(
			"index_method",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Index(&self, usize) { type Output = &i32; fun index(&self, i: usize) -> &i32 { if i == 0 { ret self.a.&; } self.b.& } }
impl V: Index(&uniq self, usize) { type Output = &uniq i32; fun index(&uniq self, i: usize) -> &uniq i32 { if i == 0 { ret self.a.&uniq; } self.b.&uniq } }
![entry] pub fun main() { var v = V { a: 40, b: 0 }; v.&uniq.index(1).^ = 2; exit(v.index(0).^ + v.&.index(1).^); }
"#,
		),
		(
			"generic_index",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
generic<T> { struct B { v: [T; 2]; }
 impl B<T>: Index(&self, usize) { type Output = &T; fun index(&self, i: usize) -> &T { self.v[i].& } }
 impl B<T>: Index(&uniq self, usize) { type Output = &uniq T; fun index(&uniq self, i: usize) -> &uniq T { self.v[i].&uniq } } }
![entry] pub fun main() { var b = B::<i32> { v: [40, 0] }; b[1] = 2; exit(b[0] + b[1]); }
"#,
		),
		(
			"slice_index_trait",
			3,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
generic<T> { impl [T]: Neg(&self) { type Output = usize; fun neg(&self) -> usize { self.len() } } }
![entry] pub fun main() { let a: [i32; 3] = [1,2,3]; let s = unsafe { core::slice::from_raw::<i32>(a[0].& as ^i32, 3) }; exit((-s) as i32); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{name}");
	}
	for (code, src) in [
		(
			"E0009",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Index(&self, usize) { type Output = &i32; fun index(&self, i: usize) -> &i32 { if i == 0 { ret self.a.&; } self.b.& } }
![entry] pub fun main() { var v = V { a: 40, b: 2 }; v[0] = 3; exit(v[0]); }
"#,
		),
		(
			"E0009",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Index(&uniq self, usize) { type Output = &uniq i32; fun index(&uniq self, i: usize) -> &uniq i32 { if i == 0 { ret self.a.&uniq; } self.b.&uniq } }
![entry] pub fun main() { let v = V { a: 40, b: 2 }; exit(v[0]); }
"#,
		),
		(
			"E0075",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Index(&self, usize) { type Output = &i32; fun index(&self, i: usize) -> &i32 { if i == 0 { ret self.a.&; } self.b.& } }
impl V: Index(&uniq self, usize) { type Output = &uniq i32; fun index(&uniq self, i: usize) -> &uniq i32 { if i == 0 { ret self.a.&uniq; } self.b.&uniq } }
![entry] pub fun main() { var v = V { a: 40, b: 2 }; let p = v[0].&; v[1] = 3; exit(p.^); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}

/// `x.^` takes `self` only when no impl borrows it.
#[test]
#[cfg(target_os = "linux")]
fn e2e_open_receiver_deref() {
	let env = QwTestEnv::new("open_receiver_deref");
	for (name, code, src) in [
		(
			"deref_rw",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Deref(&self) { type Output = &i32; fun deref(&self) -> &i32 { self.a.& } }
impl V: Deref(&uniq self) { type Output = &uniq i32; fun deref(&uniq self) -> &uniq i32 { self.a.&uniq } }
![entry] pub fun main() { var v = V { a: 1, b: 0 }; v.^ = 41; exit(v.^ + 1); }
"#,
		),
		(
			"deref_three",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Deref(&self) { type Output = &i32; fun deref(&self) -> &i32 { self.a.& } }
impl V: Deref(&uniq self) { type Output = &uniq i32; fun deref(&uniq self) -> &uniq i32 { self.a.&uniq } }
impl V: Deref(self) { type Output = i32; fun deref(self) -> i32 { self.a } }
![entry] pub fun main() { var v = V { a: 1, b: 0 }; v.^ = 21; let x = v.^; exit(x + v.^); }
"#,
		),
		(
			"deref_self_only",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Deref(self) { type Output = i32; fun deref(self) -> i32 { self.a } }
![entry] pub fun main() { let v = V { a: 42, b: 0 }; exit(v.^); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{name}");
	}
	for (code, src) in [
		(
			"E0071",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Deref(self) { type Output = i32; fun deref(self) -> i32 { self.a } }
![entry] pub fun main() { let v = V { a: 42, b: 0 }; let x = v.^; exit(x + v.a); }
"#,
		),
		(
			"E0009",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Deref(&self) { type Output = &i32; fun deref(&self) -> &i32 { self.a.& } }
impl V: Deref(&uniq self) { type Output = &uniq i32; fun deref(&uniq self) -> &uniq i32 { self.a.&uniq } }
![entry] pub fun main() { let v = V { a: 1, b: 0 }; v.^ = 41; exit(v.^); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}

/// `reqs` asks for the impl of one receiver.
#[test]
#[cfg(target_os = "linux")]
fn e2e_open_receiver_reqs() {
	let env = QwTestEnv::new("open_receiver_reqs");
	for (name, code, src) in [
		(
			"reqs_ref",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Add(&self, V) { type Output = i32; fun add(&self, o: V) -> Output { self.a * 100 + o.a } }
generic<T> reqs T: Add(&self, T) -> i32 { fun g(a: &T, b: T) -> i32 { a + b } }
![entry] pub fun main() { let v = V { a: 0, b: 1 }; exit(g::<V>(v.&, V { a: 42, b: 0 })); }
"#,
		),
		(
			"reqs_ref_val",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Add(&self, V) { type Output = i32; fun add(&self, o: V) -> Output { self.a * 100 + o.a } }
generic<T> reqs T: Add(&self, T) -> i32 { fun g(a: T, b: T) -> i32 { a + b } }
![entry] pub fun main() { exit(g::<V>(V { a: 0, b: 1 }, V { a: 42, b: 0 })); }
"#,
		),
		(
			"reqs_through_ref",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Add(&self, V) { type Output = i32; fun add(&self, o: V) -> Output { self.a * 100 + o.a } }
generic<T, R> reqs T: Add(self, R) -> i32 { fun g(a: T, b: R) -> i32 { a + b } }
![entry] pub fun main() { let v = V { a: 0, b: 1 }; exit(g::<&V, V>(v.&, V { a: 42, b: 0 })); }
"#,
		),
		(
			"reqs_both",
			142,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Add(self, V) { type Output = Self; fun add(self, o: V) -> Output { V { a: self.a + o.a, b: self.b + o.b } } }
impl V: Add(&self, V) { type Output = i32; fun add(&self, o: V) -> Output { self.a * 100 + o.a } }
generic<T> reqs T: Add(self, T) -> T + Add(&self, T) -> i32 { fun g(a: T, b: T, c: T, d: T) -> i32 { let x = a.& + b; x } }
![entry] pub fun main() { exit(g::<V>(V { a: 1, b: 1 }, V { a: 42, b: 0 }, V { a: 40, b: 1 }, V { a: 2, b: 2 })); }
"#,
		),
		(
			"reqs_index",
			42,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Index(&self, usize) { type Output = &i32; fun index(&self, i: usize) -> &i32 { if i == 0 { ret self.a.&; } self.b.& } }
impl V: Index(&uniq self, usize) { type Output = &uniq i32; fun index(&uniq self, i: usize) -> &uniq i32 { if i == 0 { ret self.a.&uniq; } self.b.&uniq } }
generic<T> reqs T: Index(&self, usize) -> &i32 { fun g(v: &T) -> i32 { v[0] + v[1] } }
generic<T> reqs T: Index(&uniq self, usize) -> &uniq i32 { fun s(v: &uniq T) { v[1] = 2; } }
![entry] pub fun main() { var v = V { a: 40, b: 0 }; s::<V>(v.&uniq); exit(g::<V>(v.&)); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{name}");
	}
	for (code, src) in [
		(
			"E0016",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Add(self, V) { type Output = Self; fun add(self, o: V) -> Output { V { a: self.a + o.a, b: self.b + o.b } } }
generic<T> reqs T: Add(&self, T) -> T { fun g(a: &T, b: T) -> T { a + b } }
![entry] pub fun main() { exit(g::<V>(V { a: 40, b: 1 }.&, V { a: 2, b: 2 }).a); }
"#,
		),
		(
			"E0016",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Add(&self, V) { type Output = i32; fun add(&self, o: V) -> Output { self.a * 100 + o.a } }
generic<T> reqs T: Add(self, T) -> T { fun g(a: T, b: T) -> T { a + b } }
![entry] pub fun main() { exit(g::<V>(V { a: 40, b: 1 }, V { a: 2, b: 2 }).a); }
"#,
		),
		(
			"E0009",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Index(&self, usize) { type Output = &i32; fun index(&self, i: usize) -> &i32 { if i == 0 { ret self.a.&; } self.b.& } }
impl V: Index(&uniq self, usize) { type Output = &uniq i32; fun index(&uniq self, i: usize) -> &uniq i32 { if i == 0 { ret self.a.&uniq; } self.b.&uniq } }
generic<T> reqs T: Index(&self, usize) -> &i32 { fun g(v: &uniq T) { v[0] = 1; } }
![entry] pub fun main() { exit(1); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}

/// What an impl and a `generic<self>` block cannot be.
#[test]
#[cfg(target_os = "linux")]
fn e2e_open_receiver_rules() {
	let env = QwTestEnv::new("open_receiver_rules");
	for (code, src) in [
		(
			"E0095",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl &V { fun f() {} }
![entry] pub fun main() { exit(1); }
"#,
		),
		(
			"E0095",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl &V: Neg(self) { type Output = i32; fun neg(self) -> i32 { 1 } }
![entry] pub fun main() { exit(1); }
"#,
		),
		(
			"E0095",
			r#"
![C] fun exit(code: i32);
generic<T> { impl &[T] { fun f(self) {} } }
![entry] pub fun main() { exit(1); }
"#,
		),
		(
			"E009a",
			r#"
![C] fun exit(code: i32);
trait L { fun n(self) -> i32; }
generic<T> { impl [T]: L { fun n(self) -> i32 { 1 } } }
![entry] pub fun main() { exit(1); }
"#,
		),
		(
			"E0088",
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct V { a: i32; b: i32; }
impl V: Index(&?uniq self, usize) { type Output = &i32; fun index(&?uniq self, i: usize) -> &?uniq i32 { if i == 0 { ret self.a.&?uniq; } self.b.&?uniq } }
![entry] pub fun main() { exit(1); }
"#,
		),
		(
			"E0096",
			r#"
![C] fun exit(code: i32);
generic<self> { trait Q { fun q(&self); } }
![entry] pub fun main() { exit(1); }
"#,
		),
		(
			"E0097",
			r#"
![C] fun exit(code: i32);
generic<self> { trait Q { fun q(self); fun r(self); } }
![entry] pub fun main() { exit(1); }
"#,
		),
		(
			"E0098",
			r#"
![C] fun exit(code: i32);
generic<self> { struct Q { a: i32; } }
![entry] pub fun main() { exit(1); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}

/// A method of `&uniq dyn Trait` that returns `&uniq` or `&?uniq`.
#[test]
#[cfg(target_os = "linux")]
fn e2e_dyn_uniq_methods_return_places() {
	let env = QwTestEnv::new("dyn_uniq_methods_return_places");
	for (name, code, src) in [
		(
			"dyn",
			42,
			r#"
![C] fun exit(code: i32);
![C] fun ex2(c: i32);
trait S { fun at(&?uniq self) -> &?uniq i32; }
struct V { p: i32; } impl V: S { fun at(&?uniq self) -> &?uniq i32 { self.p.&?uniq } }
fun w(x: &uniq dyn S) { x.at().^ = 42; }
![entry] pub fun main() { var v = V { p: 1 }; w(v.&uniq as &uniq dyn S); exit(v.p); }
"#,
		),
		(
			"dyn_uw",
			42,
			r#"
![C] fun exit(code: i32);
trait S { fun at(&uniq self) -> &uniq i32; }
struct V { p: i32; } impl V: S { fun at(&uniq self) -> &uniq i32 { self.p.&uniq } }
fun w(x: &uniq dyn S) { x.at().^ = 42; }
![entry] pub fun main() { var v = V { p: 1 }; w(v.&uniq as &uniq dyn S); exit(v.p); }
"#,
		),
		(
			"dyn_shared_of_uniq",
			42,
			r#"
![C] fun exit(code: i32);
trait S { fun at(&self) -> &i32; }
struct V { p: i32; } impl V: S { fun at(&self) -> &i32 { self.p.& } }
fun w(x: &uniq dyn S) -> i32 { x.at().^ + x.at().^ }
![entry] pub fun main() { var v = V { p: 21 }; exit(w(v.&uniq as &uniq dyn S)); }
"#,
		),
		(
			"poly_seq",
			42,
			r#"
![C] fun exit(code: i32);
struct V { p: i32; } impl V { fun at(&?uniq self) -> &?uniq i32 { self.p.&?uniq } }
fun w(x: &uniq V) { x.at().^ = 1; x.at().^ = 42; }
![entry] pub fun main() { var v = V { p: 1 }; w(v.&uniq); exit(v.p); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{name}");
	}
	env.check_err(
		r#"
![C] fun exit(code: i32);
struct V { p: i32; } impl V { fun at(&?uniq self) -> &?uniq i32 { self.p.&?uniq } }
fun w(x: &uniq V) { let a = x.at(); let b = x.at(); a.^ = 1; b.^ = 2; }
![entry] pub fun main() { var v = V { p: 1 }; w(v.&uniq); exit(v.p); }
"#,
		"E0075",
	);
}

/// `f().^.&` keeps what `f` borrowed.
#[test]
#[cfg(target_os = "linux")]
fn e2e_borrow_through_returned_reference() {
	let env = QwTestEnv::new("borrow_through_returned_reference");
	let code = env.compile_and_run(
		r#"
![C] fun exit(code: i32);
generic<A> { trait Call { type Out; fun call(self, a: A) -> Out; } }
struct K { k: i32; }
impl K: Call<i32> { type Out = i32; fun call(self, a: i32) -> i32 { self.k + a } }
![entry] pub fun main() { exit(K { k: 40 }.call(2)); }
"#,
	);
	assert_eq!(code, 42);
	for (code, src) in [
		(
			"E0076",
			r#"
![C] fun exit(code: i32);
struct V { a: i32; b: i32; }
impl V { fun at(&self) -> &i32 { self.a.& } fun st(&uniq self) -> &uniq i32 { self.a.&uniq } }
![entry] pub fun main() { var v = V { a: 40, b: 2 }; let p = v.at().^.&; v.a = 3; exit(p.^); }
"#,
		),
		(
			"E0075",
			r#"
![C] fun exit(code: i32);
struct V { a: i32; b: i32; }
impl V { fun at(&self) -> &i32 { self.a.& } fun st(&uniq self) -> &uniq i32 { self.a.&uniq } }
![entry] pub fun main() { var v = V { a: 40, b: 2 }; let p = v.at().^.&; v.st().^ = 3; exit(p.^); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_module_loading_itself_errors() {
	let env = QwTestEnv::new("module_loading_itself");
	env.check_err("mod main;\nfun main() -> i32 { 0 }\n", "E009c");
}


#[test]
fn e2e_index_bounds() {
	let env = QwTestEnv::new("index_bounds");
	for (code, src) in [
		(
			3,
			r#"
![C] fun exit(code: i32);
fun f(a: [i32; 3], i: usize) -> i32 { a[i] }
![entry] pub fun main() { exit(f([1, 2, 3], 2)); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
struct P { a: [i32; 2]; b: i32; }
fun f(p: &P, i: usize) -> i32 { unsafe { p.a[i] } }
![entry] pub fun main() { let p = P { a: [1, 2], b: 3 }; exit(f(p.&, 2)); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
use core::slice::*;
fun f(s: &[i32], i: usize) -> i32 { s[i] }
![entry] pub fun main() { let a = [1, 2, 3]; let s: &[i32] = unsafe { from_raw::<i32>(a[0].& as ^i32, 3) }; exit(f(s, 2)); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	// An index past the end stops the program.
	for src in [
		r#"
![C] fun exit(code: i32);
fun f(a: [i32; 3], i: usize) -> i32 { a[i] }
![entry] pub fun main() { exit(f([1, 2, 3], 3)); }
"#,
		r#"
![C] fun exit(code: i32);
fun f(i: usize) -> i32 { var a = [1, 2, 3]; a[i] = 4; a[0] }
![entry] pub fun main() { exit(f(9)); }
"#,
		r#"
![C] fun exit(code: i32);
fun f(i: usize) -> i32 { var a = [1, 2, 3]; let r = a[i].&uniq; r.^ = 4; a[0] }
![entry] pub fun main() { exit(f(9)); }
"#,
		r#"
![C] fun exit(code: i32);
generic<N: usize> { fun f(a: [i32; N]) -> i32 { a[2] } }
![entry] pub fun main() { exit(f::<2>([1, 2])); }
"#,
		r#"
![C] fun exit(code: i32);
fun f(i: usize) -> i32 { let a = [[1, 2], [3, 4]]; a[1][i] }
![entry] pub fun main() { exit(f(2)); }
"#,
		r#"
![C] fun exit(code: i32);
use core::slice::*;
fun f(s: &[i32], i: usize) -> i32 { s[i] }
![entry] pub fun main() { let a = [1, 2, 3]; let s: &[i32] = unsafe { from_raw::<i32>(a[0].& as ^i32, 3) }; exit(f(s, 3)); }
"#,
	] {
		let code = env.compile_and_status(src).code();
		assert!(code.is_none_or(|code| code < 0), "{src}");
	}
	for (code, src) in [
		(
			"E00a1",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = [1, 2, 3]; exit(a[3]); }
"#,
		),
		(
			"E00a1",
			r#"
![C] fun exit(code: i32);
fun f(r: &[i32; 3]) -> i32 { r[3] }
![entry] pub fun main() { let a = [1, 2, 3]; exit(f(a.&)); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_drops_of_parts() {
	let env = QwTestEnv::new("drops_of_parts");
	for (code, src) in [
		(
			21,
			r#"
![C] fun exit(code: i32);
var N: i32 = 0;
struct D { v: i32; }
impl D: core::ops::Drop { fun drop(self) { N = N * 10 + self.v; } }
struct P { a: D; b: D; }
fun take(d: D) {}
fun f(c: bool) { let p = P { a: D { v: 1 }, b: D { v: 2 } }; if c { take(p.b); } }
![entry] pub fun main() { f(true); exit(N); }
"#,
		),
		(
			12,
			r#"
![C] fun exit(code: i32);
var N: i32 = 0;
struct D { v: i32; }
impl D: core::ops::Drop { fun drop(self) { N = N * 10 + self.v; } }
struct P { a: D; b: D; }
fun take(d: D) {}
fun f(c: bool) { let p = P { a: D { v: 1 }, b: D { v: 2 } }; if c { take(p.b); } }
![entry] pub fun main() { f(false); exit(N); }
"#,
		),
		(
			123,
			r#"
![C] fun exit(code: i32);
var N: i32 = 0;
struct D { v: i32; }
impl D: core::ops::Drop { fun drop(self) { N = N * 10 + self.v; } }
![entry] pub fun main() { { var d = D { v: 1 }; var i = 2; while i < 4 { d = D { v: i }; i += 1; } } exit(N); }
"#,
		),
		(
			21,
			r#"
![C] fun exit(code: i32);
var N: i32 = 0;
struct D { v: i32; }
impl D: core::ops::Drop { fun drop(self) { N = N * 10 + self.v; } }
variant V { A(D, D), B }
fun f(v: V) { match v { A(_x, _) => { }, B => {} } }
![entry] pub fun main() { f(V::A(D { v: 2 }, D { v: 1 })); exit(N); }
"#,
		),
		(
			12,
			r#"
![C] fun exit(code: i32);
var N: i32 = 0;
struct D { v: i32; }
impl D: core::ops::Drop { fun drop(self) { N = N * 10 + self.v; } }
fun mk() -> (D, D) { (D { v: 2 }, D { v: 1 }) }
![entry] pub fun main() { { let (_a, _) = mk(); } exit(N); }
"#,
		),
		(
			1,
			r#"
![C] fun exit(code: i32);
var N: i32 = 0;
struct D { v: i32; }
impl D { fun yes(&self) -> bool { self.v == 1 } }
impl D: core::ops::Drop { fun drop(self) { N += 1; } }
![entry] pub fun main() { if (D { v: 1 }).yes() { exit(N); } exit(9); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
}


#[test]
fn e2e_written_order_and_globals() {
	let env = QwTestEnv::new("order_and_globals");
	for (code, src) in [
		(
			45,
			r#"
![C] fun exit(code: i32);
var L: i32 = 0;
struct S { a: i32; b: i32; }
fun id(x: i32) -> i32 { L = L * 10 + x; x }
![entry] pub fun main() { let s = S { b: id(4), a: id(5) }; if s.a != 5 { exit(1); } exit(L); }
"#,
		),
		(
			1,
			r#"
![C] fun exit(code: i32);
var G: i32 = 1;
fun f(a: i32, b: i32) -> i32 { a }
fun set() -> i32 { G = 5; 0 }
![entry] pub fun main() { exit(f(G, set())); }
"#,
		),
		(
			254,
			r#"
![C] fun exit(code: i32);
enum H: i8 { A = -2 }
![entry] pub fun main() { let h = H::A; exit((h as i32) & 255); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for (code, src) in [
		(
			"E0076",
			r#"
![C] fun exit(code: i32);
struct D { v: i32; }
impl D: core::marker::Copy {}
var G: D = D { v: 1 };
![entry] pub fun main() { let r = G.&uniq; let x = G; r.v = 2; exit(x.v); }
"#,
		),
		(
			"E0016",
			r#"
![C] fun exit(code: i32);
struct S { r: &uniq i32; }
impl S: core::marker::Copy {}
![entry] pub fun main() { exit(0); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_values_of_globals() {
	let env = QwTestEnv::new("values_of_globals");
	for (code, src) in [
		(
			42,
			r#"
![C] fun exit(code: i32);
let A: i32 = 40; let B: i32 = A + 2; let C = B;
![entry] pub fun main() { exit(C); }
"#,
		),
		(
			42,
			r#"
![C] fun exit(code: i32);
let C: i32 = B; let B: i32 = A + 2; let A: i32 = 40;
![entry] pub fun main() { exit(C); }
"#,
		),
		(
			1,
			r#"
![C] fun exit(code: i32);
let A: i32 = -4 + 3; let M: i8 = -128; let W: u8 = 250 + 10;
![entry] pub fun main() { if A == -1 && M == -128 && W == 4 { exit(1); } exit(0); }
"#,
		),
		(
			9,
			r#"
![C] fun exit(code: i32);
struct P { x: i32; y: i32; }
impl P: core::marker::Copy {}
let A: P = P { x: 4, y: 2 + 3 }; let B: P = A; let X: i32 = A.x;
let T: [i32; 3] = [X, B.y, 1]; let E: i32 = T[1];
![entry] pub fun main() { exit(X + E); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
let N: i32 = 3; let B: bool = N > 2 && N < 4; let F: f64 = 1.5 * 2.0; let G: i32 = F as i32; let H: i32 = if B { G + 2 } else { 0 };
![entry] pub fun main() { exit(H); }
"#,
		),
		(
			4,
			r#"
![C] fun exit(code: i32);
let N: usize = 4;
![entry] pub fun main() { let a: [i32; N] = [1, 1, 1, 1]; var s = 0; var i: usize = 0; while i < N { s += a[i]; i += 1; } exit(s); }
"#,
		),
		(
			11,
			r#"
![C] fun exit(code: i32);
struct Cue { at: f32; name: &str; }
let CUES: [Cue; 2] = [Cue { at: 1.0, name: "ab" }, Cue { at: 2.0, name: "cde" }];
let NAMES: [&str; 2] = ["abcd", ""]; let PAIR: (bool, &str) = (true, "wxyz");
![entry] pub fun main() { if CUES[1].name != "cde" || !PAIR.0 { exit(1); } exit((CUES[1].name.len() + NAMES[0].len() + NAMES[1].len() + PAIR.1.len()) as i32); }
"#,
		),
		(
			24,
			r#"
![C] fun exit(code: i32);
let F: u32 = 1 << 4 | 8;
![entry] pub fun main() { exit(F as i32); }
"#,
		),
		(
			253,
			r#"
![C] fun exit(code: i32);
enum E: i8 { A = -4 + 1 }
![entry] pub fun main() { exit((E::A as i32) & 255); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for (code, src) in [
		(
			"E0028",
			r#"
![C] fun exit(code: i32);
let A: i32 = B; let B: i32 = A;
![entry] pub fun main() { exit(A); }
"#,
		),
		(
			"E0028",
			r#"
![C] fun exit(code: i32);
let A: i32 = B + 1; let B: i32 = A * 2;
![entry] pub fun main() { exit(A); }
"#,
		),
		(
			"E009f",
			r#"
![C] fun exit(code: i32);
struct P { x: i32; }
let A: P = P { x: 4 }; let B: P = A;
![entry] pub fun main() { exit(B.x); }
"#,
		),
		(
			"E0029",
			r#"
![C] fun exit(code: i32);
var A: i32 = 4; let B: i32 = A;
![entry] pub fun main() { exit(B); }
"#,
		),
		(
			"E0029",
			r#"
![C] fun exit(code: i32);
fun f() -> i32 { 4 } let B: i32 = f();
![entry] pub fun main() { exit(B); }
"#,
		),
		(
			"E0028",
			r#"
![C] fun exit(code: i32);
let B: i32 = 1 / 0;
![entry] pub fun main() { exit(B); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_number_literals_and_tuple_fields() {
	let env = QwTestEnv::new("number_literals_and_tuple_fields");
	for (code, src) in [
		(
			0,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let g: f64 = 4.9e-10; let h = 1e3; let k = 2E+2_f64; if g > 5e-11 && g < 5e-9 && h == 1000.0 && k == 200.0 { exit(0); } exit(1); }
"#,
		),
		(
			45,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = 0x1e; let b = 0x1e-15; exit(a + b); }
"#,
		),
		(
			6,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = 1_usize; let b = 0x5_usize; exit((a + b) as i32); }
"#,
		),
		(
			25,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { var t = (1, (2, 3)); t.1.0 = 20; t.0 += 1; let r = t.&; exit(r.0 + t.1.0 + t.1.1); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun f(t: &uniq (i32, i32)) { t.1 = 7; }
![entry] pub fun main() { var t = (1, 2); f(t.&uniq); exit(t.1); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = -128_i8; let b: i64 = -9223372036854775808; let c = -2147483648; if a < 0 && b < 0 && c == -2147483647 - 1 { exit(7); } exit(1); }
"#,
		),
		(
			128,
			r#"
![C] fun exit(code: i32);
generic<T> { fun f(x: T) -> i32 { let a: i8 = -128; -(a as i32) } }
![entry] pub fun main() { exit(f::<i32>(1)); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for (code, src) in [
		(
			"E0071",
			r#"
![C] fun exit(code: i32);
struct D { v: i32; }
fun take(d: D) {}
![entry] pub fun main() { let t = (D { v: 1 }, 2); take(t.0); take(t.0); exit(0); }
"#,
		),
		(
			"E0004",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a: i8 = -129; exit(0); }
"#,
		),
		(
			"E0004",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a: i8 = 128; exit(0); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_types_that_refer_to_themselves() {
	let env = QwTestEnv::new("types_that_refer_to_themselves");
	for (code, src) in [
		(
			6,
			r#"
![C] fun exit(code: i32);
struct List { v: i32; next: ^List; }
![entry] pub fun main() { let a = List { v: 1, next: unsafe { 0_u64 as ^List } }; let b = List { v: 5, next: unsafe { a.& as ^List } }; exit(b.v + unsafe { b.next.^.v }); }
"#,
		),
		(
			6,
			r#"
![C] fun exit(code: i32);
use core::option::*;
generic<T> { struct List { v: T; next: ?&List<T>; } }
fun sum(l: &List<i32>) -> i32 { match l.next { Some(n) => l.v + sum(n), None => l.v } }
![entry] pub fun main() { let a = List::<i32> { v: 1, next: Option::<&List<i32>>::None }; let b = List::<i32> { v: 5, next: Option::<&List<i32>>::Some(a.&) }; exit(sum(b.&)); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
generic<T> { struct Node { v: T; next: ^Node; } impl Node<T> { fun f(&self) -> i32 { 3 } } }
![entry] pub fun main() { let a = Node::<i32> { v: 1, next: unsafe { 0_u64 as ^Node<i32> } }; exit(a.f()); }
"#,
		),
		(
			4,
			r#"
![C] fun exit(code: i32);
generic<T> { struct A { x: T; p: ^A<i32>; } }
![entry] pub fun main() { let a = A::<i32> { x: 1, p: unsafe { 0_u64 as ^A<i32> } }; let b = A::<u8> { x: 3, p: unsafe { a.& as ^A<i32> } }; exit(b.x as i32 + unsafe { b.p.^.x }); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
struct A { b: ^B; n: i32; } struct B { a: ^A; m: i32; }
![entry] pub fun main() { let z = unsafe { 0_u64 as ^A }; let b = B { a: z, m: 1 }; let a = A { b: unsafe { b.& as ^B }, n: 2 }; exit(a.n + unsafe { a.b.^.m }); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
generic<T> { struct A { b: ^B<T>; n: T; } struct B { a: ^A<T>; m: T; } }
![entry] pub fun main() { let z = unsafe { 0_u64 as ^A<i32> }; let b = B::<i32> { a: z, m: 1 }; let a = A::<i32> { b: unsafe { b.& as ^B<i32> }, n: 2 }; exit(a.n + unsafe { a.b.^.m }); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
variant E { Num(i32), Add(&E, &E), Neg(&E) }
fun ev(e: &E) -> i32 { match e.^ { Num(n) => n, Add(a, b) => ev(a) + ev(b), Neg(a) => -ev(a) } }
![entry] pub fun main() { let a = E::Num(5); let b = E::Num(2); let c = E::Neg(b.&); let d = E::Add(a.&, c.&); exit(ev(d.&)); }
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
struct T { kids: &[T]; v: i32; }
fun f(t: &T) -> i32 { t.v }
![entry] pub fun main() { exit(0); }
"#,
		),
		(
			12,
			r#"
![C] fun exit(code: i32);
var N: i32 = 0;
struct D { v: i32; next: ^D; }
impl D: core::ops::Drop { fun drop(self) { N = N * 10 + self.v; } }
![entry] pub fun main() { { let z = unsafe { 0_u64 as ^D }; let _b = D { v: 2, next: z }; let _a = D { v: 1, next: z }; } exit(N); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for (code, src) in [
		(
			"cyclic",
			r#"
![C] fun exit(code: i32);
generic<T> { struct A { x: T; y: ^A<A<T>>; } }
![entry] pub fun main() { exit(0); }
"#,
		),
		(
			"cyclic",
			r#"
![C] fun exit(code: i32);
generic<T> { struct A { x: T; y: A<i32>; } }
![entry] pub fun main() { exit(0); }
"#,
		),
		(
			"cyclic",
			r#"
![C] fun exit(code: i32);
generic<T> { struct A { b: B<T>; } struct B { a: [A<T>; 2]; } }
![entry] pub fun main() { exit(0); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_match_lists_and_coverage() {
	let env = QwTestEnv::new("match_lists_and_coverage");
	for (code, src) in [
		(
			23,
			r#"
![C] fun exit(code: i32);
fun f(p: (i32, bool)) -> i32 { match p { (0, true) => 1, (n, false) => n, (_, true) => 20 } }
![entry] pub fun main() { exit(f((0, true)) + f((2, false)) + f((9, true))); }
"#,
		),
		(
			15,
			r#"
![C] fun exit(code: i32);
fun f(a: [i32; 4]) -> i32 { match a { [1, .., x] => x, [.., 2, _] => 5, [a, b, ..] => a + b } }
![entry] pub fun main() { exit(f([1, 0, 0, 3]) + f([0, 0, 2, 9]) + f([3, 4, 0, 0])); }
"#,
		),
		(
			10,
			r#"
![C] fun exit(code: i32);
use core::option::*;
fun f(a: ?i32, b: ?i32) -> i32 { match (a, b) { (Some(x), Some(y)) => x + y, (Some(x), None) => x, (None, Some(y)) => y, (None, None) => 0 } }
![entry] pub fun main() { exit(f(Option::<i32>::Some(1), Option::<i32>::Some(2)) + f(Option::<i32>::Some(3), Option::<i32>::None) + f(Option::<i32>::None, Option::<i32>::Some(4))); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
variant S { Rect(i32, i32, i32), Dot }
fun f(s: S) -> i32 { match s { Rect(1, ..) => 1, Rect(.., z) => z, Dot => 4 } }
![entry] pub fun main() { exit(f(S::Rect(1, 5, 5)) + f(S::Rect(0, 5, 2)) + f(S::Dot)); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
fun f(s: (i32, i32)) -> i32 { match s { (..) => 3 } }
![entry] pub fun main() { exit(f((1, 2))); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
fun f(s: ()) -> i32 { match s { () => 3 } }
![entry] pub fun main() { exit(f(())); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
use core::option::*;
generic<T> { fun f(a: (?T, bool), d: T) -> T { match a { (Some(x), true) => x, (_, _) => d } } }
![entry] pub fun main() { exit(f::<i32>((Option::<i32>::Some(5), true), 0)); }
"#,
		),
		(
			1,
			r#"
![C] fun exit(code: i32);
var N: i32 = 0;
fun hit(v: i32) -> i32 { N = N + 1; v }
![entry] pub fun main() { match (1, 2) { (3, _) => exit(9), (1, 2) => {}, _ => exit(8) }; let r = match hit(1) { 0 => 5, _ => 6 }; exit(N); }
"#,
		),
		(
			21,
			r#"
![C] fun exit(code: i32);
var N: i32 = 0;
struct D { v: i32; }
impl D: core::ops::Drop { fun drop(self) { N = N * 10 + self.v; } }
fun f(p: (D, D)) { match p { (a, _) => { let _x = a; } }; }
![entry] pub fun main() { f((D { v: 2 }, D { v: 1 })); exit(N); }
"#,
		),
		(
			12,
			r#"
![C] fun exit(code: i32);
var N: i32 = 0;
struct D { v: i32; }
impl D: core::ops::Drop { fun drop(self) { N = N * 10 + self.v; } }
fun mk(v: i32) -> D { D { v: v } }
![entry] pub fun main() { let k = 1; match (mk(1), mk(2), k) { (a, _, 5) => { exit(99); }, (_, _, _) => {} }; exit(N); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for (code, src) in [
		(
			"E0058",
			r#"
![C] fun exit(code: i32);
use core::option::*;
fun f(a: ?i32, b: ?i32) -> i32 { match (a, b) { (Some(x), Some(y)) => x + y, (Some(x), None) => x, (None, Some(y)) => y } }
![entry] pub fun main() { exit(0); }
"#,
		),
		(
			"E0058",
			r#"
![C] fun exit(code: i32);
fun f(a: (bool, bool)) -> i32 { match a { (true, _) => 1, (_, true) => 2 } }
![entry] pub fun main() { exit(0); }
"#,
		),
		(
			"E005d",
			r#"
![C] fun exit(code: i32);
fun f(a: (bool, bool)) -> i32 { match a { (true, _, _) => 1, _ => 2 } }
![entry] pub fun main() { exit(0); }
"#,
		),
		(
			"E005e",
			r#"
![C] fun exit(code: i32);
fun f(a: [i32; 4]) -> i32 { match a { [.., 1, ..] => 1, _ => 2 } }
![entry] pub fun main() { exit(0); }
"#,
		),
		(
			"E005e",
			r#"
![C] fun exit(code: i32);
fun f(a: i32) -> i32 { match a { .. => 1 } }
![entry] pub fun main() { exit(0); }
"#,
		),
		(
			"E005e",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = [1, ..]; exit(0); }
"#,
		),
		(
			"E0059",
			r#"
![C] fun exit(code: i32);
variant S { Rect(i32, i32, i32), Dot }
fun f(s: S) -> i32 { match s { Rect(.., 1, 2, 3, 4) => 1, _ => 4 } }
![entry] pub fun main() { exit(0); }
"#,
		),
		(
			"E0071",
			r#"
![C] fun exit(code: i32);
struct D { v: i32; }
![entry] pub fun main() { let p = (D { v: 1 }, 2); match p { (a, _) => {} }; let q = p; exit(0); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_niches_in_bool_fields() {
	let env = QwTestEnv::new("bool_fields_hold_no_niche");
	for (code, src) in [
		(
			4,
			r#"
![C] fun exit(code: i32);
variant T { A(bool, bool), B }
fun f(x: T) -> i32 { match x { A(true, _) => 1, A(false, true) => 2, A(false, false) => 3, B => 4 } }
![entry] pub fun main() { exit(f(T::B)); }
"#,
		),
		(
			4,
			r#"
![C] fun exit(code: i32);
variant T { A(bool, bool), B }
fun f(x: T) -> i32 { match x { A(_, _) => 1, B => 4 } }
![entry] pub fun main() { exit(f(T::B)); }
"#,
		),
		(
			4,
			r#"
![C] fun exit(code: i32);
variant T { A(bool, bool), B }
fun f(x: T) -> i32 { match x { A(true, _) => 1, A(_, _) => 2, B => 4 } }
![entry] pub fun main() { exit(f(T::B)); }
"#,
		),
		(
			4,
			r#"
![C] fun exit(code: i32);
variant T { A(bool, i32), B }
fun f(x: T) -> i32 { match x { A(true, _) => 1, A(_, _) => 2, B => 4 } }
![entry] pub fun main() { exit(f(T::B)); }
"#,
		),
		(
			4,
			r#"
![C] fun exit(code: i32);
variant T { A([bool; 2]), B }
fun f(x: T) -> i32 { match x { A(_) => 1, B => 4 } }
![entry] pub fun main() { exit(f(T::B)); }
"#,
		),
		(
			9,
			r#"
![C] fun exit(code: i32);
use core::option::*;
struct P { a: bool; b: ?bool; }
variant T { A(P), B }
fun f(x: T) -> i32 { match x { A(p) => match p.b { Some(true) => 1, Some(_) => 2, None => 3 }, B => 4 } }
![entry] pub fun main() { exit(f(T::B) + f(T::A(P { a: true, b: Option::<bool>::None })) + f(T::A(P { a: false, b: Option::<bool>::Some(false) }))); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
}


#[test]
fn e2e_visibility() {
	let env = QwTestEnv::new("visibility");
	for (code, src) in [
		(
			6,
			r#"
![C] fun exit(code: i32);
fun one() -> i32 { 1 }
struct P { n: i32; }
impl P { fun get(&self) -> i32 { self.n } }
mod a { mod b { pub fun f() -> i32 { let p = P { n: 2 }; one() + p.get() + up() } use super::up; use super::super::P; use super::super::one; } fun up() -> i32 { 3 } pub fun g() -> i32 { b::f() } }
![entry] pub fun main() { exit(a::g()); }
"#,
		),
		(
			4,
			r#"
![C] fun exit(code: i32);
mod a { mod b { pub fun f() -> i32 { 4 } } pub use b::f; }
![entry] pub fun main() { exit(a::f()); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
mod a { crate fun c() -> i32 { 1 } pub mod b { super fun s() -> i32 { 2 } crate struct K { crate n: i32; } } pub fun t() -> i32 { b::s() } }
![entry] pub fun main() { let k = a::b::K { n: 4 }; exit(a::c() + a::t() + k.n); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
mod a { pub: fun f() -> i32 { 1 } fun g() -> i32 { 1 } pub struct S { pub: a: i32; b: i32; } }
![entry] pub fun main() { let s = a::S { a: 1, b: 0 }; exit(a::f() + a::g() + s.a + s.b); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
mod a { pub struct V { len: i32; } impl V { pub fun len(&self) -> i32 { self.len } } pub fun mk() -> V { V { len: 5 } } }
![entry] pub fun main() { let v = a::mk(); exit(v.len()); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
mod a { pub trait T { fun t(&self) -> i32; } pub struct V { n: i32; } impl V: T { fun t(&self) -> i32 { self.n } } pub fun mk() -> V { V { n: 5 } } }
use a::T;
![entry] pub fun main() { let v = a::mk(); exit(v.t()); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for (code, src) in [
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
mod a { fun f() {} }
![entry] pub fun main() { a::f(); exit(0); }
"#,
		),
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
mod a { pub struct C { n: i32; } pub fun mk() -> C { C { n: 1 } } }
![entry] pub fun main() { let c = a::mk(); exit(c.n); }
"#,
		),
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
mod a { pub struct C { n: i32; } pub fun mk() -> C { C { n: 1 } } }
![entry] pub fun main() { let c = a::mk(); let r = c.&; exit(r.n); }
"#,
		),
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
mod a { pub struct C { n: i32; pub m: i32; } }
![entry] pub fun main() { let c = a::C { n: 1, m: 2 }; exit(0); }
"#,
		),
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
mod a { pub struct C { pub n: i32; } impl C { fun g(&self) -> i32 { self.n } } }
![entry] pub fun main() { let c = a::C { n: 1 }; exit(c.g()); }
"#,
		),
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
mod a { pub struct C { pub n: i32; } impl C { fun g() -> i32 { 1 } } }
![entry] pub fun main() { exit(a::C::g()); }
"#,
		),
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
mod a { generic<T> { pub struct C { pub n: T; } impl C<T> { fun g(&self) -> i32 { 1 } } } }
![entry] pub fun main() { let c = a::C::<i32> { n: 1 }; exit(c.g()); }
"#,
		),
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
mod a { generic<T> { pub struct C { n: T; } pub fun mk(t: T) -> C<T> { C::<T> { n: t } } } }
![entry] pub fun main() { let c = a::mk::<i32>(3); exit(c.n); }
"#,
		),
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
mod a { mod b { pub fun f() {} } }
![entry] pub fun main() { a::b::f(); exit(0); }
"#,
		),
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
mod a { struct C { pub n: i32; } }
fun f(c: a::C) {}
![entry] pub fun main() { exit(0); }
"#,
		),
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
mod a { fun f() {} }
use a::f;
![entry] pub fun main() { exit(0); }
"#,
		),
		(
			"E0006",
			r#"
![C] fun exit(code: i32);
mod a { fun f() {} pub fun g() {} }
use a::*;
![entry] pub fun main() { g(); f(); exit(0); }
"#,
		),
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
mod a { pub fun f() {} }
mod b { use super::a::f; }
![entry] pub fun main() { b::f(); exit(0); }
"#,
		),
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
mod a { pub mod b { super fun s() -> i32 { 2 } } }
![entry] pub fun main() { exit(a::b::s()); }
"#,
		),
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
mod a { pub: fun f() -> i32 { 1 } priv: fun g() -> i32 { 1 } }
![entry] pub fun main() { exit(a::f() + a::g()); }
"#,
		),
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
mod a { pub struct V { n: i32; } impl V { prop p: i32 => { self.n } } pub fun mk() -> V { V { n: 5 } } }
![entry] pub fun main() { let v = a::mk(); exit(v.:p); }
"#,
		),
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
mod a { pub struct V { n: i32; } }
impl a::V { fun f(&self) -> i32 { self.n } }
![entry] pub fun main() { exit(0); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_niches_in_nested_types() {
	let env = QwTestEnv::new("niches_in_nested_types");
	for (code, src) in [
		(
			4,
			r#"
![C] fun exit(code: i32);
use core::option::*;
fun f(x: ??i32) -> i32 { match x { Some(Some(_)) => 1, Some(None) => 2, None => 4 } }
![entry] pub fun main() { exit(f(Option::<?i32>::None)); }
"#,
		),
		(
			6,
			r#"
![C] fun exit(code: i32);
use core::option::*;
fun f(x: ??i32) -> i32 { match x { Some(Some(n)) => n, Some(None) => 2, None => 4 } }
![entry] pub fun main() { exit(f(Option::<?i32>::Some(Option::<i32>::None)) + f(Option::<?i32>::Some(Option::<i32>::Some(4)))); }
"#,
		),
		(
			1,
			r#"
![C] fun exit(code: i32);
use core::option::*;
generic<T> { struct L { n: ?T; } }
fun f(x: L<L<L<()>>>) -> i32 { match x.n { Some(a) => match a.n { Some(b) => match b.n { Some => 1, None => 2 }, None => 3 }, None => 4 } }
![entry] pub fun main() { let a = L::<()> { n: Option::<()>::Some }; let b = L::<L<()>> { n: Option::<L<()>>::Some(a) }; exit(f(L::<L<L<()>>> { n: Option::<L<L<()>>>::Some(b) })); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
use core::option::*;
generic<T> { struct L { n: ?T; } }
fun f(x: L<L<L<()>>>) -> i32 { match x.n { Some(a) => match a.n { Some(b) => match b.n { Some => 1, None => 2 }, None => 3 }, None => 4 } }
![entry] pub fun main() { let b = L::<L<()>> { n: Option::<L<()>>::None }; exit(f(L::<L<L<()>>> { n: Option::<L<L<()>>>::Some(b) })); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
struct P { a: bool; n: i32; b: bool; }
let K: P = P { a: true, n: 2, b: false };
let A: [bool; 3] = [true, false, true];
![entry] pub fun main() { let v = if K.a && !K.b { 2 } else { 0 }; exit(v + K.n + if A[0] && !A[1] && A[2] { 1 } else { 0 }); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
use core::option::*;
![entry] pub fun main() { let a: i32 = 2147483647; let b = match a.checked_add(1) { Some(_) => 9, None => 1 }; exit(b + match 1_i32.checked_add(1) { Some(n) => n, None => 9 }); }
"#,
		),
		(
			1,
			r#"
![C] fun exit(code: i32);
struct P { a: bool; b: bool; }
fun n(p: &uniq P) { p.a = !p.a; p.b = p.a; }
![entry] pub fun main() { let c = 1; var p = P { a: c == 2, b: false }; n(p.&uniq); let q = [p.a, p.b, !p.b]; exit(if q[0] && q[1] && !q[2] { 1 } else { 0 }); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
}


#[test]
fn e2e_private_fields_of_a_dependency() {
	let env = QwTestEnv::new("private_fields_of_a_dependency");
	for (code, src) in [
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
use core::num::NonZero;
generic<T> { fun f(x: &NonZero<T>) { let y = x.value.&; } }
fun g(x: NonZero<i32>) -> i32 { x.value }
![entry] pub fun main() { exit(0); }
"#,
		),
		(
			"E00a2",
			r#"
![C] fun exit(code: i32);
use core::cell::UnsafeCell;
![entry] pub fun main() { let c = UnsafeCell::<i32> { value: 1 }; exit(0); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_associated_types_by_name() {
	let env = QwTestEnv::new("associated_types_by_name");
	for (code, src) in [
		(
			5,
			r#"
![C] fun exit(code: i32);
trait Shape { type Out; fun get(&self) -> Self::Out; }
struct A { n: i32; }
impl A: Shape { type Out = i32; fun get(&self) -> i32 { self.n } }
generic<T> reqs T: Shape { fun g(x: &T) -> T::Out { x.get() } }
![entry] pub fun main() { let a = A { n: 5 }; exit(g::<A>(a.&)); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
trait Shape { type Out; fun put(&self, o: Self::Out) -> i32; }
struct A { n: i32; }
impl A: Shape { type Out = i32; fun put(&self, o: i32) -> i32 { self.n + o } }
generic<T> reqs T: Shape { fun g(x: &T, o: T::Out) -> i32 { x.put(o) } }
![entry] pub fun main() { let a = A { n: 2 }; exit(g::<A>(a.&, 3)); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
trait Shape { type Out; fun get(&self) -> Self::Out; }
struct A { n: i32; }
impl A: Shape { type Out = i32; fun get(&self) -> i32 { self.n } }
generic<T> reqs T: Shape { struct W { v: T::Out; } }
![entry] pub fun main() { let w = W::<A> { v: 5 }; exit(w.v); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
trait Shape { type Out; fun get(&self) -> Self::Out; }
struct A { n: i32; }
impl A: Shape { type Out = i32; fun get(&self) -> i32 { self.n } }
fun f(x: A::Out) -> i32 { x }
![entry] pub fun main() { let y: A::Out = 5; exit(f(y)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
use core::option::*;
trait It { type Item; fun nx(&uniq self) -> ?Self::Item; }
struct C { n: i32; }
impl C: It { type Item = i32; fun nx(&uniq self) -> ?i32 { self.n = self.n + 1; Option::<i32>::Some(self.n) } }
generic<T> reqs T: It { fun first(x: &uniq T, d: T::Item) -> T::Item { match x.nx() { Some(v) => v, None => d } } }
![entry] pub fun main() { var c = C { n: 6 }; exit(first::<C>(c.&uniq, 0)); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
trait P { type Out; fun get(&self) -> Self::Out; }
trait Q: P { fun q(&self) -> i32; }
struct A { n: i32; }
impl A: P { type Out = i32; fun get(&self) -> i32 { self.n } }
impl A: Q { fun q(&self) -> i32 { 1 } }
generic<T> reqs T: Q { fun g(x: &T) -> T::Out { x.get() } }
![entry] pub fun main() { let a = A { n: 5 }; exit(g::<A>(a.&)); }
"#,
		),
		(
			8,
			r#"
![C] fun exit(code: i32);
use core::marker::Copy;
trait P { type Out; fun get(&self) -> Self::Out; }
generic<T> reqs T: Copy { struct B { v: T; } impl B<T>: P { type Out = T; fun get(&self) -> T { self.v } } }
generic<T> reqs T: P { fun g(x: &T) -> T::Out { let r: T::Out = x.get(); r } }
![entry] pub fun main() { let b = B::<u8> { v: 8 }; let r: u8 = g::<B<u8>>(b.&); exit(r as i32); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
trait Shape { type Out; fun get(&self) -> Self::Out; }
struct A { n: i32; }
impl A: Shape { type Out = i32; fun get(&self) -> i32 { self.n } }
generic<T> reqs T: Shape { fun g(x: &T) -> T::Out { x.get() } }
![entry] pub fun main() { let a = A { n: 5 }; exit(g(a.&)); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for (code, src) in [
		(
			"E0007",
			r#"
![C] fun exit(code: i32);
trait Shape { type Out; }
generic<T> reqs T: Shape { fun g(x: &T) -> T::Nope { x.get() } }
![entry] pub fun main() { exit(0); }
"#,
		),
		(
			"E0007",
			r#"
![C] fun exit(code: i32);
generic<T> { fun g(x: &T) -> T::Out { x.get() } }
![entry] pub fun main() { exit(0); }
"#,
		),
		(
			"E00a3",
			r#"
![C] fun exit(code: i32);
trait P { type Out; }
trait Q { type Out; }
generic<T> reqs T: P + Q { fun g(x: &T) -> T::Out { ret 1; } }
![entry] pub fun main() { exit(0); }
"#,
		),
		(
			"E000c",
			r#"
![C] fun exit(code: i32);
trait P { type Out; fun get(&self) -> Self::Out; }
struct A { n: i32; }
impl A: P { type Out = i32; fun get(&self) -> i32 { self.n } }
generic<T> reqs T: P { fun g(x: &T) -> T::Out { 5 } }
![entry] pub fun main() { exit(0); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_references_and_parts_after_a_move() {
	let env = QwTestEnv::new("references_and_parts_after_a_move");
	for (code, src) in [
		(
			3,
			r#"
![C] fun exit(code: i32);
struct P { n: i32; }
![entry] pub fun main() { let a = P { n: 1 }; let b = P { n: 2 }; var r = a.&; let k = r.n.&; r = b.&; exit(k.^ + r.n); }
"#,
		),
		(
			6,
			r#"
![C] fun exit(code: i32);
struct L { v: i32; n: ^L; }
struct M { v: i32; n: &M2; }
struct M2 { v: i32; }
![entry] pub fun main() { let c = M2 { v: 2 }; let b = M { v: 4, n: c.& }; var r = b.&; let q = r.n; r = b.&; exit(q.v + r.v); }
"#,
		),
		(
			21,
			r#"
![C] fun exit(code: i32);
var N: i32 = 0;
struct D { v: i32; }
impl D: core::ops::Drop { fun drop(self) { N = N * 10 + self.v; } }
struct Q { a: D; b: D; }
struct P { q: Q; }
fun t(d: D) {}
![entry] pub fun main() { { let p = P { q: Q { a: D { v: 2 }, b: D { v: 1 } } }; t(p.q.a); t(p.q.b); } exit(N); }
"#,
		),
		(
			2,
			r#"
![C] fun exit(code: i32);
struct D { v: i32; }
struct Q { a: D; b: D; }
fun t(d: D) {}
fun u(q: Q) -> i32 { q.a.v }
![entry] pub fun main() { var q = Q { a: D { v: 9 }, b: D { v: 1 } }; t(q.a); q.a = D { v: 2 }; exit(u(q)); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
}


#[test]
fn e2e_slices_of_arrays() {
	let env = QwTestEnv::new("slices_of_arrays");
	for (code, src) in [
		(
			0,
			r#"
![C] fun exit(code: i32);
fun sum(a: &[i32]) -> i32 { var n = 0; for x in a { n += x.^; } n }
![entry] pub fun main() { let a = [1, 2, 3]; exit(sum(a.&) - 6 + sum([4, 5].&) - 9); }
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
fun whole(a: &[u8; 4]) -> &[u8] { a }
fun early(a: &[u8; 4], b: bool) -> &[u8] { if b { ret a; } a[1..3].& }
![entry] pub fun main() { let a: [u8; 4] = [1, 2, 3, 4]; let s: &[u8] = a.&; exit((whole(a.&).len() + s.len() + early(a.&, false).len() + early(a.&, true).len()) as i32 - 14); }
"#,
		),
		(
			9,
			r#"
![C] fun exit(code: i32);
fun inc(a: &uniq [i32]) { for x in a { x.^ += 1; } }
![entry] pub fun main() { var a = [1, 2, 3]; inc(a.&uniq); let r = a.&uniq; inc(r); exit(a[0] + a[1] + a[2] - 3); }
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() {
	var a = [1, 2, 3, 4, 5];
	let s = a[1..4].&;
	if s.len() != 3 || s[0] != 2 || s[2] != 4 { exit(1); }
	let t = s[1..3].&;
	if t.len() != 2 || t[0] != 3 { exit(2); }
	if a[5..5].&.len() != 0 { exit(3); }
	a[1..3].&uniq[0] = 9;
	if a[1] != 9 { exit(4); }
	let n = 2 as usize;
	exit(a[n..a.len()].&.len() as i32 - 3);
}
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = [1, 2, 3]; if a.len() != 3 { exit(1); } let r = a.&; if r.slice_from(1).len() != 2 { exit(2); } exit(a.slice_from(2)[0] - 3); }
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
use core::marker::Copy;
generic<T> reqs T: Copy { fun first(a: &[T]) -> T { a[0] } }
generic<T; N: usize> reqs T: Copy { fun f2(a: &[T; N]) -> T { first::<T>(a) } }
![entry] pub fun main() { let a = [7, 8]; exit(first::<i32>(a.&) + f2::<i32, 2>(a.&) - 14); }
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
struct S { a: &[i32]; }
![entry] pub fun main() { let a = [7, 8]; let s = S { a: a.& }; var t: &[i32] = a.&; let l = [1, 2, 3]; t = l.&; exit(s.a.len() as i32 + t.len() as i32 - 5); }
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
use core::option::*;
fun f(a: ?&[i32]) -> i32 { match a { Some(a) => a[1], None => 0 } }
![entry] pub fun main() { let a = [7, 8]; exit(f(Option::<&[i32]>::Some(a.&)) - 8); }
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a: [i32; 0] = []; var n = 0; for x in a.& { n += 1; } exit(n); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for src in [
		r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = [1, 2, 3]; let n = 4 as usize; exit(a[1..n].&.len() as i32); }
"#,
		r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = [1, 2, 3]; let n = 2 as usize; exit(a[n..1].&.len() as i32); }
"#,
	] {
		let code = env.compile_and_status(src).code();
		assert!(code.is_none_or(|code| code < 0), "{src}");
	}
	for (code, src) in [
		(
			"E0076",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { var a = [1, 2, 3]; let s: &[i32] = a.&; a[0] = 2; exit(s[0]); }
"#,
		),
		(
			"E0076",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { var a = [1, 2, 3]; let s = a[0..2].&; a[0] = 2; exit(s[0]); }
"#,
		),
		(
			"E0077",
			r#"
![C] fun exit(code: i32);
fun f() -> &[i32] { let a = [1, 2, 3]; a.& }
![entry] pub fun main() { exit(f()[0]); }
"#,
		),
		(
			"E000c",
			r#"
![C] fun exit(code: i32);
fun f(a: &uniq [i32]) {}
![entry] pub fun main() { let a = [1, 2, 3]; f(a.&); exit(0); }
"#,
		),
		(
			"E000c",
			r#"
![C] fun exit(code: i32);
fun f(a: &[u8]) {}
![entry] pub fun main() { let a: [i32; 2] = [1, 2]; f(a.&); exit(0); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_slices_of_places() {
	let env = QwTestEnv::new("slices_of_places");
	for (code, src) in [
		(
			0,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let z = [[1, 2, 3], [3, 4, 5]]; exit(z[1][1..3].&[0] - 4); }
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
fun put(a: &uniq [u8], at: usize, b: u8) { a[at] = b; }
![entry] pub fun main() { var a: [u8; 4] = [0; 4]; put(a.&uniq, 2, 7); put(a[1..4].&uniq, 2, 8); exit(a[2] as i32 + a[3] as i32 - 15); }
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
fun f(s: &str) -> i32 { match s { "one" => 1, "two" => 2, _ => 0 } }
![entry] pub fun main() { exit(f("one") + f("two") * 10 + f("x") - 21); }
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
struct B { d: [i32; 3]; }
impl B { fun all(&self) -> &[i32] { self.d.& } fun part(&self) -> &[i32] { self.d[1..3].& } fun m(&uniq self) -> &uniq [i32] { self.d.&uniq } }
![entry] pub fun main() { var b = B { d: [1, 2, 3] }; b.m()[0] = 5; exit(b.all()[0] + b.part()[1] - 8); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for (code, src) in [
		(
			"E0016",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = [1, 2, 3]; let r = 0..2; let b = a[r].&; exit(0); }
"#,
		),
		(
			"E000c",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = [1, 2, 3]; let b = a["x"]; exit(0); }
"#,
		),
		(
			"E0009",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = [1, 2, 3]; let b = a[0..1].&uniq; exit(0); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_equal_strings_and_slices() {
	let env = QwTestEnv::new("equal_strings_and_slices");
	for (code, src) in [
		(
			0,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() {
	let a = "abc"; let b = "abd";
	if a == b { exit(1); }
	if a != "abc" { exit(2); }
	if "ab" == "abc" { exit(3); }
	if "" != "" { exit(4); }
	exit(0);
}
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = [1, 2, 3, 1, 2]; if a[0..2].& != a[3..5].& { exit(1); } if a[0..2].& == a[1..3].& { exit(2); } exit(0); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
}


#[test]
fn e2e_for_over_references() {
	let env = QwTestEnv::new("for_over_references");
	for (code, src) in [
		(
			0,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() {
	var a = [1, 2, 3]; var n = 0;
	for x in a.& { n += x.^; }
	for x in a.&uniq { x.^ *= 2; }
	for x in a[0..2].& { n += x.^; }
	exit(n - 12);
}
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
struct D { n: &uniq i32; }
impl D: core::ops::Drop { fun drop(self) { self.n.^ += 1; } }
![entry] pub fun main() { var n = 0; var m = 0; { let a = [D { n: n.&uniq }, D { n: m.&uniq }]; for d in a.& { } } exit(n + m - 2); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	env.check_err(
		r#"
![C] fun exit(code: i32);
![entry] pub fun main() { var a = [1, 2, 3]; for x in a.& { a[0] = x.^; } exit(0); }
"#,
		"E0076",
	);
}


#[test]
fn e2e_iterators_and_borrows() {
	let env = QwTestEnv::new("iterators_and_borrows");
	for (code, src) in [
		(
			0,
			r#"
![C] fun exit(code: i32);
use core::option::*;
struct D { n: ^mut i32; }
impl D: core::ops::Drop { fun drop(self) { unsafe { self.n.^ += 1; } } }
struct It { n: ^mut i32; k: i32; }
impl It: core::iter::Iterator { type Item = (D, D); fun next(&uniq self) -> ?(D, D) { self.k += 1; if self.k > 2 { ret Option::<(D, D)>::None; } Option::<(D, D)>::Some(D { n: self.n }, D { n: self.n }) } }
![entry] pub fun main() { var n = 0; let p = unsafe { n.&uniq as ^mut i32 };
	let a = It { n: p, k: 0 }; for _ in a {} if n != 4 { exit(1); }
	let b = It { n: p, k: 0 }; for x in b {} if n != 8 { exit(2); }
	let c = It { n: p, k: 0 }; for (x, _) in c {} if n != 12 { exit(3); }
	let d = It { n: p, k: 0 }; for (x, y) in d { break; } if n != 14 { exit(4); }
	exit(0); }
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = [1.5, 2.5]; var s = 0.0; for x in a.& { s += x.^; } if s != 4.0 { exit(1); } let z = [[1, 2], [3, 4]]; var n = 0; for r in z.& { for x in r { n += x.^; } } exit(n - 10); }
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let z = [[1, 2], [3, 4]]; var n = 0; for r in z.& { let s: &[i32; 2] = r; for x in s { n += x.^; } } exit(n - 10); }
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
use core::option::*;
![entry] pub fun main() { let z = [[1, 2], [3, 4]]; var n = 0; var it = z.&.into_iter(); loop { match it.next() { Some(r) => { for x in r { n += x.^; } }, None => { break; } } } exit(n - 10); }
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
use core::option::*;
![entry] pub fun main() { let z = [1, 2, 3]; var it = z.&.into_iter(); let a = it.next(); let b = it.next(); match a { Some(x) => match b { Some(y) => exit(x.^ + y.^ - 3), None => exit(1) }, None => exit(2) } }
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
use core::option::*; use core::iter::*;
struct It { v: &i32; k: i32; }
impl It: Iterator { type Item = &i32; fun next(&uniq self) -> ?&i32 { self.k += 1; if self.k > 2 { ret Option::<&i32>::None; } Option::<&i32>::Some(self.v.^.&) } }
generic<I> reqs I: Iterator { fun count(it: &uniq I) -> i32 { var n = 0; loop { match it.next() { Some(_) => { n += 1; }, None => { break; } } } n } }
![entry] pub fun main() { let v = 4; var it = It { v: v.&, k: 0 }; exit(count::<It>(it.&uniq) - 2); }
"#,
		),
		(
			0,
			r#"
![C] fun exit(code: i32);
struct N { v: i32; kids: &[N]; }
fun sum(n: &N) -> i32 { var s = n.v; for k in n.kids { s += sum(k); for j in k.kids { s += j.v; } } s }
![entry] pub fun main() { let l = [N { v: 3, kids: [].& }]; let m = [N { v: 2, kids: l.& }]; let r = N { v: 1, kids: m.& }; exit(sum(r.&) - 9); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for (code, src) in [
		(
			"E00a4",
			r#"
![C] fun exit(code: i32);
use core::option::*;
struct It { v: i32; }
impl It: core::iter::Iterator { type Item = &i32; fun next(&uniq self) -> ?&i32 { Option::<&i32>::Some(self.v.&) } }
![entry] pub fun main() { exit(0); }
"#,
		),
		(
			"E00a4",
			r#"
![C] fun exit(code: i32);
use core::option::*;
struct It { p: &uniq i32; }
impl It: core::iter::Iterator { type Item = &uniq i32; fun next(&uniq self) -> ?&uniq i32 { Option::<&uniq i32>::Some(self.p.^.&uniq) } }
![entry] pub fun main() { exit(0); }
"#,
		),
		(
			"E0076",
			r#"
![C] fun exit(code: i32);
use core::option::*;
![entry] pub fun main() { var z = [1, 2, 3]; var it = z.&.into_iter(); let a = it.next(); z[0] = 5; match a { Some(x) => exit(x.^), None => exit(2) } }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_numbers_written_through_references() {
	let env = QwTestEnv::new("numbers_written_through_references");
	for (code, src) in [
		(
			0,
			r#"
![C] fun exit(code: i32);
use core::option::*;
struct It { p: &uniq i32; k: i32; }
impl It { fun next(&uniq self) -> ?&uniq i32 { self.k += 1; if self.k > 3 { ret Option::<&uniq i32>::None; } Option::<&uniq i32>::Some(self.p.^.&uniq) } }
![entry] pub fun main() { var n = 0; var it = It { p: n.&uniq, k: 0 };
	loop { match it.next() { Some(x) => { x.^ += 1; }, None => { break; } } } exit(n - 3); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = [1, 2, 3]; let s: &[i32] = a.&; exit(s.^.&.len() as i32); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
}


#[test]
fn e2e_default_methods() {
	let env = QwTestEnv::new("default_methods");
	for (code, src) in [
		(
			33,
			r#"
![C] fun exit(code: i32);
trait Cat { fun meow(&self) -> i32; fun scratch(&self) -> i32 { self.purr() + 1 } fun purr(&self) -> i32 { self.meow() * 2 } }
struct A { x: i32; }
impl A: Cat { fun meow(&self) -> i32 { self.x } }
struct B { x: i32; }
impl B: Cat { fun meow(&self) -> i32 { self.x } fun purr(&self) -> i32 { 1 } }
![entry] pub fun main() { let a = A { x: 15 }; let b = B { x: 5 }; exit(a.scratch() + b.scratch()); }
"#,
		),
		(
			14,
			r#"
![C] fun exit(code: i32);
trait Cat { fun meow(&self) -> i32; fun twice(&self) -> i32 { self.meow() + self.meow() } }
generic<T> { struct W { v: T; n: i32; } impl W<T>: Cat { fun meow(&self) -> i32 { self.n } } }
![entry] pub fun main() { let a = W::<i64> { v: 1, n: 3 }; let b = W::<bool> { v: true, n: 4 }; exit(a.twice() + b.twice()); }
"#,
		),
		(
			21,
			r#"
![C] fun exit(code: i32);
trait It { type Out; fun next(&self) -> Out; fun again(&self) -> Out { let r: Out = self.next(); r } }
struct A { x: i32; }
impl A: It { type Out = i32; fun next(&self) -> i32 { self.x } }
struct B { x: i64; }
impl B: It { type Out = i64; fun next(&self) -> i64 { self.x } }
![entry] pub fun main() { let a = A { x: 20 }; let b = B { x: 1 }; exit(a.again() + b.again() as i32); }
"#,
		),
		(
			8,
			r#"
![C] fun exit(code: i32);
trait Cat { fun meow(&self) -> i32; fun twice(&self) -> i32 { self.meow() * 2 } }
impl i32: Cat { fun meow(&self) -> i32 { self.^ } }
generic<T> reqs T: Cat { fun f(t: &T) -> i32 { t.twice() } }
![entry] pub fun main() { let x = 4; exit(f::<i32>(x.&)); }
"#,
		),
		(
			8,
			r#"
![C] fun exit(code: i32);
trait Cat { fun twice(&self) -> i32 { self.meow() * 2 } fun meow(&self) -> i32; }
struct A { x: i32; }
impl A: Cat { fun meow(&self) -> i32 { self.x } }
![entry] pub fun main() { let x = A { x: 4 }; let d = x.& as &dyn Cat; exit(d.twice()); }
"#,
		),
		(
			6,
			r#"
![C] fun exit(code: i32);
trait Cat { fun new() -> Self; fun val(&self) -> i32; fun two() -> i32 { let a = Self::new(); let b = Self::new(); a.val() + b.val() } }
struct A { x: i32; }
impl A: Cat { fun new() -> Self { A { x: 3 } } fun val(&self) -> i32 { self.x } }
![entry] pub fun main() { exit(A::two()); }
"#,
		),
		(
			13,
			r#"
![C] fun exit(code: i32);
trait Named { fun id(&self) -> i32; }
trait Cat: Named { fun show(&self) -> i32 { self.id() + 10 } }
struct A { x: i32; }
impl A: Named { fun id(&self) -> i32 { self.x } }
impl A: Cat {}
![entry] pub fun main() { let a = A { x: 3 }; exit(a.show()); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
trait C { fun add(&uniq self, n: i32); fun inc(&uniq self) { self.add(1); self.add(1); } }
struct A { x: i32; }
impl A: C { fun add(&uniq self, n: i32) { self.x += n; } }
![entry] pub fun main() { var a = A { x: 3 }; a.inc(); exit(a.x); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun helper(n: i32) -> i32 { let a = A { x: n }; a.twice() + 1 }
trait T1 { fun v(&self) -> i32; fun twice(&self) -> i32 { self.v() * 2 } fun h(&self) -> i32 { helper(self.v()) } }
struct A { x: i32; }
impl A: T1 { fun v(&self) -> i32 { self.x } }
![entry] pub fun main() { let a = A { x: 3 }; exit(a.h()); }
"#,
		),
		(
			18,
			r#"
![C] fun exit(code: i32);
generic<T> reqs T: T1 { fun g(t: &T) -> i32 { t.twice() + 1 } }
trait T1 { fun v(&self) -> i32; fun twice(&self) -> i32 { self.v() * 2 } fun h(&self) -> i32 { g::<Self>(self) } }
struct A { x: i32; }
impl A: T1 { fun v(&self) -> i32 { self.x } }
impl i32: T1 { fun v(&self) -> i32 { self.^ } fun twice(&self) -> i32 { 10 } }
![entry] pub fun main() { let a = A { x: 3 }; let b = 5; exit(a.h() + b.h()); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for (code, src) in [
		(
			"E0014",
			r#"
![C] fun exit(code: i32);
trait Cat { fun meow(&self) -> i32; fun twice(&self) -> i32 { self.meow() * 2 } }
impl i32: Cat {}
![entry] pub fun main() {}
"#,
		),
		(
			"E000c",
			r#"
![C] fun exit(code: i32);
trait Cat { fun meow(&self) -> i32; fun twice(&self) -> i32 { true } }
![entry] pub fun main() {}
"#,
		),
		(
			"E0012",
			r#"
![C] fun exit(code: i32);
trait Cat { fun meow(&self) -> i32; fun twice(&self) -> i32 { self.x } }
struct A { x: i32; }
impl A: Cat { fun meow(&self) -> i32 { self.x } }
![entry] pub fun main() {}
"#,
		),
		(
			"E0071",
			r#"
![C] fun exit(code: i32);
trait Cat { fun eat(self) -> i32; fun twice(self) -> i32 { self.eat(); self.eat() } }
![entry] pub fun main() {}
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_default_methods_of_generic_traits() {
	let env = QwTestEnv::new("default_methods_of_generic_traits");
	for (code, src) in [
		(
			12,
			r#"
![C] fun exit(code: i32);
generic<T> { trait Conv { fun conv(&self) -> T; fun pick(&self, other: T, first: bool) -> T { if first { self.conv() } else { other } } } }
struct A { x: i32; }
impl A: Conv<i32> { fun conv(&self) -> i32 { self.x } }
generic<U> { struct P { v: U; } }
![entry] pub fun main() { let a = A { x: 5 }; exit(a.pick(100, true) + a.pick(7, false)); }
"#,
		),
		(
			9,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
generic<T> reqs T: Add(self, T) -> T { trait Sum { fun a(&self) -> T; fun b(&self) -> T; fun sum(&self) -> T { self.a() + self.b() } } }
struct A { x: i32; }
impl A: Sum<i32> { fun a(&self) -> i32 { self.x } fun b(&self) -> i32 { 2 } }
![entry] pub fun main() { let a = A { x: 7 }; exit(a.sum()); }
"#,
		),
		(
			24,
			r#"
![C] fun exit(code: i32);
generic<N: usize> { trait Arr { fun get(&self) -> i32; fun times(&self) -> i32 { self.get() * (N as i32) } } }
struct A { x: i32; }
impl A: Arr<8> { fun get(&self) -> i32 { self.x } }
![entry] pub fun main() { let a = A { x: 3 }; exit(a.times()); }
"#,
		),
		(
			60,
			r#"
![C] fun exit(code: i32);
use core::option::*;
generic<T> { trait Src { type E; fun get(&self) -> ?T; fun wrap(&self, e: E) -> E; fun or(&self, d: T) -> T { match self.get() { Some(v) => v, None => d } } fun e2(&self, e: E) -> E { self.wrap(self.wrap(e)) } } }
generic<T> reqs T: core::marker::Copy { struct B { v: T; ok: bool; } impl B<T>: Src<T> { type E = i64; fun get(&self) -> ?T { if self.ok { Option::<T>::Some(self.v) } else { Option::<T>::None } } fun wrap(&self, e: i64) -> i64 { e + 1 } } }
![entry] pub fun main() { let a = B::<i32> { v: 40, ok: true }; let b = B::<u8> { v: 1, ok: false }; exit(a.or(1) + b.or(16) as i32 + b.e2(2) as i32); }
"#,
		),
		(
			4,
			r#"
![C] fun exit(code: i32);
generic<T> { trait Src { type E; fun wrap(&self, e: E) -> E; fun e2(&self, e: E) -> E { self.wrap(self.wrap(e)) } } }
generic<T> { struct B { v: T; } impl B<T>: Src<T> { type E = i64; fun wrap(&self, e: i64) -> i64 { e + 1 } } }
![entry] pub fun main() { let b = B::<u8> { v: 1 }; exit(b.e2(2) as i32); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
}


#[test]
fn e2e_generic_methods_calling_themselves() {
	let env = QwTestEnv::new("generic_methods_calling_themselves");
	let src = r#"
![C] fun exit(code: i32);
generic<T> {
	struct V { x: T; }
	impl V<T> {
		fun m(&self, n: i32) -> i32 { if n == 0 { ret 7; } let o = V::<i32> { x: 1 }; o.m(n - 1) }
	}
}
![entry] pub fun main() { let v = V::<i64> { x: 1 }; exit(v.m(3)); }
"#;
	assert_eq!(env.compile_and_run(src), 7);
	let src = r#"
![C] fun exit(code: i32);
generic<T> { struct V { x: ^T; n: i32; } impl V<T> { fun m(&self) -> i32 { let o = V::<V<T>> { x: unsafe { self as ^V<T> }, n: 0 }; o.m() } } }
![entry] pub fun main() { let x = 1; let v = V::<i32> { x: unsafe { x.& as ^i32 }, n: 1 }; exit(v.m()); }
"#;
	env.check_err(src, "E00a5");
}


#[test]
fn e2e_generic_arguments_before_an_equals_sign() {
	let env = QwTestEnv::new("generic_arguments_before_an_equals_sign");
	let src = r#"
![C] fun exit(code: i32);
generic<T> { struct V { x: T; } }
generic<T; N: usize> { struct A { x: [T; N]; } }
![entry] pub fun main() {
	let a: V<i32>= V::<i32> { x: 5 };
	let b: V<V<i32>>= V::<V<i32>> { x: a };
	let c: A<i32, 2>= A::<i32, 2> { x: [1, 2] };
	let d: V<A<i32, 2>>= V::<A<i32, 2>> { x: c };
	var n = 64;
	n >>= 2;
	if n >= 16 && b.x.x as i64 >= 5 { exit(n + b.x.x + d.x.x[1]); }
}
"#;
	assert_eq!(env.compile_and_run(src), 23);
}


#[test]
fn e2e_else_if() {
	let env = QwTestEnv::new("else_if");
	let src = r#"
![C] fun exit(code: i32);
fun rank(x: i32) -> i32 { if x < 0 { 1 } else if x == 0 { 2 } else if x < 10 { 4 } else { 8 } }
![entry] pub fun main() {
	let ef = rank(-1) + rank(0) + rank(5) + rank(50);
	var seen = 0;
	if ef == 1 { seen = 1; } else if ef == 15 { seen = 2; }
	exit(ef + seen);
}
"#;
	assert_eq!(env.compile_and_run(src), 17);
}

#[test]
fn e2e_c_function_declared_in_two_modules() {
	let env = QwTestEnv::new("c_function_declared_in_two_modules");
	let src = r#"
mod a { ![C] fun abs(x: i32) -> i32; pub fun f() -> i32 { abs(-3) } }
mod b { ![C] fun abs(x: i32) -> i32; pub fun f() -> i32 { abs(-4) } }
![C] fun exit(code: i32);
![entry] pub fun main() { exit(a::f() + b::f()); }
"#;
	assert_eq!(env.compile_and_run(src), 7);
}


#[test]
fn e2e_dyn_supertraits() {
	let env = QwTestEnv::new("dyn_supertraits");
	for (code, src) in [
		(
			7,
			r#"
![C] fun exit(code: i32);
trait T1 { fun g(&self) -> i32; } impl i32: T1 { fun g(&self) -> i32 { self.^ } }
![entry] pub fun main() { let a = 7; exit((a.& as &dyn T1).g()); }
"#,
		),
		(
			50,
			r#"
![C] fun exit(code: i32);
trait A { fun a(&self) -> i32; fun a2(&self) -> i32 { self.a() * 2 } }
trait B { fun b(&uniq self, n: i32); }
trait C: A, B { fun c(&self) -> i32; }
trait D: C { fun d(&self) -> i32; }
struct S { x: i32; pad: i64; }
impl S: A { fun a(&self) -> i32 { self.x } }
impl S: B { fun b(&uniq self, n: i32) { self.x += n; } }
impl S: C { fun c(&self) -> i32 { 10 } }
impl S: D { fun d(&self) -> i32 { 20 } }
fun f(o: &uniq dyn D) -> i32 { o.b(3); o.a() + o.a2() + o.c() + o.d() - 1 }
![entry] pub fun main() { var s = S { x: 4, pad: 1 }; let r = f(s.&uniq as &uniq dyn D); exit(r); }
"#,
		),
		(
			12,
			r#"
![C] fun exit(code: i32);
generic<T> { trait Get { fun get(&self) -> T; } trait Both: Get<T> { fun two(&self) -> T; } }
generic<T> reqs T: core::marker::Copy { struct W { v: T; } impl W<T>: Get<T> { fun get(&self) -> T { self.v } } impl W<T>: Both<T> { fun two(&self) -> T { self.v } } }
fun f(o: &dyn Both<i32>) -> i32 { o.get() + o.two() }
![entry] pub fun main() { let w = W::<i32> { v: 6 }; exit(f(w.& as &dyn Both<i32>)); }
"#,
		),
		(
			9,
			r#"
![C] fun exit(code: i32);
trait It { fun get(&self) -> i32; }
impl u8: It { fun get(&self) -> i32 { 4 } } impl (i32, i32): It { fun get(&self) -> i32 { self.0 + self.1 } }
fun g(d: &dyn It) -> i32 { d.get() }
generic<T> reqs T: It { fun f(t: &T) -> i32 { g(t as &dyn It) } }
![entry] pub fun main() { let a: u8 = 1; let b = (2, 3); exit(f::<u8>(a.&) + f::<(i32, i32)>(b.&)); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for (code, src) in [
		(
			"E0021",
			r#"
![C] fun exit(code: i32);
trait A { fun a(&self) -> i32; } trait B { fun a(&self) -> i32; } trait C: A, B { fun c(&self) -> i32; }
fun f(o: &dyn C) -> i32 { o.a() }
![entry] pub fun main() { }
"#,
		),
		(
			"E0085",
			r#"
![C] fun exit(code: i32);
trait A { fun a() -> i32; } trait C: A { fun c(&self) -> i32; }
fun f(o: &dyn C) -> i32 { o.c() }
![entry] pub fun main() { }
"#,
		),
		(
			"E0085",
			r#"
![C] fun exit(code: i32);
trait A { fun a(&self, o: &Self) -> i32; }
fun f(o: &dyn A) -> i32 { 1 }
![entry] pub fun main() { }
"#,
		),
		(
			"E0017",
			r#"
![C] fun exit(code: i32);
trait It { fun get(&uniq self) -> i32; }
struct A { x: i32; } impl A: It { fun get(&uniq self) -> i32 { self.x += 1; self.x } }
![entry] pub fun main() { let a = A { x: 7 }; let d = a.& as &uniq dyn It; exit(d.get()); }
"#,
		),
		(
			"E0016",
			r#"
![C] fun exit(code: i32);
trait It { fun get(&self) -> i32; }
![entry] pub fun main() { let a = 7; let d = a.& as &dyn It; }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_dyn_associated_types() {
	let env = QwTestEnv::new("dyn_associated_types");
	for (code, src) in [
		(
			7,
			r#"
![C] fun exit(code: i32);
trait It { type Out; fun get(&self) -> Out; }
struct A { x: i32; } impl A: It { type Out = i32; fun get(&self) -> i32 { self.x } }
![entry] pub fun main() { let a = A { x: 7 }; let d = a.& as &dyn It(&self) -> i32; exit(d.get()); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct A { x: i32; } impl A: Add(&self, i32) -> i32 { type Output = i32; fun add(&self, o: i32) -> i32 { self.x + o } }
![entry] pub fun main() { let a = A { x: 6 }; let d = a.& as &dyn Add(&self, i32) -> i32; exit(d.add(1)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct A { x: i32; } impl A: Add(&self, i32) -> i32 { type Output = i32; fun add(&self, o: i32) -> i32 { self.x + o } }
fun f(d: &dyn Add(&self, i32) -> i32) -> i32 { d + 1 }
![entry] pub fun main() { let a = A { x: 6 }; exit(f(a.& as &dyn Add(&self, i32) -> i32)); }
"#,
		),
		(
			6,
			r#"
![C] fun exit(code: i32);
use core::iter::*; use core::option::*;
struct Up { n: i32; }
impl Up: Iterator { type Item = i32; fun next(&uniq self) -> ?i32 { if self.n >= 3 { ret Option::<i32>::None; } self.n += 1; Option::<i32>::Some(self.n) } }
fun sum(it: &uniq dyn Iterator(&uniq self) -> ?i32) -> i32 { var s = 0; loop { match it.next() { Some(v) => { s += v; }, None => { break; } } } s }
![entry] pub fun main() { var u = Up { n: 0 }; exit(sum(u.&uniq as &uniq dyn Iterator(&uniq self) -> ?i32)); }
"#,
		),
		(
			6,
			r#"
![C] fun exit(code: i32);
use core::iter::*; use core::option::*;
struct Up { n: i32; }
impl Up: Iterator { type Item = i32; fun next(&uniq self) -> ?i32 { if self.n >= 3 { ret Option::<i32>::None; } self.n += 1; Option::<i32>::Some(self.n) } }
fun sum(it: &uniq dyn Iterator(&uniq self) -> ?i32) -> i32 { var s = 0; for x in it { s += x; } s }
![entry] pub fun main() { var u = Up { n: 0 }; exit(sum(u.&uniq as &uniq dyn Iterator(&uniq self) -> ?i32)); }
"#,
		),
		(
			6,
			r#"
![C] fun exit(code: i32);
use core::iter::*; use core::option::*;
struct Up { n: i32; }
impl Up: Iterator { type Item = i32; fun next(&uniq self) -> ?i32 { if self.n >= 3 { ret Option::<i32>::None; } self.n += 1; Option::<i32>::Some(self.n) } }
generic<I> reqs I: Iterator(&uniq self) -> ?i32 { fun sum(it: &uniq I) -> i32 { var s = 0; loop { match it.next() { Some(v) => { s += v; }, None => { break; } } } s } }
![entry] pub fun main() { var u = Up { n: 0 }; exit(sum::<Up>(u.&uniq)); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
trait It { type Out; fun get(&self, k: Out) -> Out; }
struct A { x: i32; } impl A: It { type Out = i32; fun get(&self, k: i32) -> i32 { self.x + k } }
![entry] pub fun main() { let a = A { x: 3 }; let d = a.& as &dyn It(&self, i32) -> i32; exit(d.get(2)); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for (code, src) in [
		(
			"E00a6",
			r#"
![C] fun exit(code: i32);
trait It { type Out; fun get(&self) -> Out; }
struct A { x: i32; } impl A: It { type Out = i32; fun get(&self) -> i32 { self.x } }
![entry] pub fun main() { let a = A { x: 7 }; let d = a.& as &dyn It; exit(d.get()); }
"#,
		),
		(
			"E000c",
			r#"
![C] fun exit(code: i32);
trait It { type Out; fun get(&self) -> Out; }
struct A { x: i32; } impl A: It { type Out = i32; fun get(&self) -> i32 { self.x } }
![entry] pub fun main() { let a = A { x: 7 }; let d = a.& as &dyn It(&self) -> i64; }
"#,
		),
		(
			"E000c",
			r#"
![C] fun exit(code: i32);
use core::iter::*; use core::option::*;
generic<I> reqs I: Iterator(&uniq self) -> ?i32 { fun sum(it: &uniq I) -> i32 { 1 } }
![entry] pub fun main() { var u = (0 as i64)..(3 as i64); exit(sum::<core::iter::Range<i64>>(u.&uniq)); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_overlapping_impls() {
	let env = QwTestEnv::new("overlapping_impls");
	for (code, src) in [
		(
			3,
			r#"
![C] fun exit(code: i32);
trait A { fun a(&self) -> i32; } trait B {}
struct S { v: i32; }
generic<T> reqs T: B { impl T: A { fun a(&self) -> i32 { 1 } } }
impl i32: B {}
impl S: A { fun a(&self) -> i32 { 2 } }
![entry] pub fun main() { let s = S { v: 1 }; let i = 1; exit(s.a() + i.a()); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
trait A { fun a(&self) -> i32; }
generic<T> { struct V { v: T; } }
impl V<i64>: A { fun a(&self) -> i32 { 1 } }
impl V<i32>: A { fun a(&self) -> i32 { 2 } }
![entry] pub fun main() { let a = V::<i32> { v: 1 }; let b = V::<i64> { v: 1 }; exit(a.a() + b.a()); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
generic<T> { trait From { fun from(&self) -> T; } }
struct S { v: i32; }
impl S: From<i32> { fun from(&self) -> i32 { 1 } }
impl S: From<i64> { fun from(&self) -> i64 { 2 } }
![entry] pub fun main() { exit(3); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for (code, src) in [
		(
			"E00a7",
			r#"
![C] fun exit(code: i32);
trait A { fun a(&self) -> i32; }
struct S { v: i32; }
generic<T> { impl T: A { fun a(&self) -> i32 { 1 } } }
impl S: A { fun a(&self) -> i32 { 2 } }
![entry] pub fun main() {}
"#,
		),
		(
			"E00a7",
			r#"
![C] fun exit(code: i32);
trait A { fun a(&self) -> i32; } trait B {}
struct S { v: i32; }
generic<T> reqs T: B { impl T: A { fun a(&self) -> i32 { 1 } } }
impl S: B {}
impl S: A { fun a(&self) -> i32 { 2 } }
![entry] pub fun main() {}
"#,
		),
		(
			"E00a7",
			r#"
![C] fun exit(code: i32);
trait A { fun a(&self) -> i32; }
generic<T> { struct V { v: T; } impl V<T>: A { fun a(&self) -> i32 { 1 } } }
impl V<i32>: A { fun a(&self) -> i32 { 2 } }
![entry] pub fun main() {}
"#,
		),
		(
			"E00a7",
			r#"
![C] fun exit(code: i32);
trait A { fun a(&self) -> i32; } trait B {} trait C {}
generic<T> reqs T: B { impl T: A { fun a(&self) -> i32 { 1 } } }
generic<T> reqs T: C { impl T: A { fun a(&self) -> i32 { 1 } } }
![entry] pub fun main() {}
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_for_over_borrowed_iterator() {
	let env = QwTestEnv::new("for_over_borrowed_iterator");
	for (code, src) in [
		(
			6,
			r#"
![C] fun exit(code: i32);
use core::iter::*; use core::option::*;
struct Up { n: i32; }
impl Up: Iterator { type Item = i32; fun next(&uniq self) -> ?i32 { if self.n >= 3 { ret Option::<i32>::None; } self.n += 1; Option::<i32>::Some(self.n) } }
fun sum(it: &uniq Up) -> i32 { var s = 0; for x in it { s += x; } s }
![entry] pub fun main() { var u = Up { n: 0 }; exit(sum(u.&uniq)); }
"#,
		),
		(
			9,
			r#"
![C] fun exit(code: i32);
use core::iter::*; use core::option::*;
struct Up { n: i32; }
impl Up: Iterator { type Item = i32; fun next(&uniq self) -> ?i32 { if self.n >= 5 { ret Option::<i32>::None; } self.n += 1; Option::<i32>::Some(self.n) } }
![entry] pub fun main() { var u = Up { n: 0 }; var s = 0; for x in u.&uniq { if x == 2 { break; } s += x; } for x in u.&uniq { if x == 3 { s += x; } if x == 5 { s += x; } } exit(s); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
}

/// Default methods and method tables of the traits of another crate.
#[test]
#[cfg(target_os = "linux")]
fn e2e_traits_of_another_crate() {
	let env = QwTestEnv::new("traits_of_another_crate");
	let lib = r#"
pub trait Shape { fun area(&self) -> i32; fun twice(&self) -> i32 { half(self.area()) * 4 } }
fun half(n: i32) -> i32 { n / 2 }
pub trait Named: Shape { fun id(&self) -> i32; }
generic<T> { pub trait Get { type Key; fun get(&self, k: Key) -> T; fun either(&self, k: Key, a: bool, d: T) -> T { if a { self.get(k) } else { d } } } }
pub struct Square { pub a: i32; }
impl Square: Shape { fun area(&self) -> i32 { self.a * self.a } }
impl Square: Named { fun id(&self) -> i32 { 1 } }
pub fun show(n: &dyn Named) -> i32 { n.twice() + n.id() }
"#;
	let app = r#"
use lib::*;
![C] fun exit(code: i32);
struct Room { a: i32; }
impl Room: Shape { fun area(&self) -> i32 { self.a } }
impl Room: Named { fun id(&self) -> i32 { 2 } }
impl Room: Get<i64> { type Key = u8; fun get(&self, k: u8) -> i64 { k as i64 } }
![entry] pub fun main() {
	let (r, s) = (Room { a: 4 }, Square { a: 2 });
	if r.twice() != 8 { exit(1); }
	if show(r.& as &dyn Named) != 10 { exit(2); }
	if show(s.& as &dyn Named) != 9 { exit(3); }
	if r.either(7, true, 1) + r.either(7, false, 1) != 8 { exit(4); }
	exit(42);
}
"#;
	assert_eq!(env.run_with_lib(lib, app), 42);
}

/// A generic of a library uses what the library keeps to itself, and items of the same name in two
/// modules stay apart also when a use comes before them.
#[test]
#[cfg(target_os = "linux")]
fn e2e_private_items_behind_generics() {
	let env = QwTestEnv::new("private_items_behind_generics");
	let lib = r#"
fun half(n: i32) -> i32 { n / 2 }
let K: i32 = 5;
var G: i32 = 7;
pub mod m1 { pub fun f() -> i32 { 1 } }
pub mod m2 { pub fun f() -> i32 { 2 } }
fun early() -> i32 { m1::f() + m2::f() }
struct Hid { x: i32; }
impl Hid { fun mk(x: i32) -> Hid { Hid { x: x } } fun get(&self) -> i32 { self.x } }
generic<T> { pub fun g(x: T, n: i32) -> i32 { let h = Hid::mk(1); half(n) + K + h.get() + unsafe { G } } }
"#;
	let app = r#"
use lib::*;
![C] fun exit(code: i32);
![entry] pub fun main() { exit(g::<i32>(1, 8) + m2::f() * 10 + m1::f()); }
"#;
	assert_eq!(env.run_with_lib(lib, app), 38);
}


#[test]
fn e2e_arguments_of_a_generic_function_from_its_call() {
	let env = QwTestEnv::new("arguments_of_a_generic_function_from_its_call");
	for (code, src) in [
		(
			42,
			r#"
![C] fun exit(code: i32);
generic<T> { fun id(x: T) -> T { x } }
![entry] pub fun main() { let n: i64 = 40; let s = id("abc"); exit(id(n) as i32 + id(s).len() as i32 - id(1)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
use core::cmp::*; use core::marker::Copy;
generic<T> reqs T: PartialOrd<T> + Copy { fun max(a: T, b: T) -> T { if a > b { a } else { b } } }
![entry] pub fun main() { let n: u8 = 7; exit(max(5, n) as i32 + max(-1, -3) + (max(0.5, 1.5) as i32)); }
"#,
		),
		(
			6,
			r#"
![C] fun exit(code: i32);
use core::ops::*; use core::marker::Copy;
generic<T> reqs T: Copy { fun last(a: &[T]) -> T { a[a.len() - 1] } }
generic<T; N: usize> { fun len(a: &[T; N]) -> usize { N } }
![entry] pub fun main() { let a = [1, 2, 3]; let b: [u16; 2] = [4, 1]; exit(last(a.&) + len(b.&) as i32 + last(b.&) as i32); }
"#,
		),
		(
			9,
			r#"
![C] fun exit(code: i32);
use core::option::*;
generic<T> { struct B { v: T; } fun get(b: B<T>) -> T { b.v } fun or(o: ?T, d: T) -> T { o.unwrap_or(d) } }
generic<T, U = T> { fun two(x: T) -> usize { core::size_of::<U>() } }
![entry] pub fun main() { let k = 3; exit(get(B::<i32> { v: 1 }) + or(Option::<i32>::Some(4), 2) + two(k) as i32); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
generic<T> { fun set(p: &uniq T, v: T) { p.^ = v; } fun peek(p: &T) -> i32 { 0 } }
![entry] pub fun main() { var x = 1; set(x.&uniq, 5); exit(x + peek(x.&)); }
"#,
		),
		(
			12,
			r#"
![C] fun exit(code: i32);
generic<T> { fun inn(x: T) -> usize { core::size_of::<T>() } }
generic<U> { fun out(u: U) -> usize { inn((u, 1)) + inn::<i32>(1) } }
![entry] pub fun main() { exit(out(2) as i32); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for (code, src) in [
		(
			"E0033",
			r#"
![C] fun exit(code: i32);
generic<T> { fun make(n: i32) -> i32 { n } }
![entry] pub fun main() { exit(make(1)); }
"#,
		),
		(
			"E0016",
			r#"
![C] fun exit(code: i32);
trait A {} generic<T> reqs T: A { fun f(n: T) -> i32 { 1 } }
![entry] pub fun main() { exit(f(1)); }
"#,
		),
		(
			"E000c",
			r#"
![C] fun exit(code: i32);
generic<T> { fun f(a: T, b: T) -> i32 { 1 } }
![entry] pub fun main() { let a: i32 = 1; let b: i64 = 2; exit(f(a, b)); }
"#,
		),
		(
			"E000f",
			r#"
![C] fun exit(code: i32);
generic<T> { fun f(a: T) -> i32 { 1 } }
![entry] pub fun main() { exit(f(1, 2)); }
"#,
		),
		(
			"E0006",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { exit(nope(2)); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_unknown_escapes() {
	let env = QwTestEnv::new("unknown_escapes");
	for (code, src) in [
		(
			"E00a8",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = "a\q"; }
"#,
		),
		(
			"E00a8",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = "\xff"; }
"#,
		),
		(
			"E00a8",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = "\u{d800}"; }
"#,
		),
		(
			"E00a8",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = "\u12"; }
"#,
		),
		(
			"E0024",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = 'ab'; }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_characters_as_numbers() {
	let env = QwTestEnv::new("characters_as_numbers");
	for (code, src) in [
		(
			65,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let c = 'A'; exit(c as i32); }
"#,
		),
		(
			66,
			r#"
![C] fun exit(code: i32);
let K: u32 = 'B' as u32;
![entry] pub fun main() { let b: u8 = 66; let c = b as char; if c != 'B' { exit(1); } if 'é' as u32 != 233 { exit(2); } if '😀' as u8 != 0 { exit(3); } exit(K as i32); }
"#,
		),
		(
			66,
			r#"
![C] fun exit(code: i32);
let C: char = 66 as u8 as char;
![entry] pub fun main() { exit(C as i32); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	let src = r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let b: u32 = 66; let c = b as char; exit(1); }
"#;
	env.check_err(src, "E0017");
}


#[test]
fn e2e_item_used_before_its_module() {
	let env = QwTestEnv::new("item_used_before_its_module");
	for (code, src) in [
		(
			3,
			r#"
![C] fun exit(code: i32);
mod a { pub fun f(x: i32) -> i32 { if x > 0 { ret g(x); } h(x) } fun g(x: i32) -> i32 { x } fun h(x: i32) -> i32 { x } }
mod b { use crate::a::f; pub fun k() -> i32 { f(3) } }
![entry] pub fun main() { exit(b::k()); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
mod b { use crate::a::f; pub fun k() -> i32 { f(3) } }
mod a { pub fun f(x: i32) -> i32 { if x > 0 { ret g(x); } h(x) } fun g(x: i32) -> i32 { x } fun h(x: i32) -> i32 { x } }
![entry] pub fun main() { exit(b::k()); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
mod b { use crate::a::{S, f}; pub fun k() -> i32 { f(3) } mod c { use crate::a::f; pub fun z() -> i32 { f(3) } } }
mod a { use crate::b::k; pub struct S {} pub fun f(x: i32) -> i32 { if x > 0 { ret g(x); } h(x) } fun g(x: i32) -> i32 { x } fun h(x: i32) -> i32 { x } }
![entry] pub fun main() { exit(b::k()); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
use core::option::*;
mod b { use crate::a::f; pub fun k() -> i32 { f(3).unwrap_or(0) } }
mod a { use core::option::*; pub fun f(x: i32) -> ?i32 { if !g(x) { ret Option::<i32>::None; } Option::<i32>::Some(3) } fun g(x: i32) -> bool { true } }
![entry] pub fun main() { exit(b::k()); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
}


#[test]
fn e2e_method_named_as_a_function() {
	let env = QwTestEnv::new("method_named_as_a_function");
	for (code, src) in [
		(
			3,
			r#"
![C] fun exit(code: i32);
struct S { x: i32; }
impl S { pub fun get(&self) -> i32 { get(self) } }
fun get(s: &S) -> i32 { s.x }
![entry] pub fun main() { let s = S { x: 3 }; exit(s.get()); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
struct S { x: i32; }
trait T { fun other(&self) -> i32; fun get(&self) -> i32 { other() } }
impl S: T { fun other(&self) -> i32 { other() } }
fun other() -> i32 { 3 }
![entry] pub fun main() { let s = S { x: 3 }; exit(s.get()); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	let src = r#"
![C] fun exit(code: i32);
struct S { x: i32; }
impl S { pub fun get(&self) -> i32 { other(self) } pub fun other(&self) -> i32 { 1 } }
![entry] pub fun main() { let s = S { x: 3 }; exit(s.get()); }
"#;
	env.check_err(src, "E0006");
}


#[test]
fn e2e_statement_after_a_block() {
	let env = QwTestEnv::new("statement_after_a_block");
	for (code, src) in [
		(
			3,
			r#"
![C] fun exit(code: i32);
fun f() -> (i32, i32) { var i = 0; while i < 2 { i += 1; } (i, 1) }
fun g() -> [i32; 1] { if true { } [0] }
![entry] pub fun main() { let (a, b) = f(); let k = g(); let q = unsafe { 1 } + 2; exit(a + b + k[0]); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
fun f() -> i32 { let a = [5, 6]; ({ a })[0] }
fun f2(a: [i32; 2]) -> i32 { let z = if true { a } else { a }[0]; z }
![entry] pub fun main() { exit(f2([5, 6])); }
"#,
		),
		(
			9,
			r#"
![C] fun exit(code: i32);
fun f(a: i32) -> i32 { (if a > 1 { 4 } else { 3 }) + 5 }
![entry] pub fun main() { exit(f(2)); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	let src = r#"
![C] fun exit(code: i32);
fun f() -> i32 { let a = [5, 6]; { a }[0] }
![entry] pub fun main() { exit(f()); }
"#;
	env.check_err(src, "E00af");
	env.check_err("fun f(a: i32) -> i32 { if a > 1 { 4 } else { 3 } + 5 }", "E00af");

	let src = r#"
![C] fun exit(code: i32);
fun neg(c: bool, x: i32) -> i32 { if c { ret 1; } -x }
fun at(c: bool, x: &i32) -> i32 { while c { } -x.^ }
![entry] pub fun main() { let x = 9; exit(neg(true, 4) + neg(false, -4) + at(false, x.&) + 20); }
"#;
	assert_eq!(env.compile_and_run(src), 16);
}

#[test]
fn e2e_brackets_that_are_not_closed() {
	let env = QwTestEnv::new("brackets_that_are_not_closed");
	for (src, at) in [
		("fun f() {\n\tif true {\n\t\tlet a = 1;\n}\n", "\tif true {\n"),
		("fun f() {\n\tif true {\n\t}\n", "fun f() {\n"),
		("fun f(\n\ta: i32,\n", "fun f(\n"),
	] {
		env.check_err(src, "is never closed");
		env.check_err(src, at);
	}
}


#[test]
fn e2e_index_of_own_type_by_a_range() {
	let env = QwTestEnv::new("index_of_own_type_by_a_range");
	for (code, src) in [
		(
			2,
			r#"
![C] fun exit(code: i32);
use core::ops::*; use core::iter::*;
struct V { a: [i32; 4]; }
impl V: Index(&self, usize) { type Output = &i32; fun index(&self, i: usize) -> &i32 { self.a[i].& } }
impl V: Index(&self, Range<usize>) { type Output = &[i32]; fun index(&self, i: Range<usize>) -> &[i32] { self.a[i].& } }
![entry] pub fun main() { let v = V { a: [1, 2, 3, 4] }; let r = v[1..3].&; exit(r[0] * v[0]); }
"#,
		),
		(
			2,
			r#"
![C] fun exit(code: i32);
use core::ops::*; use core::iter::*;
generic<T> { struct V { a: [T; 4]; }
impl V<T>: Index(&self, usize) { type Output = &T; fun index(&self, i: usize) -> &T { self.a[i].& } }
impl V<T>: Index(&self, Range<usize>) { type Output = &[T]; fun index(&self, i: Range<usize>) -> &[T] { self.a[i].& } } }
![entry] pub fun main() { let v = V::<i32> { a: [1, 2, 3, 4] }; let r = v[1..3].&; exit(r[0] * v[0]); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
}


#[test]
fn e2e_same_method_twice() {
	let env = QwTestEnv::new("same_method_twice");
	let src = r#"
![C] fun exit(code: i32);
struct S { x: i32; }
impl S { pub fun a(&self) -> i32 { 1 } pub fun a(&self) -> i32 { 1 } }
![entry] pub fun main() { }
"#;
	env.check_err(src, "duplicate identifier");
}


#[test]
fn e2e_function_values() {
	let env = QwTestEnv::new("function_values");
	for (code, src) in [
		(
			7,
			r#"
![C] fun exit(code: i32);
fun inc(x: i32) -> i32 { x + 1 }
![entry] pub fun main() { let f = inc; exit(f(6)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun inc(x: i32) -> i32 { x + 1 }
fun ap(f: fun(i32) -> i32, x: i32) -> i32 { f(x) }
![entry] pub fun main() { exit(ap(inc, 6)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun inc(x: i32) -> i32 { x + 1 } fun dec(x: i32) -> i32 { x - 1 }
struct S { f: fun(i32) -> i32; }
![entry] pub fun main() { let s = S { f: inc }; let g = if s.f(1) == 2 { dec } else { inc }; exit(g(8)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun inc(x: i32) -> i32 { x + 1 }
generic<T> { fun ap(f: T, x: i32) -> i32 { x } }
![entry] pub fun main() { let a = [inc, inc]; exit(a[1](6)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun inc(x: i32) -> i32 { x + 1 }
let F: fun(i32) -> i32 = inc;
![entry] pub fun main() { exit(F(6)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun inc(x: i32) -> i32 { x + 1 }
![entry] pub fun main() { let f: &fun(i32) -> i32 = inc.&; exit(f(6)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
struct S { x: i32; }
impl S { pub fun get(&self) -> i32 { self.x } pub fun add(self, y: i32) -> i32 { self.x + y } }
![entry] pub fun main() { let g = S::get; let s = S { x: 3 }; let h: fun(S, i32) -> i32 = S::add; exit(g(s.&) + h(s, 1)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
use core::marker::Copy; generic<T> reqs T: Copy { fun id(x: T) -> T { x } }
![entry] pub fun main() { let g: fun(i32) -> i32 = id::<i32>; exit(g(7)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun a() -> i32 { 3 } fun b() -> i32 { 4 }
let OPS: [fun() -> i32; 2] = [a, b];
![entry] pub fun main() { var s = 0; s = OPS[0]() + OPS[1](); exit(s); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun a() -> i32 { 3 } fun b() -> i32 { 4 }
struct T { f: fun() -> i32; g: fun() -> i32; }
let OPS: T = T { f: a, g: b };
![entry] pub fun main() { exit((OPS.f)() + (OPS.g)()); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun h() -> i32 { 7 }
![entry] pub fun main() { let g = match 1 { 1 => h, _ => h }; exit(g()); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
use core::option::*;
fun h() -> i32 { 7 }
fun run(g: ?fun() -> i32) -> i32 { match g { Some(f) => f(), None => 0 } }
![entry] pub fun main() { let g = Option::<fun() -> i32>::Some(h); if core::size_of::<?fun() -> i32>() != 8 { exit(1); } exit(run(g)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun h(x: i32) { exit(x) }
fun each(f: fun(i32)) { f(7); }
![entry] pub fun main() { each(h); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let f = exit; f(7); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun mk() -> fun(i32) -> i32 { inc } fun inc(x: i32) -> i32 { x + 1 }
![entry] pub fun main() { exit(mk()(6)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun inc(x: i32) -> i32 { x + 1 }
use core::marker::Copy; generic<T> reqs T: Copy { fun tw(x: T, f: fun(T) -> T) -> T { f(f(x)) } }
![entry] pub fun main() { exit(tw(5, inc)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
struct S { f: fun() -> i32; }
fun h() -> i32 { 7 }
![entry] pub fun main() { let s = S { f: h }; exit(s.f()); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun h(x: i32, ?y: ?i32) -> i32 { x + 4 }
![entry] pub fun main() { let f = h; exit(f(3)); }
"#,
		),
		(
			1,
			r#"
![C] fun exit(code: i32);
fun h() -> i32 { 7 } fun k() -> i32 { 7 }
![entry] pub fun main() { let f = h; if unsafe { f as usize } != 0 { exit(1); } exit(0); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for (code, src) in [
		(
			"E000c",
			r#"
![C] fun exit(code: i32);
fun inc(x: i64) -> i32 { 1 }
fun ap(f: fun(i32) -> i32, x: i32) -> i32 { f(x) }
![entry] pub fun main() { exit(ap(inc, 6)); }
"#,
		),
		(
			"E00a9",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let f = core::size_of::<i32>; exit(f() as i32); }
"#,
		),
		(
			"E000c",
			r#"
![C] fun exit(code: i32);
fun st(x: &i32, y: &i32) -> &@y i32 { y }
![entry] pub fun main() { let f: fun(x: &i32, y: &i32) -> &@x i32 = st; exit(f(1.&, 2.&).^); }
"#,
		),
		(
			"E000f",
			r#"
![C] fun exit(code: i32);
fun inc(x: i32) -> i32 { x + 1 }
![entry] pub fun main() { let f = inc; exit(f(1, 2)); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_call_trait() {
	let env = QwTestEnv::new("call_trait");
	for (code, src) in [
		(
			7,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
fun inc(x: i32) -> i32 { x + 1 }
generic<F> reqs F: Call(&self, i32) -> i32 { fun ap(f: F) -> i32 { f(6) } }
![entry] pub fun main() { exit(ap(inc)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
fun add(x: i32, y: i32) -> i32 { x + y }
generic<F> reqs F: Call(self, (i32, i32)) -> i32 { fun ap(f: F) -> i32 { f(3, 4) } }
![entry] pub fun main() { exit(ap(add)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct Add { n: i32; }
impl Add: Call(&self, i32) -> i32 { type Output = i32; fun call(&self, a: i32) -> i32 { self.n + a } }
generic<F> reqs F: Call(self, i32) -> i32 { fun ap(f: F) -> i32 { f(5) } }
![entry] pub fun main() { let a = Add { n: 1 }; let r = a.&; let k = a(0) + r(-1); exit(ap(a) + k); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
struct Acc { n: i32; }
impl Acc: Call(&uniq self, i32) -> i32 { type Output = i32; fun call(&uniq self, a: i32) -> i32 { self.n += a; self.n } }
![entry] pub fun main() { var a = Acc { n: 1 }; a(2); exit(a(4)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
fun f() -> i32 { 7 }
generic<F, R> reqs F: Call(&self, ()) -> R { fun ap(f: F) -> R { f() } }
![entry] pub fun main() { exit(ap::<fun() -> i32, i32>(f)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
fun f(x: i32) -> i32 { x + 1 }
![entry] pub fun main() { let d = f.& as &dyn Call(&self, i32) -> i32; exit(d(6)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
fun f(x: &i32, y: i32) -> i32 { x.^ + y }
generic<F> reqs F: Call(&self, (&i32, i32)) -> i32 { fun ap(f: F) -> i32 { var a = 3; f(a.&uniq, 4) } }
![entry] pub fun main() { exit(ap(f)); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	let src = r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let d = 4; exit(d(6)); }
"#;
	env.check_err(src, "E0016");
}


#[test]
fn e2e_impls_for_function_types_and_parameters() {
	let env = QwTestEnv::new("impls_for_function_types_and_parameters");
	for (code, src) in [
		(
			7,
			r#"
![C] fun exit(code: i32);
generic<self, Args> { pub trait Call { type Output; fun call(self, args: Args) -> Output; } }
generic<A, R> { impl fun(A) -> R: Call(&self, A) -> R { type Output = R; fun call(&self, a: A) -> R { (self.^)(a) } } }
fun inc(x: i32) -> i32 { x + 1 }
generic<F> reqs F: Call(&self, i32) -> i32 { fun ap(f: F) -> i32 { f.call(6) } }
![entry] pub fun main() { exit(ap(inc)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
generic<self, Args> { pub trait Call { type Output; fun call(self, args: Args) -> Output; } }
struct Add { n: i32; }
impl Add: Call(&self, i32) -> i32 { type Output = i32; fun call(&self, a: i32) -> i32 { self.n + a } }
generic<F, A> reqs F: Call(&self, A) { impl F: Call(&uniq self, A) -> F::Output { type Output = F::Output; fun call(&uniq self, a: A) -> F::Output { (self.^.&).call(a) } } }
generic<F> reqs F: Call(&uniq self, i32) -> i32 { fun ap(f: F) -> i32 { var f = f; f.call(6) } }
![entry] pub fun main() { exit(ap(Add { n: 1 })); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
generic<self, Args> { pub trait Call { type Output; fun call(self, args: Args) -> Output; } }
struct Add { n: i32; }
impl Add: Call(&uniq self, i32) -> i32 { type Output = i32; fun call(&uniq self, a: i32) -> i32 { self.n + a } }
generic<F, A> reqs F: Call(&uniq self, A) { impl F: Call(self, A) -> F::Output { type Output = F::Output; fun call(self, a: A) -> F::Output { var f = self; f.&uniq.call(a) } } }
generic<F> reqs F: Call(self, i32) -> i32 { fun ap(f: F) -> i32 { f.call(6) } }
![entry] pub fun main() { exit(ap(Add { n: 1 })); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
generic<self, Args> { pub trait Call { type Output; fun call(self, args: Args) -> Output; } }
struct Add { n: i32; }
impl Add: Call(&self, (i32, i32)) -> i32 { type Output = i32; fun call(&self, a: (i32, i32)) -> i32 { self.n + a.0 + a.1 } }
generic<F, R> reqs F: Call(&self, (i32, i32)) -> R { fun ap(f: F) -> R { f.call((2, 4)) } }
![entry] pub fun main() { exit(ap::<Add, i32>(Add { n: 1 })); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
generic<self, Args> { pub trait Call { type Output; fun call(self, args: Args) -> Output; } }
generic<A, B, R> { impl fun(A, B) -> R: Call(self, (A, B)) -> R { type Output = R; fun call(self, a: (A, B)) -> R { let (x, y) = a; self(x, y) } } }
fun inc(x: i32, y: i32) -> i32 { x + y }
generic<F> reqs F: Call(self, (i32, i32)) -> i32 { fun ap(f: F) -> i32 { f.call((3, 4)) } }
![entry] pub fun main() { exit(ap(inc)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
generic<self, Args> { pub trait Call { type Output; fun call(self, args: Args) -> Output; } }
struct Add { n: i32; }
impl Add: Call(&self, i32) -> i32 { type Output = i32; fun call(&self, a: i32) -> i32 { self.n + a } }
![entry] pub fun main() { let a = Add { n: 1 }; let d = a.& as &dyn Call(&self, i32) -> i32; exit(d.call(6)); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
}


#[test]
fn e2e_arguments_from_requirements() {
	let env = QwTestEnv::new("arguments_from_requirements");
	for (code, src) in [
		(
			7,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
fun f(x: i32) -> i32 { x + 1 }
generic<F, R> reqs F: Call(&self, i32) -> R { fun ap(f: F) -> R { f(6) } }
![entry] pub fun main() { exit(ap(f)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
use core::ops::*;
fun f(x: i32) -> i32 { x + 1 }
generic<F, A, R> reqs F: Call(&self, A) -> R { fun ap(f: F, a: A) -> R { f(a) } }
![entry] pub fun main() { exit(ap(f, 6)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun f(x: i32) -> i32 { x + 1 }
generic<A, R> { fun ap(f: fun(A) -> R, a: A) -> R { f(a) } }
![entry] pub fun main() { exit(ap(f, 6)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun mx(x: i32, y: i32) -> i32 { if x > y { x } else { y } }
fun pick(k: i32) -> fun(i32, i32) -> i32 { if k == 0 { mx } else { add } }
fun add(x: i32, y: i32) -> i32 { x + y }
![entry] pub fun main() { exit(pick(1)(3, 4) + pick(0)(-1, 0)); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
}


#[test]
fn e2e_closures_values() {
	let env = QwTestEnv::new("closures_values");
	for (code, src) in [
		(
			5,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let f = |x: i32| x + 1; exit(f(4)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let f = || 7; exit(f()); }
"#,
		),
		(
			9,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let f = |x: i32, y: i32| -> i32 { let z = x * y; z + 1 }; exit(f(4, 2)); }
"#,
		),
		(
			12,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let n = 5; let f = |x: i32| x + n; exit(f(7)); }
"#,
		),
		(
			6,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { var n = 0; var f = |x: i32| { n += x; }; f(2); f(4); exit(n); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let f = |x: i32| -> i32 { if x > 2 { ret 3; } x }; exit(f(8)); }
"#,
		),
		(
			6,
			r#"
![C] fun exit(code: i32);
fun ap(f: fun(i32) -> i32) -> i32 { f(5) }
![entry] pub fun main() { exit(ap(|x| x + 1)); }
"#,
		),
		(
			9,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let f: fun(i32, i32) -> i32 = |a, b| a * b; exit(f(3, 3)); }
"#,
		),
		(
			10,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let n = 1; let f = |x: i32| { let g = |y: i32| y + n + x; g(2) }; exit(f(7)); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
}

#[test]
fn e2e_closures_captures() {
	let env = QwTestEnv::new("closures_captures");
	for (code, src) in [
		(
			10,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { var n = 1; { var f = |x: i32| { var g = |y: i32| { n += y + x; }; g(2); }; f(7); } exit(n); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let f = |(a, b): (i32, i32), c: i32| a * b + c; exit(f((2, 3), 1)); }
"#,
		),
		(
			15,
			r#"
![C] fun exit(code: i32);
fun ap(f: &dyn core::ops::Call(&self, i32) -> i32) -> i32 { f(5) }
![entry] pub fun main() { let n = 10; let f = |x: i32| x + n; exit(ap(f.& as &dyn core::ops::Call(&self, i32) -> i32)); }
"#,
		),
		(
			9,
			r#"
![C] fun exit(code: i32);
struct A { pub v: i32; }
impl A { fun go(&self) -> i32 { let f = |x: i32| self.v + x; f(4) } }
![entry] pub fun main() { let a = A { v: 5 }; exit(a.go()); }
"#,
		),
		(
			6,
			r#"
![C] fun exit(code: i32);
struct A { pub v: i32; }
![entry] pub fun main() { var a = A { v: 5 }; { var f = || { a.v += 1; }; f(); } exit(a.v); }
"#,
		),
		(
			9,
			r#"
![C] fun exit(code: i32);
fun go(v: &uniq i32) { var f = |x: i32| { v.^ += x; }; f(4); f(4); }
![entry] pub fun main() { var a = 1; go(a.&uniq); exit(a); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let n = 2; let f = |x: i32| match x { 0 => 1, 3 => { n + 3 }, _ => 9 }; exit(f(3)); }
"#,
		),
		(
			10,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let f = |x: i32| { var s = 0; for i in 0..5 { if i > x { break; } s += i; } s }; exit(f(9)); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { exit((|x: i32| x + 1)(2)); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
}

#[test]
fn e2e_closures_borrows() {
	let env = QwTestEnv::new("closures_borrows");
	for (code, src) in [
		(
			4,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let f = |_: i32| 4; exit(f(5)); }
"#,
		),
		(
			6,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let x = 1; let f = |x: i32| x + 1; exit(f(5)); }
"#,
		),
		(
			1,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let n = 3; if (|| n > 2)() { exit(1); } exit(0); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
let F: fun(i32) -> i32 = |x| x + 1;
![entry] pub fun main() { exit(F(4)); }
"#,
		),
		(
			12,
			r#"
![C] fun exit(code: i32);
struct P { pub a: i32; pub b: i32; }
![entry] pub fun main() { var p = P { a: 3, b: 4 }; { var f = |x: i32| { p.a = x; p.b += x; }; f(4); } exit(p.a + p.b); }
"#,
		),
		(
			6,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let a = [1, 2, 3]; let f = |i: usize| a[i]; exit(f(0) + f(1) + f(2)); }
"#,
		),
		(
			9,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { var a = [1, 2, 3]; { var f = |i: usize| { a[i] = 4; }; f(0); f(1); } exit(a[0] + a[1] + a[2] - 2); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
struct S { pub a: i32; } impl S { fun get(&self) -> i32 { self.a } fun set(&uniq self, v: i32) { self.a = v; } }
![entry] pub fun main() { var s = S { a: 1 }; { var f = |v: i32| s.set(v); f(5); } let g = || s.get(); exit(g()); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun put(a: &uniq [i32]) { var f = |i: usize, v: i32| { a[i] = v; }; f(0, 3); f(1, 4); }
![entry] pub fun main() { var a = [0, 0]; put(a.&uniq); exit(a[0] + a[1]); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
}

#[test]
fn e2e_closures_refused() {
	let env = QwTestEnv::new("closures_refused");
	for (code, src) in [
		(
			"E0009",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { var n = 0; let f = |x: i32| { n += x; }; f(2); exit(n); }
"#,
		),
		(
			"E0076",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { var n = 1; let f = || n; n = 5; exit(f()); }
"#,
		),
		(
			"E00ab",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let f = |x: i32| { if x > 2 { ret 3; } x }; exit(f(8)); }
"#,
		),
		(
			"E00aa",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let f = |x| x; exit(f(8)); }
"#,
		),
		(
			"E00ac",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let n = 2; let f: fun(i32) -> i32 = |a| a * n; exit(f(3)); }
"#,
		),
		(
			"E0027",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { loop { let f = || { break; }; f(); } exit(1); }
"#,
		),
		(
			"E0075",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { var n = 0; var f = || { n += 1; }; var g = || { n += 1; }; f(); g(); exit(n); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_closures_as_arguments() {
	let env = QwTestEnv::new("closures_as_arguments");
	for (code, src) in [
		(
			11,
			r#"
![C] fun exit(code: i32);
generic<F> reqs F: core::ops::Call(&self, i32) -> i32 { fun apply(f: F, x: i32) -> i32 { f(x) } }
![entry] pub fun main() { let n = 1; exit(apply(|x| x + n, 10)); }
"#,
		),
		(
			20,
			r#"
![C] fun exit(code: i32);
generic<T, U, F> reqs F: core::ops::Call(&self, T) -> U { fun map(x: T, f: F) -> U { f(x) } }
![entry] pub fun main() { let b = map(10_u8, |x| x as i32 * 2); exit(b); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
generic<T, F> reqs F: core::ops::Call(&self, (T, T)) -> T { fun red(a: T, b: T, f: F) -> T { f(a, b) } }
![entry] pub fun main() { exit(red(3, 4, |a, b| a + b)); }
"#,
		),
		(
			8,
			r#"
![C] fun exit(code: i32);
generic<F> reqs F: core::ops::Call(&uniq self, i32) -> () { fun each(f: F) { var f = f; f(3); f(5); } }
![entry] pub fun main() { var n = 0; each(|x| { n += x; }); exit(n); }
"#,
		),
		(
			8,
			r#"
![C] fun exit(code: i32);
generic<F> reqs F: core::ops::Call(&self, i32) -> i32 { fun ap(f: F) -> i32 { f(3) } }
![entry] pub fun main() { let n = 1; let f = |x: i32| x + n; exit(ap(f) + ap(f)); }
"#,
		),
		(
			4,
			r#"
![C] fun exit(code: i32);
generic<T, F> reqs F: core::ops::Call(&self, T) -> T { fun it(n: i32, x: T, f: F) -> T { var a = x; for i in 0..n { a = f(a); } a } }
![entry] pub fun main() { exit(it(2, 1, |x| x * 2)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
generic<F> { struct H { pub f: F; } fun mk(f: F) -> H<F> { H::<F> { f: f } } }
generic<F> reqs F: core::ops::Call(&self, i32) -> i32 { fun go(h: H<F>) -> i32 { (h.f)(3) } }
![entry] pub fun main() { let n = 4; exit(go(mk(|x: i32| x + n))); }
"#,
		),
		(
			6,
			r#"
![C] fun exit(code: i32);
generic<F> reqs F: core::ops::Call(&self, &i32) -> i32 { fun ap(f: F) -> i32 { let v = 5; f(v.&) } }
![entry] pub fun main() { exit(ap(|x| x.^ + 1)); }
"#,
		),
		(
			6,
			r#"
![C] fun exit(code: i32);
generic<T, U, F> reqs F: core::ops::Call(self, T) -> U { fun omap(o: ?T, f: F) -> ?U { match o { core::option::Option::Some(v) => core::option::Option::<U>::Some(f(v)), _ => core::option::Option::<U>::None } } }
![entry] pub fun main() { let n = 1; let r = omap(core::option::Option::<i32>::Some(5), |x| x + n); match r { core::option::Option::Some(v) => exit(v), _ => exit(0) } }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
generic<F, A, R> reqs F: core::ops::Call(&self, A) -> R { fun ap(a: A, f: F) -> R { f(a) } }
![entry] pub fun main() { exit(ap((3, 4), |a, b| a + b)); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
generic<F, A, R> reqs F: core::ops::Call(&self, A) -> R { fun ap(a: A, f: F) -> R { f(a) } }
![entry] pub fun main() { exit(ap((3, 4), |t| t.0 + t.1)); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
generic<F> reqs F: core::ops::Call(&self, i32) -> i32 { fun ap(n: i32, ?f: ?F) -> i32 { match f { core::option::Option::Some(f) => f(n), _ => 0 } } }
![entry] pub fun main() { exit(ap(4, f: |x| x + 1)); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for (code, src) in [
		(
			"E000c",
			r#"
![C] fun exit(code: i32);
generic<F> reqs F: core::ops::Call(&self, i32) -> i32 { fun ap(f: F) -> i32 { f(3) } }
![entry] pub fun main() { exit(ap(|x| true)); }
"#,
		),
		(
			"E000f",
			r#"
![C] fun exit(code: i32);
generic<F> reqs F: core::ops::Call(&self, i32) -> i32 { fun ap(f: F) -> i32 { f(3) } }
![entry] pub fun main() { exit(ap(|x, y| x)); }
"#,
		),
		(
			"E000f",
			r#"
![C] fun exit(code: i32);
generic<F> reqs F: core::ops::Call(&self, i32) -> i32 { fun ap(f: F) -> i32 { f(3) } }
![entry] pub fun main() { exit(ap(|| 1)); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}


#[test]
fn e2e_closures_in_generics() {
	let env = QwTestEnv::new("closures_in_generics");
	for (code, src) in [
		(
			13,
			r#"
![C] fun exit(code: i32);
generic<T> reqs T: core::ops::Add(self, T) -> T + core::marker::Copy { fun tw(x: T, y: T) -> T { let f = |a: T| a + y; f(x) } }
![entry] pub fun main() { let a = tw(3_u8, 4_u8); exit(tw(2, 4) + a as i32); }
"#,
		),
		(
			4,
			r#"
![C] fun exit(code: i32);
generic<T> { fun id(x: T) -> T { let f: fun(T) -> T = |a| a; f(x) } }
![entry] pub fun main() { exit(id(4)); }
"#,
		),
		(
			14,
			r#"
![C] fun exit(code: i32);
generic<T> reqs T: core::marker::Copy + core::ops::Add(self, T) -> T { struct Bx { pub v: T; } impl Bx<T> { fun twice(&self) -> T { let f = |x: T| self.v + x; f(self.v) } } }
![entry] pub fun main() { let b = Bx::<i32> { v: 7 }; exit(b.twice()); }
"#,
		),
		(
			6,
			r#"
![C] fun exit(code: i32);
generic<T> reqs T: core::marker::Copy + core::ops::Add(self, T) -> T { fun acc(a: T, b: T) -> T { var s = a; { var f = |x: T| { s = s + x; }; f(b); f(b); } s } }
![entry] pub fun main() { exit(acc(2, 2)); }
"#,
		),
		(
			12,
			r#"
![C] fun exit(code: i32);
generic<F> reqs F: core::ops::Call(&self, i32) -> i32 { fun ap(f: F) -> i32 { f(5) } }
generic<F> reqs F: core::ops::Call(&self, i32) -> i32 { fun ap2(f: F) -> i32 { ap(|x| f(x) + 1) } }
![entry] pub fun main() { let n = 6; exit(ap2(|x| x + n)); }
"#,
		),
		(
			8,
			r#"
![C] fun exit(code: i32);
trait Tr { fun v(&self) -> i32; fun w(&self) -> i32 { let f = |x: i32| x + self.v(); f(3) } }
struct A { pub a: i32; } impl A: Tr { fun v(&self) -> i32 { self.a } }
![entry] pub fun main() { let a = A { a: 5 }; exit(a.w()); }
"#,
		),
		(
			8,
			r#"
![C] fun exit(code: i32);
generic<T> reqs T: core::marker::Copy { trait Tr { fun v(&self) -> T; fun w(&self, k: T) -> T { let f = |x: T| k; f(k) } } }
struct A { pub a: i32; } impl A: Tr<i32> { fun v(&self) -> i32 { self.a } }
![entry] pub fun main() { let a = A { a: 5 }; exit(a.w(8)); }
"#,
		),
		(
			9,
			r#"
![C] fun exit(code: i32);
generic<F> reqs F: core::ops::Call(&self, i32) -> i32 { fun ap(f: F) -> i32 { f(3) } }
generic<T> reqs T: core::marker::Copy { fun g(x: T, f: fun(T) -> i32) -> i32 { ap(|n| f(x) + n) } }
![entry] pub fun main() { exit(g(5_u8, |v| v as i32 + 1)); }
"#,
		),
		(
			8,
			r#"
![C] fun exit(code: i32);
generic<T> { fun k(x: T) -> i32 { let f = || 4; f() + f() } }
![entry] pub fun main() { exit(k(5_u8)); }
"#,
		),
		(
			11,
			r#"
![C] fun exit(code: i32);
var N: i32 = 0;
struct D { pub v: i32; } impl D: core::ops::Drop { fun drop(self) { unsafe { N += self.v; } } }
generic<T> { fun hold(x: T) { let f = move || { let r = x.&; 1 }; f(); f(); } }
![entry] pub fun main() { hold(D { v: 11 }); exit(unsafe { N }); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	let src = r#"
![C] fun exit(code: i32);
generic<T> reqs T: core::marker::Copy { trait Tr { fun v(&self) -> T; fun w(&self, k: T) -> T { let f = |x: T| self.v(); f(k) } } }
struct A { pub a: i32; } impl A: Tr<i32> { fun v(&self) -> i32 { self.a } }
![entry] pub fun main() { let a = A { a: 5 }; exit(a.w(8)); }
"#;
	env.check_err(src, "E00ad");
}


#[test]
fn e2e_what_closures_own() {
	let env = QwTestEnv::new("what_closures_own");
	for (code, src) in [
		(
			13,
			r#"
![C] fun exit(code: i32);
var N: i32 = 0;
struct D { pub v: i32; } impl D: core::ops::Drop { fun drop(self) { unsafe { N += self.v; } } }
fun take(d: D) -> i32 { d.v }
![entry] pub fun main() { let d = D { v: 5 }; let r = { let f = || take(d); f() + 3 }; exit(unsafe { N } + r); }
"#,
		),
		(
			5,
			r#"
![C] fun exit(code: i32);
var N: i32 = 0;
struct D { pub v: i32; } impl D: core::ops::Drop { fun drop(self) { unsafe { N += self.v; } } }
fun take(d: D) -> i32 { d.v }
![entry] pub fun main() { { let d = D { v: 5 }; let f = || take(d); } exit(unsafe { N }); }
"#,
		),
		(
			9,
			r#"
![C] fun exit(code: i32);
generic<F> reqs F: core::ops::Call(&uniq self, ()) -> i32 { fun twice(f: F) -> i32 { var f = f; f(); f() } }
![entry] pub fun main() { var n = 5; let r = twice(move || { n += 2; n }); exit(r); }
"#,
		),
		(
			14,
			r#"
![C] fun exit(code: i32);
generic<F> reqs F: core::ops::Call(&uniq self, ()) -> i32 { fun twice(f: F) -> i32 { var f = f; f(); f() } }
![entry] pub fun main() { var n = 5; let r = twice(move || { n += 2; n }); exit(r + n); }
"#,
		),
		(
			10,
			r#"
![C] fun exit(code: i32);
struct D { pub v: i32; }
![entry] pub fun main() { let d = D { v: 5 }; let f = move || d.v; exit(f() + f()); }
"#,
		),
		(
			4,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let f = { var k = 3; k += 1; move || k }; exit(f()); }
"#,
		),
		(
			7,
			r#"
![C] fun exit(code: i32);
fun go(v: &uniq i32) { var f = move |x: i32| { v.^ += x; }; f(3); f(3); }
![entry] pub fun main() { var a = 1; go(a.&uniq); exit(a); }
"#,
		),
		(
			3,
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let f = move || 3; exit(f()); }
"#,
		),
	] {
		assert_eq!(env.compile_and_run(src), code, "{src}");
	}
	for (code, src) in [
		(
			"E0071",
			r#"
![C] fun exit(code: i32);
struct D { pub v: i32; }
fun take(d: D) -> i32 { d.v }
![entry] pub fun main() { let d = D { v: 5 }; let f = || take(d); f(); exit(f()); }
"#,
		),
		(
			"E0071",
			r#"
![C] fun exit(code: i32);
struct D { pub v: i32; }
fun take(d: D) -> i32 { d.v }
![entry] pub fun main() { let d = D { v: 5 }; let f = || take(d); exit(f() + d.v); }
"#,
		),
		(
			"E0016",
			r#"
![C] fun exit(code: i32);
struct D { pub v: i32; }
fun take(d: D) -> i32 { d.v }
generic<F> reqs F: core::ops::Call(&self, ()) -> i32 { fun ap(f: F) -> i32 { f() } }
![entry] pub fun main() { let d = D { v: 5 }; exit(ap(|| take(d))); }
"#,
		),
		(
			"E007e",
			r#"
![C] fun exit(code: i32);
struct R { pub r: &i32; }
![entry] pub fun main() { let v = 0; var f = || 1; let g = { let k = 3; let r = k.&; || r.^ }; exit(g()); }
"#,
		),
		(
			"E0071",
			r#"
![C] fun exit(code: i32);
struct D { pub v: i32; }
![entry] pub fun main() { let d = D { v: 5 }; let f = move || d.v; exit(f() + d.v); }
"#,
		),
		(
			"E007e",
			r#"
![C] fun exit(code: i32);
![entry] pub fun main() { let f = { var k = 3; k += 1; || k }; exit(f()); }
"#,
		),
	] {
		env.check_err(src, code);
	}
}

#[test]
#[cfg(target_os = "linux")]
fn e2e_closures_cross_crate() {
	let env = QwTestEnv::new("closures_cross_crate");
	let lib = r#"
use core::ops::*;
use core::marker::Copy;
generic<T, F> reqs T: Copy, F: Call(&self, T) -> T {
	pub fun twice(x: T, f: F) -> T { let g = |y: T| f(f(y)); g(x) }
}
generic<T> reqs T: Copy + Add(self, T) -> T {
	pub struct Acc { pub sum: T; }
	impl Acc<T> { pub fun put(&uniq self, x: T) { var add = |y: T| { self.sum = self.sum + y; }; add(x); add(x); } }
	pub fun double(x: T) -> T { let f: fun(T) -> T = |y| y + y; f(x) }
}
pub fun seven() -> i32 { let n = 3; let f = |x: i32| x + n; f(4) }
"#;
	let app = r#"
use lib::*;
![C] fun exit(code: i32);
![entry] pub fun main() {
	let n = 2;
	var a = Acc::<i32> { sum: 1 };
	a.put(3);
	if a.sum != 7 { exit(1); }
	if twice(1, |x| x * 10 + n) != 122 { exit(2); }
	if double(4_u8) != 8 { exit(3); }
	if seven() != 7 { exit(4); }
	exit(42);
}
"#;
	assert_eq!(env.run_with_lib(lib, app), 42);
}


#[test]
fn e2e_type_arguments_from_the_expected_type() {
	let env = QwTestEnv::new("type_arguments_from_the_expected_type");
	let src = r#"
![C] fun exit(code: i32);
generic<T> {
	struct Pair { a: T; b: T; }
	impl Pair<T> {
		fun new(a: T, b: T) -> Pair<T> { Pair { a: a, b: b } }
		fun nil() -> ?Pair<T> { None }
	}
	variant Tree { Leaf, Node(T, i32) }
	fun id(x: T) -> T { x }
}
struct Slot { of: ?i64; }

fun find(items: &[i32], wanted: i32) -> ?usize {
	for i in 0_usize..items.len() {
		if items[i] == wanted { ret i; }
	}
	None
}
fun pick(n: i32) -> ?i64 { match n { 0 => None, 1 => 7, 2 => (), _ => Some(3) } }
fun check(c: bool) -> <i32 ! u8> { if c { ret Ok(3); } Err(1) }
fun or(x: ?i64, by: i64) -> i64 { x.unwrap_or(by) }
fun flat(c: bool, x: ?i64) -> ?i64 { if c { x } }

![entry] pub fun main() {
	let p = Pair { a: 3_u8, b: 4 };
	let q: Pair<u8> = p;
	let r: Pair<i64> = Pair::new(1, 2);
	let n: ?Pair<i64> = Pair::nil();
	let t: Tree<i64> = Tree::Node(3, 4);
	let u = Tree::Node(1_u16, 2);
	let v: Tree<u16> = u;
	let f: fun(i32) -> i32 = id;
	var s = Slot { of: 5 };
	let a = or(s.of, 0);
	s.of = None;
	let b = or(s.of, 1);
	s.of = 9;
	let list: [?i64; 3] = [None, 2, Some(3)];
	var sum = q.a as i64 + r.b + a + b + or(s.of, 0) + or(list[1], 0) + or(list[2], 0);
	if n.is_none() { sum += 1; }
	sum += match t { Leaf => 0, Node(x, _) => x };
	sum += or(pick(0), 1) + or(pick(1), 0) + or(pick(2), 1) + or(pick(3), 0);
	sum += or(flat(true, 1), 0) + or(flat(false, 1), 2) + or(4, 0);
	sum += find([1, 2, 3].&, 3).unwrap_or(9) as i64 + f(1) as i64;
	sum += check(true).unwrap_or(0) as i64 + check(false).unwrap_or(2) as i64;
	exit(sum as i32);
}
"#;
	assert_eq!(env.compile_and_run(src), 56);

	for (src, code) in [
		("fun f() { let a = None; }", "E0033"),
		("fun f() { let a = Some; }", "E0033"),
		("fun f() -> ?i32 { true }", "E000c"),
		("fun f() -> ?i32 { }", "E000c"),
		("fun f() -> <i32 ! u8> { 5 }", "E000c"),
		("generic<T> { struct B { v: i32; } } fun f() { let b = B { v: 3 }; }", "cannot use generic"),
	] {
		env.check_err(src, code);
	}
}

/// A branch without a value still runs when the other one has one.
#[test]
fn e2e_branch_without_a_value_runs() {
	let env = QwTestEnv::new("branch_without_a_value_runs");
	let src = r#"
![C] fun exit(code: i32);
fun note(n: &uniq i32) { n.^ += 1; }
fun f(c: bool, n: &uniq i32) -> ?i32 { if c { 5 } else { note(n); } }
![entry] pub fun main() {
	var n = 0;
	let a = f(false, n.&uniq);
	let b = if a.is_some() { 5 } else { note(n.&uniq); };
	let c = match n { 2 => { note(n.&uniq); }, _ => 9 };
	exit(n * 10 + b.unwrap_or(1) + c.unwrap_or(2));
}
"#;
	assert_eq!(env.compile_and_run(src), 33);
}

#[test]
fn e2e_use_of_the_cases_of_a_type() {
	let env = QwTestEnv::new("use_of_the_cases_of_a_type");
	let src = r#"
![C] fun exit(code: i32);
mod shapes {
	pub enum Color { Red = 1, Green = 4 }
	generic<T> { pub variant List { Nil, One(T) } }
	pub flags Side { Left, Right }
}
mod user {
	use super::shapes::{Color::*, List::{Nil, One as Single}, Side::Right};
	use super::shapes::{Color, List, Side};
	pub fun color() -> Color { Green }
	pub fun list(c: bool) -> List<i32> { if c { Single(5) } else { Nil } }
	pub fun side() -> Side { Right }
}
mod own {
	pub variant Option { Some, Nope }
	pub fun None() -> i32 { 3 }
}
use own::*;
use own::Option::{Some, Nope};
fun is_some(o: Option) -> i32 { match o { Some => 1, Nope => 0 } }

![entry] pub fun main() {
	let l = match user::list(true) { One(x) => x, Nil => 0 };
	exit(user::color() as i32 + l + user::side() as i32 * 10 + is_some(Some) + None());
}
"#;
	assert_eq!(env.compile_and_run(src), 33);

	for (src, what) in [
		("enum C { Red } use C::Rad;", "`Rad` not found in `C`"),
		("struct S { x: i32; } use S::x;", "expected module"),
		("enum C { Red } use C::Red; fun f() -> Red { }", "expected `type`"),
	] {
		env.check_err(src, what);
	}
}

#[test]
fn e2e_entry_gives_the_exit_code() {
	let env = QwTestEnv::new("entry_gives_the_exit_code");
	for (src, code) in [
		("![entry] pub fun main() -> i32 { 7 }", 7),
		("![entry] pub fun main() { let x = 5; }", 0),
		("![entry] pub fun main() -> i32 { if true { ret 3; } 4 }", 3),
	] {
		assert_eq!(env.compile_and_run(src), code);
	}
	for src in [
		"![entry] pub fun main() -> bool { true }",
		"![entry] pub fun main(a: i32) {}",
	] {
		env.check_err(src, "E00b0");
	}
}

#[test]
fn e2e_hints_where_a_type_does_not_fit() {
	let env = QwTestEnv::new("hints_where_a_type_does_not_fit");
	for (src, hint) in [
		("fun f(v: &uniq i32) { v = 3; }", "write `x.^ = ..`"),
		("fun f() { let x: f32 = 2; }", "write it as `2.0`"),
		("fun f(a: f32) -> f32 { a * 2 }", "write it as `2.0`"),
		("fun f(a: &f32, b: f32) -> f32 { a + b }", "`x.^`"),
		("fun g(a: i32) {} fun f(x: &i32) { g(x); }", "`x.^`"),
		("fun g(a: &uniq i32) {} fun f(x: i32) { g(x); }", "`x.&uniq`"),
		("fun f(a: f32, b: i32) -> f32 { a * b }", "`x as f32`"),
	] {
		env.check_err(src, hint);
	}
}


/// `if let`, `while let`, `let .. else`, `else` and the conditions of `match` arms.
#[test]
fn e2e_let_conditions() {
	let env = QwTestEnv::new("let_conditions");
	let src = r#"
![C] fun exit(code: i32);
struct Tally { live: i32; dropped: i32; }
struct Note { at: ^mut Tally; n: i32; }
impl Note {
	fun new(at: ^mut Tally, n: i32) -> Note { unsafe { at.^.live += 1; } Note { at, n } }
}
impl Note: core::ops::Drop {
	fun drop(self) { unsafe { self.at.^.live -= 1; self.at.^.dropped += self.n; } }
}
fun find(at: ^mut Tally, n: i32) -> ?Note { if n > 0 { Note::new(at, n) } }

fun chain(at: ^mut Tally, n: i32, m: i32) -> i32 {
	if let Some(a) = find(at, n) && a.n > 1 && let Some(b) = find(at, m) && b.n > a.n {
		a.n * 10 + b.n
	} else if n < 0 {
		90
	} else {
		99
	}
}
fun first(at: ^mut Tally, n: i32) -> i32 {
	let Some(a) = find(at, n) else { ret 50; };
	let b = find(at, n - 1) else { ret a.n; };
	a.n + b.n
}
fun kind(x: ?i32, big: bool) -> i32 {
	match x {
		Some(1 | 2) => 1,
		Some(n) if n > 10 && big => n,
		Some(n) if let Some(m) = half(n) => m,
		Some(3..=9) => 3,
		Some(_) => 4,
		None => 5,
	}
}
fun half(n: i32) -> ?i32 { if n % 2 == 0 { n / 2 } }
/// The moved value goes only one way.
fun keep(at: ^mut Tally, a: Note, x: ?i32) -> Note {
	if let Some(n) = x && n > 5 { a } else { Note { n: 7, ..Note::new(at, a.n) } }
}

fun test(ok: bool, code: i32) { if !ok { unsafe { exit(code); } } }

![entry] pub fun main() -> i32 {
	var tally = Tally { live: 0, dropped: 0 };
	let at = unsafe { tally.&uniq as ^mut Tally };
	test(chain(at, 2, 3) == 23, 1);
	test(chain(at, 1, 3) == 99, 2);
	test(chain(at, 3, 2) == 99, 3);
	test(chain(at, 3, 0) == 99, 4);
	test(chain(at, -1, 0) == 90, 5);
	test(tally.live == 0 && tally.dropped == 14, 6);
	test(first(at, 0) == 50 && first(at, 1) == 1 && first(at, 4) == 7, 7);
	test(tally.live == 0 && tally.dropped == 22, 8);

	test(kind(2, true) == 1 && kind(15, true) == 15 && kind(16, false) == 8, 9);
	test(kind(5, true) == 3 && kind(11, false) == 4 && kind(None, true) == 5, 10);

	var left = 4;
	var sum = 0;
	while let Some(a) = find(at, left) && a.n != 1 {
		left -= 1;
		if a.n == 3 { continue; }
		sum += a.n;
	}
	test(sum == 6 && left == 1 && tally.live == 0, 11);
	test((half(8) else 0) + (half(7) else half(6) else 1) == 7, 12);
	test({ let n = half(3) else 9; n } == 9, 13);

	tally.dropped = 0;
	test(keep(at, Note::new(at, 5), 6).n == 5 && tally.dropped == 5, 14);
	test(tally.live == 0, 15);
	0
}
"#;
	assert_eq!(env.compile_and_run(src), 0);

	for (src, code) in [
		("fun f(o: ?i32) { if let Some(x) = o || true { } }", "E00b1"),
		("fun f(o: ?i32) -> i32 { let Some(x) = o; x }", "E00b2"),
		("fun f(o: ?i32) -> i32 { let Some(x) = o else { 5 }; x }", "E00b3"),
		("fun f(o: ?i32) -> i32 { match o { Som(x) => x, _ => 0 } }", "E00b6"),
		("fun f(o: ?i32) -> i32 { match o { Some(x) if x > 1 => x, None => 0 } }", "E0058"),
		("fun f(o: ?i32) -> i32 { if let Some(x) = o { } x }", "E0006"),
		("fun f(o: i32) -> i32 { o else 5 }", "E005a"),
	] {
		env.check_err(src, code);
	}
}

#[test]
fn e2e_patterns_of_structs_and_references() {
	let env = QwTestEnv::new("patterns_of_structs_and_references");
	let src = r#"
enum Color { Red, Green, Blue }
struct Pen { color: Color; size: i32; tip: ?i32; }
struct Text { n: i32; }
variant Shape { Dot, Line(Text), Box(Text, i32) }
generic<T> { struct Pair { a: T; b: T; } }

fun code(p: &Pen) -> i32 {
	match p {
		Pen { color: Red, .. } => 1,
		Pen { color: Green | Blue, size, tip: Some(t) } => size.^ + t.^,
		Pen { size: 5..=9, .. } => 2,
		Pen { size, .. } => size.^,
	}
}
fun measure(s: &Shape) -> i32 {
	match s { Dot => 0, Line(t) | Box(t, 0) => t.n, Box(t, n) => t.n * n.^ }
}
fun grow(s: &uniq Shape) {
	if let Line(t) | Box(t, _) = s { t.n += 1; }
}
fun why(r: &<bool ! Color>) -> &Color { match r { Err(e) => e, Ok(_) => ret why(r) } }
fun name(c: Color) -> i32 { match c { Red => 1, Green => 2, Blue => 3 } }

![entry] pub fun main() -> i32 {
	let size = 4;
	let pen = Pen { color: Color::Green, size, tip: 3 };
	var sum = code(pen.&) + code(Pen { color: Color::Red, ..pen }.&);
	sum += code(Pen { tip: None, ..pen }.&) + code(Pen { size: 6, tip: None, ..pen }.&);
	var s = Shape::Box(Text { n: 2 }, 3);
	grow(s.&uniq);
	sum += measure(s.&) + measure(Shape::Line(Text { n: 1 }).&);
	let Pair { a, b: (c, _) } = Pair::<(i32, i32)> { a: (1, 2), b: (3, 4) };
	let Pair { a: x, .. } = Pair { b: 1, ..Pair::<i64> { a: 8, b: 9 } };
	let bad: <bool ! Color> = Err(Color::Blue);
	sum + a.0 + c + x as i32 + name(why(bad.&).^)
}
"#;
	assert_eq!(env.compile_and_run(src), 14 + 10 + 15);

	for (src, code) in [
		("struct P { x: i32; y: i32; } fun f(p: P) -> i32 { let P { x } = p; x }", "E00b5"),
		("variant V { A(i32), B(i32) } fun f(v: V) -> i32 { match v { A(x) | B(y) => 1 } }", "E00b4"),
		("enum E { A, B } fun f(e: E) -> i32 { match e { A => 1 } }", "E0058"),
		("struct P { x: i32; } struct Q { x: i32; } fun f(q: Q) -> P { P { ..q } }", "E000c"),
		("struct P { x: i32; } fun f(p: P) { let P { z, .. } = p; }", "E0012"),
	] {
		env.check_err(src, code);
	}
}


/// `let` in an `impl`, a `struct` and a `trait`, and the values fields have by default.
#[test]
fn e2e_constants_of_types_and_field_defaults() {
	let env = QwTestEnv::new("constants_of_types");
	let src = r#"
use core::marker::Copy;
struct V { x: i32; y: i32; let UP: Self = V { x: 0, y: 1 }; }
impl V: Copy {}
impl V {
	let ZERO: V = V { x: 0, y: 0 };
	let TWO: V = V { x: 2, ..V::UP };
	let NONE: ?i32 = None;
}
trait Zero { let ZERO: Self; let ONE: i32 = 1; }
impl i32: Zero { let ZERO: i32 = 3; }
impl u8: Zero { let ZERO: u8 = 7; let ONE: i32 = 5; }
generic<T> { struct Pair { a: T; b: T; } }
generic<T> reqs T: Zero { impl Pair<T> { let NONE: Self = Pair { a: T::ZERO, b: T::ZERO }; } }
generic<T> reqs T: Zero { fun one(v: T) -> i32 { T::ONE } }
let START: V = V::TWO;
let N: i32 = i32::ZERO + 4;
fun what(n: i32) -> i32 { match n { i32::ZERO => 1, _ => 2 } }

struct Cfg { w: i32; h: i32 = 20; pub name: ?i32 = None; scale: f32 = 1.5; prop area: i32 => { self.w * self.h } }
generic<T> reqs T: Zero { struct Box { a: T = T::ZERO; b: i32 = 5; c: T; fun sum(&self) -> i32 { self.b } } }
struct All { a: i32 = 1; b: Cfg = Cfg { w: 4 }; }

![entry] pub fun main() -> i32 {
	let p = Pair::<u8>::NONE;
	let q: Pair<i32> = Pair::NONE;
	let sum = START.x + START.y + p.a as i32 + q.b + V::ZERO.x + (V::NONE else 10);
	if sum != 3 + 7 + 3 + 10 { ret 1; }
	if N != 7 || one(3) != 1 || one(3_u8) != 5 || what(3) != 1 || what(0) != 2 { ret 2; }

	let c = Cfg { w: 2 };
	let b = Box { c: 1 };
	let d: Box<i32> = Box { c: 1, b: 0 };
	let e = All {};
	if c.:area != 40 || (c.scale * 2.0) as i32 != 3 || (c.name else 9) != 9 { ret 3; }
	if b.a != 3 || b.sum() != 5 || d.b != 0 || e.a != 1 || e.b.w != 4 || e.b.h != 20 { ret 4; }
	0
}
"#;
	assert_eq!(env.compile_and_run(src), 0);

	for (src, code) in [
		("struct M { a: i32; b: i32 = 1; } fun f() { let x = M { b: 2 }; }", "E0013"),
		("struct M { b: i32 = true; } fun f() { let x = M { b: 2 }; }", "E000c"),
		(
			"mod m { pub struct A { pub a: i32; b: i32 = 1; } } fun f() { let x = m::A { a: 2 }; }",
			"E0013",
		),
		("trait T { let X: i32; } impl i32: T {}", "E0014"),
		("trait T { let X: i32; } impl i32: T { let X: u8 = 1; }", "E000c"),
		("struct A { x: i32; } fun f() -> i32 { A::NOPE }", "E0012"),
		("struct A { x: i32; let K: i32 = 5; } fun f() { A::K = 4; }", "E000a"),
	] {
		env.check_err(src, code);
	}
}

/// The type arguments follow from what is expected, through calls and struct values, also of a
/// type whose impl stands in another `generic`.
#[test]
fn e2e_type_arguments_through_values() {
	let env = QwTestEnv::new("type_arguments_through_values");
	let src = r#"
generic<T> { struct P { a: ?T; } }
generic<T> {
	impl P<T> {
		fun none() -> Self { P { a: None } }
		fun of(v: T) -> Self { P { a: v } }
	}
}
![entry] pub fun main() -> i32 {
	let q: ?P<i32> = Some(P::none());
	let r: <P<u8> ! i32> = Ok(P::none());
	let s = P::of(3);
	(s.a else 0) + ((q else P::of(1)).a else 4)
}
"#;
	assert_eq!(env.compile_and_run(src), 3 + 4);
}

/// The parameters of a block that the type of the `impl` does not fix are those of its methods,
/// also in an `impl` for every type that meets the requirements.
#[test]
fn e2e_type_parameters_of_methods() {
	let env = QwTestEnv::new("type_parameters_of_methods");
	let src = r#"
use core::iter::*;
use core::ops::*;

trait Make { fun make() -> Self; }
impl i32: Make { fun make() -> i32 { 7 } }
impl u8: Make { fun make() -> u8 { 5 } }

struct Num { n: i32; }
generic<T> { struct Slot { v: T; } }
generic<T, U> { impl Slot<T> { fun with(self, u: U) -> (T, U) { (self.v, u) } } }
generic<F> reqs F: Call(&uniq self, i32) -> i32 {
	impl Num { fun run(self, f: F) -> i32 { var f = f; f(self.n) } }
}
generic<T> reqs T: Make { impl Num { fun get(&self) -> T { T::make() } } }
generic<I, F> reqs I: Iterator, F: Call(&uniq self, I::Item) -> i32 {
	impl I {
		fun total(self, f: F) -> i32 {
			var it = self;
			var f = f;
			var sum = 0;
			while let Some(x) = it.next() { sum += f(x); }
			sum
		}
	}
}

![entry] pub fun main() -> i32 {
	let (a, b) = Slot { v: 3 }.with(4_u8);
	let n = Num { n: 3 };
	if a != 3 || b != 4 || n.get::<i32>() != 7 || n.get::<u8>() != 5 { ret 1; }
	if n.run(|x| x * 2) != 6 || (0..4).total(|x| x * 3) != 18 { ret 2; }
	0
}
"#;
	assert_eq!(env.compile_and_run(src), 0);
	env.check_err("struct S { x: i32; } fun f(s: S) { s.x::new; }", "E0002");
}

/// A tuple in a case can be taken apart at once, and what a case is compared with gives it its type.
#[test]
fn e2e_tuple_in_a_case() {
	let env = QwTestEnv::new("tuple_in_a_case");
	let src = r#"
fun pair(some: bool) -> ?(i32, i64) { if some { Some((1, 2)) } else { None } }
fun half(n: i32) -> <i32 ! u8> { if n % 2 == 0 { Ok(n / 2) } else { Err(1) } }

![entry] pub fun main() -> i32 {
	var sum = 0;
	if let Some((a, b)) = pair(true) { sum += a + b as i32; }
	if let Some(p) = pair(true) { sum += p.0 * 10; }
	match pair(true) { Some((1, x)) => sum += x as i32 * 100, Some(_) => {}, None => {} }
	if let Some((_, _)) = pair(false) { sum += 1000; }
	if half(4) == Ok(2) && half(3) == Err(1) && half(4) != Ok(3) { sum += 1; }
	sum - 200
}
"#;
	assert_eq!(env.compile_and_run(src), 3 + 10 + 1);
}

/// `self.set(self.n + 1)`: a receiver that is borrowed again is not in use before the call.
#[test]
fn e2e_arguments_read_the_receiver() {
	let env = QwTestEnv::new("arguments_read_the_receiver");
	let src = r#"
struct Bag { items: [i32; 4]; at: usize; }
impl Bag {
	fun len(&self) -> usize { self.items.len() }
	fun put(&uniq self, i: usize, n: i32) { self.items[i] = n; }
	fun mirror(&uniq self) {
		for i in 0..self.len() / 2 {
			let n = self.items[i];
			self.put(i, self.items[self.len() - 1 - i]);
			self.put(self.len() - 1 - i, n);
		}
	}
}
fun turn(all: &uniq [i32]) { for i in 0..all.len() / 2 { all.swap(i, all.len() - 1 - i); } }

![entry] pub fun main() -> i32 {
	var bag = Bag { items: [1, 2, 3, 4], at: 0 };
	bag.mirror();
	turn(bag.items.&uniq);
	turn(bag.items.&uniq);
	bag.items[0] * 10 + bag.items[3]
}
"#;
	assert_eq!(env.compile_and_run(src), 41);
}

/// `-> ?&@self V` borrows only the receiver.
#[test]
fn e2e_borrow_in_an_option_names_its_source() {
	let env = QwTestEnv::new("borrow_in_an_option");
	let of = |ret: &str| {
		format!(
			"struct M {{ v: i32; }} impl M {{ fun get(&self, key: &i32) -> {ret} {{ Some(self.v.&) }} }} \
			 fun f(m: M) -> i32 {{ var k = 1; let v = m.get(k.&); k = 2; (v!!).^ + k }}"
		)
	};
	env.check_ok(&of("?&@self i32"));
	env.check_err(&of("?&i32"), "E0076");
	env.check_err(
		"struct M { v: i32; } impl M { fun get(&self, key: &i32) -> ?&@self i32 { Some(key) } }",
		"E0078",
	);
}

/// The type of a range of literals is the one that is expected.
#[test]
fn e2e_range_of_the_expected_type() {
	let env = QwTestEnv::new("range_of_the_expected_type");
	let src = r#"
use core::iter::*;
fun width(at: Range<i64>) -> i64 { at.end - at.start }
![entry] pub fun main() -> i32 {
	let far: Range<u8> = 250..255;
	let to: RangeInclusive<i64> = 1..=3;
	(width(-3..4) + to.end) as i32 + far.end as i32 - 250
}
"#;
	assert_eq!(env.compile_and_run(src), 7 + 3 + 5);
}

/// A member that a type does not have is looked up in what its `Deref` gives.
#[test]
fn e2e_members_through_deref() {
	let env = QwTestEnv::new("members_through_deref");
	let src = r#"
use core::ops::*;
struct In { n: i32; m: i32; }
impl In { fun get(&self) -> i32 { self.n } fun set(&uniq self, n: i32) { self.n = n; } fun m(&self) -> i32 { 1 } }
struct Out { of: In; }
impl Out: Deref(&self) { type Output = &In; fun deref(&self) -> &In { self.of.& } }
impl Out: Deref(&uniq self) { type Output = &uniq In; fun deref(&uniq self) -> &uniq In { self.of.&uniq } }
impl Out { fun m(&self) -> i32 { 2 } }
![entry] pub fun main() -> i32 {
	var o = Out { of: In { n: 1, m: 40 } };
	let n = o.get();
	o.set(n + 4);
	o.get() + o.m() * 10
}
"#;
	assert_eq!(env.compile_and_run(src), 25);
}

/// The numbers, slices and texts of `core`.
#[test]
fn e2e_core_methods() {
	let env = QwTestEnv::new("core_methods");
	let src = r#"
![entry] pub fun main() -> i32 {
	var v = [5, 2, 9, 1, 7, 3, 8, 6, 4, 0];
	v.sort();
	if !v.is_sorted() || v.binary_search(7.&) != Ok(7) || v.binary_search(11.&) != Err(10) { ret 1; }
	v.sort_by(|a, b| a.^ > b.^);
	if v[0] != 9 || !v.contains(5.&) || v.contains(20.&) || v[2..=4].len() != 3 { ret 2; }
	var s = 0;
	for x in v.iter().rev().take(4) { s = s * 10 + x.^; }
	if s != 123 { ret 3; }
	if (0..=5).rev().fold(0, |a, b| a * 10 + b) != 543210 { ret 4; }

	if i8::MIN != -128 || u16::MAX != 65535 || 3.pow(4) != 81 || (-7).rem_euclid(3) != 2 { ret 5; }
	if (f64::PI.sin()).abs() > 1e-15 || (1.0_f64.atan() * 4.0 - f64::PI).abs() > 1e-15 { ret 6; }
	if (2.0_f32.pow(0.5) - 2.0_f32.sqrt()).abs() > 1e-6 || (-1.5_f32).round() != -2.0 { ret 7; }
	if !f32::NAN.is_nan() || f32::INFINITY.is_finite() || 1.0_f32.lerp(3.0, 0.5) != 2.0 { ret 8; }

	let t = " iki,üç,,dört\n";
	if t.trim().split(",").count() != 4 || t.find("üç") != Some(5) || t.lines().count() != 1 { ret 9; }
	if "-128".parse::<i8>() != Some(-128) || "128".parse::<i8>() != None { ret 10; }
	if "1.5e2".parse::<f64>() != Some(150.0) || "x".parse::<u32>().is_some() { ret 11; }
	0
}
"#;
	assert_eq!(env.compile_and_run(src), 0);
}

#[test]
fn e2e_derive_copy() {
	let env = QwTestEnv::new("derive_copy");
	let src = r#"
![derive(Copy)]
struct P { x: i32 = 3; y: i32 = 4; }
generic<T> reqs T: Copy {
	![derive(Copy)]
	struct W { v: T; }
}
fun take(p: P) -> i32 { p.x + p.y }
![entry] pub fun main() -> i32 {
	let p = P {};
	let w = W::<P> { v: p };
	let v = w;
	take(p) + take(w.v) + take(v.v)
}
"#;
	assert_eq!(env.compile_and_run(src), 21);

	let part = "struct N { a: i32; }\n![derive(Copy)]\nstruct P { x: N; }\n";
	env.check_err(part, "E0016");
	let methods = "use core::cmp::PartialEq;\n![derive(PartialEq)]\nvariant V { A, B(i32) }\n";
	env.check_err(methods, "E0047");
}

#[test]
fn e2e_a_called_member_is_the_method() {
	let env = QwTestEnv::new("called_member");
	let code = env.compile_and_run(
		r#"
use core::marker::Copy;
![C] fun exit(code: i32);
struct E { hunt: f32; id: i32; f: fun(i32) -> i32; }
impl E { pub fun hunt(&self, a: i32) -> i32 { self.id + a } }
![derive(Copy)] struct Id { n: i32; }
impl Id { pub fun get(self) -> i32 { self.n } }
fun inc(x: i32) -> i32 { x + 1 }
![entry] pub fun main() {
	let e = E { hunt: 2.0, id: 10, f: inc };
	if e.hunt != 2.0 { exit(1); }
	let ids = [Id { n: 1 }, Id { n: 2 }];
	var sum = 0;
	for id in ids.& { sum += id.get(); }
	exit(e.hunt(5) + e.f(1) + sum);
}
"#,
	);
	assert_eq!(code, 20);
	env.check_err(
		"struct E { x: i32; }\nimpl E { pub fun get(self) -> i32 { self.x } }\nfun f(e: &E) -> i32 { e.get() }\n",
		"E000c",
	);
}

#[test]
fn e2e_for_over_an_array() {
	let env = QwTestEnv::new("for_over_array");
	let code = env.compile_and_run(
		r#"
![C] fun exit(code: i32);
fun three() -> [i32; 3] { [1, 2, 3] }
![entry] pub fun main() {
	var sum = 0;
	for x in [10, 20] { sum += x; }
	for x in three() { sum += x; }
	let a: [u8; 2] = [1, 2];
	for x in a { sum += x as i32; }
	if a != [1, 2] || three() == [1, 2, 4] { exit(1); }
	exit(sum);
}
"#,
	);
	assert_eq!(code, 39);
	env.check_err(
		"struct D { x: i32; }\nfun f(a: [D; 2]) { for d in a {} }\n",
		"E0016",
	);
}

#[test]
fn e2e_for_range_of_the_type_its_body_needs() {
	let env = QwTestEnv::new("for_open_range");
	let code = env.compile_and_run(
		r#"
![C] fun exit(code: i32);
fun plain() -> i32 { var s = 0; for i in 0..4 { s += i; } s }
fun index(a: &[i32; 4]) -> i32 { var s = 0; for i in 0..4 { s += a[i]; } s }
fun incl(a: &[i32; 4]) -> i32 { var s = 0; for i in 1..=3 { s += a[i]; } s }
fun nest(a: &[i32; 4]) -> i32 { var s = 0; for i in 0..2 { for j in 0..2 { s += a[i * 2 + j]; } } s }
fun big() -> i64 { var s = 0_i64; for i in 0..3 { s += i; } s }
fun clos() -> i32 { var s = 0; for i in 0..3 { let f = |x: i32| x + i; s += f(1); } s }
fun none() -> i32 { var s = 0; for _ in 0..5 { s += 1; } s }
fun lbl(a: &[i32; 4]) -> i32 { var s = 0; for i in 0..4 { if i == 2 { continue; } if i == 3 { break; } s += a[i]; } s }
fun meth() -> i32 { var s = 0; for i in 0..4 { s += i.min(2); } s }
generic<T> reqs T: Copy { fun last(a: &[T; 4]) -> T { var r = a[0]; for i in 0..4 { r = a[i]; } r } }
![entry] pub fun main() {
	let a = [1, 2, 3, 4];
	if plain() != 6 { exit(1); }
	if index(a.&) != 10 { exit(2); }
	if incl(a.&) != 9 { exit(3); }
	if nest(a.&) != 10 { exit(4); }
	if big() != 3 { exit(5); }
	if clos() != 6 { exit(6); }
	if none() != 5 { exit(7); }
	if lbl(a.&) != 3 { exit(8); }
	if meth() != 5 { exit(9); }
	if last(a.&) != 4 { exit(10); }
	exit(0);
}
"#,
	);
	assert_eq!(code, 0);
	env.check_err(
		"fun f(a: &[i32; 4]) { for i in 0..4 { let x: i32 = i; a[i]; } }\n",
		"E000c",
	);
	env.check_err("fun f() { for i in 0..300 { let b: u8 = i; } }\n", "E0004");
}

/// Only what decides an argument gets the default type of its literals.
#[test]
fn e2e_literals_beside_generic_parameters() {
	let env = QwTestEnv::new("generic_beside");
	let code = env.compile_and_run(
		r#"
![C] fun exit(code: i32);
generic<T> {
	fun times(x: T, n: u32) -> u32 { n * 2 }
	fun sum(x: T, all: [T; 2], shift: &[u8; 2]) -> u8 { shift[1] }
}
generic<T> {
	struct Pair { a: T; n: u64; }
}
![entry] pub fun main() {
	let p = Pair { a: 1.5, n: 7 };
	let n: u64 = p.n;
	if times(1.5, 4) != 8 { exit(1); }
	if sum(3_i64, [1, 2], [5, 6].&) != 6 { exit(2); }
	exit(n as i32);
}
"#,
	);
	assert_eq!(code, 7);
}

#[test]
fn e2e_derive_eq_for_structs() {
	let env = QwTestEnv::new("derive_eq_structs");
	let code = env.compile_and_run(
		r#"
use core::cmp::PartialEq;
![C] fun exit(code: i32);
![derive(PartialEq)] enum Kind { A, B }
![derive(PartialEq)] struct In { k: Kind; o: ?i32; }
![derive(PartialEq)] struct P { x: i32; y: f32; s: &.static str; i: In; a: [u8; 2]; }
![derive(PartialEq)] struct Pair { a: i32; b: bool; }
![derive(PartialEq)] struct Empty {}
generic<T> reqs T: PartialEq<T> { ![derive(PartialEq)] struct Box { v: T; } }
generic<T> reqs T: PartialEq<T> { fun same(a: &T, b: &T) -> bool { a.^ == b.^ } }
var made: i32 = 0;
fun make(o: ?i32) -> P {
	made += 1;
	P { x: 1, y: 2.0, s: "hi", i: In { k: Kind::B, o: o }, a: [1, 2] }
}
![entry] pub fun main() {
	let p = make(3);
	if p != make(3) { exit(1); }
	if p == make(None) { exit(2); }
	if made != 3 { exit(3); }
	if !same(p.&, make(3).&) { exit(4); }
	let pair = |b: bool| Pair { a: 1, b: b };
	if pair(true) == pair(false) || pair(true) != pair(true) { exit(5); }
	if (Empty {} != Empty {}) { exit(6); }
	if (Box::<i32> { v: 1 } == Box::<i32> { v: 2 }) { exit(7); }
	if !same((Box::<In> { v: make(3).i }).&, (Box::<In> { v: make(3).i }).&) { exit(8); }
	exit(42);
}
"#,
	);
	assert_eq!(code, 42);
	env.check_err(
		"use core::cmp::PartialEq;\nstruct A { x: i32; }\n![derive(PartialEq)] struct B { a: A; }\n",
		"E0016",
	);
}

#[test]
fn e2e_globals_of_options() {
	let env = QwTestEnv::new("option_globals");
	let code = env.compile_and_run(
		r#"
![C] fun exit(code: i32);
enum Kind { A, B }
struct In { n: i64; k: Kind; }
struct P { x: ?i32 = Some(4); s: ?&.static str = None; }
variant Shape { Dot, Box(i32, i32) }
let A: ?i32 = Some(3);
let B: ?i32 = None;
let C: P = P {};
let D: ?&.static str = Some("hey");
let E: [?bool; 3] = [Some(true), None, Some(false)];
let F: ?In = None;
let G: ?In = Some(In { n: 5, k: Kind::B });
let H: ?Kind = None;
let I: ??bool = Some(None);
let J: Shape = Shape::Box(6, 7);
let K: Shape = Shape::Dot;
var L: ?u16 = Some(9);
![entry] pub fun main() {
	if A != Some(3) || B != None { exit(1); }
	if C.x != Some(4) { exit(2); }
	if let Some(_) = C.s { exit(2); }
	if (D else "") != "hey" { exit(3); }
	let e: [?bool; 3] = [Some(true), None, Some(false)];
	if E != e { exit(4); }
	if let Some(_) = F.& { exit(5); }
	if let Some(g) = G.& { if g.n != 5 { exit(6); } match g.k { B => {} A => exit(7) } } else { exit(8); }
	if let Some(_) = H.& { exit(9); }
	match I { Some(None) => {} _ => exit(10) }
	match J.& { Box(w, h) => { if w.^ * h.^ != 42 { exit(11); } } Dot => exit(12) }
	match K.& { Dot => {} _ => exit(13) }
	L = None;
	if L != None { exit(14); }
	exit(42);
}
"#,
	);
	assert_eq!(code, 42);
	env.check_err("let A: <i32 ! u8> = Ok(1);\n", "E0029");
}

#[test]
#[cfg(target_os = "linux")]
fn e2e_derive_eq_cross_crate() {
	let env = QwTestEnv::new("derive_eq_cross_crate");
	let lib = r#"
use core::cmp::PartialEq;
![derive(PartialEq)] pub struct P { pub x: i32; y: i32; }
pub fun p(y: i32) -> P { P { x: 1, y: y } }
generic<T> reqs T: PartialEq<T> { ![derive(PartialEq)] pub struct Of { pub v: T; } }
pub let FIRST: ?i32 = Some(7);
"#;
	let app = r#"
use lib::*;
![C] fun exit(code: i32);
struct Call { pub f: fun(i32) -> i32; }
impl Call { pub fun f(&self, x: i32) -> i32 { x } }
fun ten(x: i32) -> i32 { x * 10 }
![entry] pub fun main() {
	if p(1) != p(1) || p(1) == p(2) { exit(1); }
	let of = |y: i32| Of::<P> { v: p(y) };
	if of(1) != of(1) || of(1) == of(2) { exit(2); }
	if FIRST != Some(7) { exit(3); }
	let c = Call { f: ten };
	let f = c.f;
	if c.f(4) + f(4) != 44 { exit(4); }
	exit(42);
}
"#;
	assert_eq!(env.run_with_lib(lib, app), 42);
}

/// An error in the declaration of one member is not an error of each use of the others.
#[test]
fn e2e_one_broken_member_is_one_error() {
	let env = QwTestEnv::new("e2e_one_broken_member");
	let out = env.check(
		r#"
![derive(Copy, Missing)]
enum Clip { Stand, Turn }

struct Shot {
	pub a: i32 = 1;
	pub b: Missing = 2;
	pub c: Clip = Clip::Stand;
}

struct Film { n: i32; }

impl Film {
	fun broken(&self) -> Missing { 1 }
	fun walk(&self) -> i32 { self.n }
	fun go(&self) -> i32 { self.broken(); self.walk() }
}

fun main() -> i32 { let shot = Shot { a: 2 }; Film { n: shot.a }.go() }
"#,
	);
	let text = format!(
		"{}{}",
		String::from_utf8_lossy(&out.stdout),
		String::from_utf8_lossy(&out.stderr)
	);
	assert!(text.contains("Missing"), "{text}");
	for wrong in ["missing fields", "has no field or method"] {
		assert!(!text.contains(wrong), "{text}");
	}
}

#[test]
fn e2e_index_keeps_its_value() {
	let env = QwTestEnv::new("index_keeps_its_value");
	assert_eq!(
		env.compile_and_run(
			r#"
![entry]
pub fun main() -> i32 {
	let m: [[i32; 2]; 2] = [[1, 2], [3, 4]];
	var i: usize = 0;
	m[i][{ i = 1; 0 }]
}
"#,
		),
		1
	);
	assert_eq!(
		env.compile_and_run(
			r#"
![entry]
pub fun main() -> i32 {
	var m: [[i32; 2]; 2] = [[1, 2], [3, 4]];
	var i: usize = 0;
	m[i][{ i = 1; 0 }] = 9;
	m[0][0] * 10 + m[1][0]
}
"#,
		),
		93
	);
	assert_eq!(
		env.compile_and_run(
			r#"
![entry]
pub fun main() -> i32 {
	let m: [[i32; 2]; 2] = [[1, 2], [3, 4]];
	var i: usize = 0;
	m[i][{ i = 40; 0 }]
}
"#,
		),
		1
	);
}

#[test]
fn e2e_operands_of_vector_math_run_once() {
	let env = QwTestEnv::new("operands_of_vector_math_run_once");
	assert_eq!(
		env.compile_and_run(
			r#"
use core::gpu::*;
fun next(n: &uniq i32) -> f32 { n.^ += 1; 1.0 }
![entry]
pub fun main() -> i32 {
	var n = 0;
	let v = vec3::splat(next(n.&uniq));
	n
}
"#,
		),
		1
	);
	assert_eq!(
		env.compile_and_run(
			r#"
use core::gpu::*;
use core::ops::Drop;
struct D { n: ^mut i32; }
impl D: Drop { fun drop(self) { unsafe { self.n.^ += 1; } } }
fun eat(d: D) -> f32 { 1.0 }
![entry]
pub fun main() -> i32 {
	var n = 0;
	let p = unsafe { n.&uniq as ^mut i32 };
	let d = D { n: p };
	let v = vec3::splat(eat(d));
	unsafe { p.^ }
}
"#,
		),
		1
	);
}

#[test]
fn e2e_loop_else_runs_only_at_the_end() {
	let env = QwTestEnv::new("loop_else_runs_only_at_the_end");
	assert_eq!(
		env.compile_and_run(
			r#"
![entry]
pub fun main() -> i32 {
	var n = 0;
	var hit = 0;
	while n < 5 { if n == 2 { break; } n += 1; } else { hit = 7; }
	hit
}
"#,
		),
		0
	);
	assert_eq!(
		env.compile_and_run(
			r#"
![entry]
pub fun main() -> i32 {
	var hit = 1;
	for i in 0..5 { if i == 2 { break; } } else { hit = 7; }
	hit
}
"#,
		),
		1
	);
	assert_eq!(
		env.compile_and_run(
			r#"
![entry]
pub fun main() -> i32 {
	var n = 0;
	let a: ?i32 = while n < 5 { if n == 2 { break 5; } n += 1; };
	let b = while n < 2 { break 1; } else { 7 };
	let c = for i in 0..4 { if i == 9 { break i; } } else { 20 };
	(a else 100) + b + c
}
"#,
		),
		32
	);
}

#[test]
fn e2e_assignment_reads_its_right_side_first() {
	let env = QwTestEnv::new("assignment_reads_its_right_side_first");
	assert_eq!(
		env.compile_and_run(
			r#"
![entry]
pub fun main() -> i32 {
	var a: [i32; 2] = [10, 20];
	var y = 1;
	a[{ y = 5; 0 }] += y;
	a[0]
}
"#,
		),
		11
	);
}

#[test]
#[cfg(unix)]
fn e2e_index_check_sees_the_slice_that_is_read() {
	let env = QwTestEnv::new("index_check_slice");
	let status = env.compile_and_status(
		r#"
![entry]
pub fun main() -> i32 {
	let long = [[1, 2], [3, 4], [5, 6]];
	let short = [[9, 9]];
	var s: &[[i32; 2]] = long.&;
	let i: usize = 2;
	s[i][{ s = short.&; 0 }]
}
"#,
	);
	assert_eq!(status.code(), None);
}
