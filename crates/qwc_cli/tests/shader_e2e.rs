// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın

//! End-to-end tests for GPU shader targets.
//!
//! Each test compiles a QW source for `spirv64-unknown-vulkan` and checks the module with
//! `spirv-val --target-env vulkan1.3`. When `spirv-val` is not installed the validation step is
//! skipped with a warning, and only the compilation is checked.


use std::{
	fs,
	path::{Path, PathBuf},
	process::{Command, Output},
	sync::atomic::{AtomicU64, Ordering},
};


const VULKAN_TRIPLE: &str = "spirv64-unknown-vulkan";
const VULKAN_ENV: &str = "vulkan1.3";

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);


struct ShaderTestEnv {
	dir: PathBuf,
}

impl ShaderTestEnv {
	fn new(name: &str) -> Self {
		let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
		let dir = std::env::temp_dir().join(format!(
			"qw_shader_e2e_{}_{}_{}",
			name,
			std::process::id(),
			id
		));
		let _ = fs::remove_dir_all(&dir);
		fs::create_dir_all(&dir).expect("failed to create temp test dir");
		Self { dir }
	}

	fn qw_bin() -> &'static str {
		env!("CARGO_BIN_EXE_qw")
	}

	fn run_compile(&self, src: &str, extra: &[&str]) -> (Output, PathBuf) {
		let main_path = self.dir.join("main.qw");
		fs::write(&main_path, src).expect("failed to write source file");
		let outdir = self.dir.join("out");
		fs::create_dir_all(&outdir).unwrap();
		let spv_path = self.dir.join("main.spv");

		let mut args = vec![
			"compile",
			"--path",
			main_path.to_str().unwrap(),
			"--outdir",
			outdir.to_str().unwrap(),
			"--target",
			VULKAN_TRIPLE,
			"-o",
			spv_path.to_str().unwrap(),
		];
		args.extend_from_slice(extra);

		let out = Command::new(Self::qw_bin())
			.args(&args)
			.output()
			.expect("failed to execute QW compiler");

		(out, spv_path)
	}

	/// Compiles `src` to SPIR-V and returns the path of the module.
	fn compile_spirv(&self, src: &str) -> PathBuf {
		let (out, spv_path) = self.run_compile(src, &[]);
		assert!(
			out.status.success(),
			"SPIR-V compilation failed.\nstdout:\n{}\nstderr:\n{}",
			String::from_utf8_lossy(&out.stdout),
			String::from_utf8_lossy(&out.stderr)
		);
		assert!(
			spv_path.exists(),
			"compiler did not write {}",
			spv_path.display()
		);
		spv_path
	}

	/// Compiles `src` to SPIR-V and returns the LIR dump printed by the compiler.
	fn dump_lir(&self, src: &str) -> String {
		let (out, _) = self.run_compile(src, &["--dump", "lir"]);
		strip_ansi(&String::from_utf8_lossy(&out.stderr))
	}

	/// Compiles `src` to SPIR-V and validates the module.
	fn compile_and_validate(&self, src: &str) {
		let spv = self.compile_spirv(src);
		assert_spirv_valid(&spv);
		self.validate_optimized(src, &[]);
	}

	fn validate_optimized(&self, src: &str, val_args: &[&str]) {
		let (out, spv) = self.run_compile(src, &["-O2"]);
		let text = String::from_utf8_lossy(&out.stderr);
		assert!(out.status.success(), "SPIR-V compilation failed at -O2.\n{text}");
		assert_spirv_valid_with(&spv, val_args);
	}

	/// Compiles `src`, validates the module and returns its disassembly (`--dump target`).
	fn compile_validate_disasm(&self, src: &str) -> String {
		self.compile_validate_disasm_with(src, &[])
	}

	/// As `compile_validate_disasm`, passing `val_args` to `spirv-val`.
	fn compile_validate_disasm_with(&self, src: &str, val_args: &[&str]) -> String {
		let (out, spv_path) = self.run_compile(src, &["--dump", "target"]);
		assert!(
			out.status.success(),
			"SPIR-V compilation failed.\nstderr:\n{}",
			String::from_utf8_lossy(&out.stderr)
		);
		assert_spirv_valid_with(&spv_path, val_args);
		self.validate_optimized(src, val_args);
		strip_ansi(&String::from_utf8_lossy(&out.stderr))
	}

	/// Compiles `src` and expects a diagnostic with the given code, without a compiler crash.
	fn compile_err(&self, src: &str, code: &str) {
		let (out, _) = self.run_compile(src, &[]);
		let stderr = strip_ansi(&String::from_utf8_lossy(&out.stderr));
		assert!(!out.status.success(), "expected compilation to fail");
		assert!(
			!stderr.contains("panicked") && !stderr.contains("internal compiler error"),
			"expected a diagnostic, got an internal error:\n{stderr}"
		);
		assert!(
			stderr.contains(code),
			"expected diagnostic `{code}`, got:\n{stderr}"
		);
	}
}


/// Validates a SPIR-V module with `spirv-val`. Skips (with a warning) when it is not installed.
fn assert_spirv_valid(spv: &Path) {
	assert_spirv_valid_with(spv, &[]);
}

fn assert_spirv_valid_with(spv: &Path, extra: &[&str]) {
	let out = match Command::new("spirv-val")
		.args(["--target-env", VULKAN_ENV])
		.args(extra)
		.arg(spv)
		.output()
	{
		Ok(out) => out,
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
			eprintln!(
				"warning: `spirv-val` not found, skipping validation of {}",
				spv.display()
			);
			return;
		}
		Err(e) => panic!("failed to execute spirv-val: {e}"),
	};

	if !out.status.success() {
		let disasm = Command::new("spirv-dis")
			.arg(spv)
			.output()
			.map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
			.unwrap_or_else(|_| "<spirv-dis not available>".to_string());

		panic!(
			"spirv-val rejected the module.\nstdout:\n{}\nstderr:\n{}\ndisassembly:\n{}",
			String::from_utf8_lossy(&out.stdout),
			String::from_utf8_lossy(&out.stderr),
			disasm
		);
	}
}

fn strip_ansi(s: &str) -> String {
	let mut out = String::with_capacity(s.len());
	let mut chars = s.chars();
	while let Some(c) = chars.next() {
		if c == '\x1b' {
			for c in chars.by_ref() {
				if c.is_ascii_alphabetic() {
					break;
				}
			}
		} else {
			out.push(c);
		}
	}
	out
}


#[test]
fn spirv_empty_compute_is_valid() {
	let env = ShaderTestEnv::new("empty_compute");
	env.compile_and_validate(
		r#"
![compute]
pub fun cs_main() {
}
"#,
	);
}

#[test]
fn spirv_reference_carries_pointee_type() {
	let env = ShaderTestEnv::new("typed_ptr");
	let mir = env.dump_lir(
		r#"
fun read(p: &:0 i32) -> i32 {
	p.^
}

![compute]
pub fun cs_main() {
	let x = 5;
	let _y = read(x.&);
}
"#,
	);
	assert!(
		mir.contains("ptr(0, i32)"),
		"expected a typed pointer `ptr(0, i32)` in the MIR dump:\n{mir}"
	);
}

#[test]
fn spirv_address_space_must_fit_u16() {
	let env = ShaderTestEnv::new("addrspace_u16");
	let (out, _) = env.run_compile(
		r#"
fun read(p: &:70000 i32) -> i32 {
	p.^
}

![compute]
pub fun cs_main() {
}
"#,
		&[],
	);
	let stderr = String::from_utf8_lossy(&out.stderr);
	assert!(
		!out.status.success(),
		"expected an error for address space 70000"
	);
	assert!(
		!stderr.contains("panicked") && !stderr.contains("internal compiler error"),
		"expected a diagnostic, got an internal error:\n{stderr}"
	);
}


#[test]
fn spirv_if_else_and_early_return() {
	let env = ShaderTestEnv::new("if_else");
	let asm = env.compile_validate_disasm(
		r#"
fun pick(a: i32, b: i32) -> i32 {
	if a > b { a } else { b }
}

fun sign(x: f32) -> f32 {
	if x < 0.0 {
		ret -1.0;
	}
	if x == 0.0 { 0.0 } else { 1.0 }
}

![compute]
pub fun cs_main() {
	let _m = pick(3, 7);
	let _s = sign(-2.5);
}
"#,
	);
	assert!(
		asm.contains("OpSelectionMerge"),
		"missing selection merge:\n{asm}"
	);
}

#[test]
fn spirv_loops_break_continue_return() {
	let env = ShaderTestEnv::new("loops");
	let asm = env.compile_validate_disasm(
		r#"
fun sum_odd(n: u32) -> u32 {
	var total: u32 = 0;
	var i: u32 = 0;
	while i < n {
		i = i + 1;
		if i % 2 == 0 {
			continue;
		}
		total = total + i;
	}
	total
}

fun first_over(limit: i32) -> i32 {
	var x: i32 = 1;
	loop {
		x = x * 2;
		if x > limit {
			break x;
		}
	}
}

fun nested(n: i32) -> i32 {
	var acc: i32 = 0;
	var i: i32 = 0;
	while i < n {
		i = i + 1;
		var j: i32 = 0;
		while j < i {
			j = j + 1;
			if j == 3 {
				break;
			}
			acc = acc + j;
		}
	}
	acc
}

fun find(limit: i32) -> i32 {
	var i: i32 = 0;
	while i < 100 {
		if i * i > limit {
			ret i;
		}
		i = i + 1;
	};
	-1
}

![compute]
pub fun cs_main() {
	let _a = sum_odd(10);
	let _b = first_over(100);
	let _c = nested(5);
	let _d = find(50);
}
"#,
	);
	assert!(asm.contains("OpLoopMerge"), "missing loop merge:\n{asm}");
}

#[test]
fn spirv_structs_const_arrays_and_globals() {
	let env = ShaderTestEnv::new("data");
	let asm = env.compile_validate_disasm(
		r#"
struct Pair {
	a: f32;
	b: f32;
}

var g_scale: f32 = 2.0;

fun lookup(i: usize) -> i32 {
	let table = [10, 20, 30, 40];
	table[i]
}

fun dot(p: Pair, q: Pair) -> f32 {
	p.a * q.a + p.b * q.b
}

fun scaled(x: f32) -> f32 {
	g_scale = g_scale + 1.0;
	x * g_scale
}

![compute]
pub fun cs_main() {
	let _v = lookup(2);
	let p = Pair { a: 1.0, b: 2.0 };
	var q = Pair { a: 3.0, b: 4.0 };
	q.b = 5.0;
	let _d = dot(p, q);
	let _s = scaled(3.0);
}
"#,
	);
	assert!(
		asm.contains("OpConstantComposite"),
		"missing constant array:\n{asm}"
	);
	assert!(
		asm.contains("Private"),
		"global should be a Private variable:\n{asm}"
	);
}

#[test]
fn spirv_scalar_math_and_casts() {
	let env = ShaderTestEnv::new("math");
	let asm = env.compile_validate_disasm(
		r#"
fun f(x: f32, y: f32) -> f32 {
	let a = (-x).abs();
	let b = (y * y).sqrt();
	let c = a.min(b);
	let d = a.max(b);
	let e = (c + d).clamp(0.0, 10.0);
	let i = (e as i32) + 3;
	let u = (i as u32) / 2;
	(u as f32) - e
}

fun ints(a: i64, b: u8) -> i64 {
	let c = (b as i64) << 2;
	a ^ c
}

![compute]
pub fun cs_main() {
	let _r = f(1.5, -2.0);
	let _i = ints(5, 3);
}
"#,
	);
	assert!(
		asm.contains("GLSL.std.450"),
		"expected GLSL.std.450 import:\n{asm}"
	);
	assert!(
		asm.contains("OpCapability Int64"),
		"i64 needs Int64:\n{asm}"
	);
	assert!(asm.contains("OpCapability Int8"), "u8 needs Int8:\n{asm}");
}

#[test]
fn spirv_float_math_from_core() {
	let env = ShaderTestEnv::new("float_math");
	let asm = env.compile_validate_disasm(
		r#"
fun f(x: f32, y: f64) -> f32 {
	let a = x.floor() + x.ceil();
	let b = x.sin() * x.cos();
	let c = (y.floor() + y.ceil()) as f32;
	a + b + c
}

![compute]
pub fun cs_main() {
	let _r = f(1.5, -2.5);
}
"#,
	);
	for inst in ["Floor", "Ceil", "Sin", "Cos"] {
		assert!(
			asm.contains(&format!("GLSL.std.450 {inst}")) || asm.contains(&format!(" {inst} ")),
			"expected GLSL.std.450 {inst}:\n{asm}"
		);
	}
}

#[test]
fn spirv_capabilities_follow_usage() {
	let env = ShaderTestEnv::new("caps");
	let asm = env.compile_validate_disasm(
		r#"
fun add(a: i32, b: f32) -> f32 {
	(a as f32) + b
}

![compute]
pub fun cs_main() {
	let _x = add(1, 2.0);
}
"#,
	);
	for cap in ["Int64", "Float64", "Int8", "Int16"] {
		assert!(
			!asm.contains(&format!("OpCapability {cap}")),
			"unexpected capability {cap}:\n{asm}"
		);
	}
}

#[test]
fn spirv_pointer_parameters() {
	let env = ShaderTestEnv::new("ptr_param");
	env.compile_and_validate(
		r#"
fun bump(p: &:0 uniq i32) {
	p.^ = p.^ + 1;
}

fun read(p: &:0 i32) -> i32 {
	p.^
}

![compute]
pub fun cs_main() {
	var x = 5;
	bump(x.&uniq);
	let _y = read(x.&);
}
"#,
	);
}

#[test]
fn spirv_vertex_and_fragment_entry_points() {
	let env = ShaderTestEnv::new("stages");
	let asm = env.compile_validate_disasm(
		r#"
![vertex]
pub fun vs_main() {
}

![fragment]
pub fun fs_main() {
}
"#,
	);
	assert!(asm.contains("OpEntryPoint Vertex"), "{asm}");
	assert!(asm.contains("OpEntryPoint Fragment"), "{asm}");
}

#[test]
fn spirv_rejects_recursive_calls() {
	let env = ShaderTestEnv::new("rec_call");
	env.compile_err(
		r#"
fun a(x: i32) -> i32 {
	if x > 0 { b(x - 1) } else { 0 }
}

fun b(x: i32) -> i32 {
	a(x)
}

![compute]
pub fun cs_main() {
	let _r = a(3);
}
"#,
		"E0035",
	);
}

#[test]
fn spirv_rejects_mutable_reference_variables() {
	let env = ShaderTestEnv::new("var_ref");
	env.compile_err(
		r#"
![compute]
pub fun cs_main() {
	let x = 1;
	var _p = x.&;
}
"#,
		"E0037",
	);
}

#[test]
fn spirv_rejects_reference_to_reference() {
	let env = ShaderTestEnv::new("ref_ref");
	env.compile_err(
		r#"
![compute]
pub fun cs_main() {
	let x = 1;
	let q = x.&;
	let _r = q.&;
}
"#,
		"E0038",
	);
}

#[test]
fn spirv_unwritten_space_is_hidden_generic() {
	let env = ShaderTestEnv::new("hidden_space");
	let asm = env.compile_validate_disasm(
		r#"
var G: i32 = 7;

fun read(p: &i32) -> i32 {
	p.^
}

fun bump(p: &uniq i32) {
	p.^ = p.^ + 1;
}

fun twice(p: &i32) -> i32 {
	read(p) + read(p)
}

![compute]
pub fun cs_main() {
	var x = 5;
	bump(x.&uniq);
	bump(G.&uniq);
	let _a = read(x.&);
	let _b = read(G.&);
	let _c = twice(x.&);
}
"#,
	);
	assert!(
		asm.contains("OpTypePointer Function") && asm.contains("OpTypePointer Private"),
		"expected instances for both the Function and the Private space:\n{asm}"
	);
	assert_eq!(
		asm.matches("OpFunction ").count(),
		6,
		"expected the entry point plus one instance per function and space:\n{asm}"
	);
}

#[test]
fn spirv_operator_traits_take_references() {
	let env = ShaderTestEnv::new("ref_operators");
	env.compile_and_validate(
		r#"
use core::ops::*;
use core::cmp::*;

struct P {
	x: i32;
}

impl P: AddAssign<P> {
	fun add_assign(&uniq self, rhs: P) {
		self.x = self.x + rhs.x;
	}
}

impl P: PartialEq<P> {
	fun eq(&self, other: &P) -> bool {
		self.x == other.x
	}
	fun ne(&self, other: &P) -> bool {
		self.x != other.x
	}
}

var G: P = P { x: 1 };

![compute]
pub fun cs_main() {
	var a = P { x: 2 };
	a += P { x: 3 };
	G += P { x: 4 };
	let _e = a == G;
}
"#,
	);
}

#[test]
fn spirv_return_space_follows_single_input() {
	let env = ShaderTestEnv::new("ret_elision");
	let mir = env.dump_lir(
		r#"
fun first(p: &:0 i32, n: i32) -> &i32 {
	p
}

![compute]
pub fun cs_main() {
	let x = 1;
	let _y = first(x.&, 2).^;
}
"#,
	);
	assert!(
		!mir.contains("error") && mir.contains("ptr(0, i32)"),
		"expected the return type to take the input's space:\n{mir}"
	);
}

#[test]
fn spirv_return_space_with_two_inputs_is_required() {
	let env = ShaderTestEnv::new("ret_ambiguous");
	env.compile_err(
		r#"
fun pick(a: &i32, b: &i32) -> &i32 {
	a
}

![compute]
pub fun cs_main() {
}
"#,
		"E002d",
	);
}

#[test]
fn spirv_struct_field_space_is_required() {
	let env = ShaderTestEnv::new("field_space");
	env.compile_err(
		r#"
struct S {
	r: &i32;
}

![compute]
pub fun cs_main() {
}
"#,
		"E002d",
	);
}

#[test]
fn spirv_entry_point_space_is_required() {
	let env = ShaderTestEnv::new("entry_space");
	env.compile_err(
		r#"
![compute]
pub fun cs_main(p: &i32) {
}
"#,
		"E002d",
	);
}

#[test]
fn spirv_a_missing_argument_is_not_an_address_space_error() {
	let env = ShaderTestEnv::new("missing_argument");
	env.compile_err(
		r#"
use core::gpu::*;

fun shade(a: &[Texture2D], s: &[Sampler]) -> vec4 {
	a[0].sample(s[0], vec2::splat(0.5))
}

![fragment]
pub fun paint(![group = 0, binding = 0] a: &[Texture2D]) -> ![loc = 0] vec4 {
	shade(a)
}
"#,
		"E000f",
	);
}


#[test]
fn spirv_gpu_vectors_and_matrices() {
	let env = ShaderTestEnv::new("gpu_vectors");
	let dis = env.compile_validate_disasm(
		r#"
use core::gpu::*;


![compute]
pub fun cs_main() {
	let a = vec3::new(1.0, 2.0, 3.0);
	let b = 2.0 * a + vec3::splat(1.0);             // 3 5 7
	var c = b; c -= a; c *= 2.0;                     // 4 6 8
	let m = mat4::new(vec4::new(1.0, 0.0, 0.0, 0.0), vec4::new(0.0, 1.0, 0.0, 0.0), vec4::new(0.0, 0.0, 1.0, 0.0), vec4::new(0.0, 0.0, 0.0, 1.0));
	let p = m * vec4::new(1.0, 2.0, 3.0, 4.0);      // 1 2 3 4
	let m3 = mat3::from(m);
	let q = m3 * a;                                  // 1 2 3
	var mm = m3;
	mm.c1.y = 5.0;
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
	let mt = (m3 * m3).transpose();
	let s = b.x + b.y + b.z                          // 15
		+ c.x + c.y + c.z                              // 18 -> 33
		+ p.w + q.z + r.y                              // 17 -> 50
		+ refl.y + fl.y + h                            // 9 -> 59
		+ ab.x + ab.y + ab.z + cl.y + cl.z             // 7.5 -> 66.5
		+ back.x + mt.c2.z                             // 2 -> 68.5
		+ a.cross(n).z + a.dot(n);                     // 1 + 2 -> 71.5
	let _o = s as i32 + iv.z + (bits.x >> 24) as i32;
}



pub fun swizzle() {
	var v = vec4::new(1.0, 2.0, 3.0, 4.0);
	let a = v.:wzyx;                 // 4 3 2 1
	let b = v.:xxy;                  // 1 1 2
	let c = v.:rgb + v.:stp;         // 2 4 6
	v.:zx = vec2::new(10.0, 20.0);   // v = 20 2 10 4
	v.:a = 7.0;                      // v = 20 2 10 7
	let s = a.x * 1000.0 + b.z * 100.0 + c.z * 10.0 + v.x + v.z + v.:q; // 4000+200+60+37
	let _o = s;
}
"#,
	);
	for op in [
		"OpTypeVector",
		"OpTypeMatrix",
		"OpMatrixTimesVector",
		"OpMatrixTimesMatrix",
		"OpTranspose",
		"OpDot",
		"Normalize",
		"Reflect",
		"Cross",
	] {
		assert!(
			dis.contains(op),
			"expected `{op}` in the disassembly:\n{dis}"
		);
	}
}


#[test]
fn spirv_gpu_ggx_schlick() {
	let env = ShaderTestEnv::new("gpu_ggx");
	let dis = env.compile_validate_disasm(
		r#"
use core::gpu::*;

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

![compute]
pub fun cs_main() {
	let n = vec3::new(0.0, 1.0, 0.0);
	let l = vec3::new(1.0, 1.0, 0.0).normalize();
	let v = vec3::new(-1.0, 1.0, 0.0).normalize();
	let h = (l + v).normalize();
	let d = ggx(n, h, 0.5);                          // 5.093
	let f = schlick(vec3::splat(0.04), v.dot(h));    // 0.0421
	let _o = d + f.:g;
}
"#,
	);
	assert!(dis.contains("Normalize"), "expected `Normalize`:\n{dis}");
}

#[test]
fn spirv_stage_io_entry_points() {
	let env = ShaderTestEnv::new("stage_io");
	let dis = env.compile_validate_disasm(
		r#"
use core::gpu::*;

![layout: std430]
struct Push { pub tint: vec4; pub scale: f32; }

![layout: std430]
struct Other { pub offset: vec2; }

struct VsOut {
	![builtin: position] pub pos: vec4;
	![loc = 0] pub uv: vec2;
	![loc = 1, flat] pub id: u32;
}

![vertex]
pub fun vs_main(![builtin: vertex_index] vid: u32, ![push_constant] pc: Push) -> VsOut {
	let x = (vid & 1) as f32;
	VsOut { pos: vec4::new(x, 0.0, 0.0, 1.0) * pc.scale, uv: vec2::new(x, 0.0), id: vid }
}

![fragment]
pub fun fs_main(![loc = 0] uv: vec2, ![loc = 1, flat] id: u32, ![push_constant] pc: Other) -> ![loc = 0] vec4 {
	vec4::new(uv.x + pc.offset.x, uv.y, id as f32, 1.0)
}

![compute(64, 2)]
pub fun cs_main(![builtin: global_invocation_id] gid: uvec3) { }
"#,
	);
	for needle in [
		"OpEntryPoint Vertex",
		"OpEntryPoint Fragment",
		"OpEntryPoint GLCompute",
		"LocalSize 64 2 1",
		"OriginUpperLeft",
		"BuiltIn VertexIndex",
		"BuiltIn Position",
		"BuiltIn GlobalInvocationId",
		"Location 1",
		"Flat",
		"Block",
		"OpCopyLogical",
	] {
		assert!(dis.contains(needle), "expected `{needle}`:\n{dis}");
	}
	assert!(
		dis.matches(" Block").count() == 2,
		"one Block type per push constant struct:\n{dis}"
	);
}

#[test]
fn spirv_explicit_layouts() {
	let env = ShaderTestEnv::new("explicit_layouts");
	let dis = env.compile_validate_disasm(
		r#"
use core::gpu::*;

struct Inner { pub a: f32; pub b: vec3; }

![layout: std140]
![matrix: row_major]
struct P140 { pub s: f32; pub v: vec3; pub arr: [f32; 2]; pub ms: [mat2; 2]; pub m: mat3; pub i: Inner; pub w: vec2; }

struct FsOut {
	![loc = 0] pub color: vec4;
	![builtin: frag_depth] pub depth: f32;
}

var COUNT: u32 = 3;

![fragment]
pub fun fs_main(![builtin: frag_coord] fc: vec4, ![push_constant] pc: P140) -> FsOut {
	FsOut { color: vec4::new(fc.x * pc.s, pc.w.y, pc.i.a, COUNT as f32), depth: 0.5 }
}
"#,
	);
	let offsets: Vec<&str> = dis
		.lines()
		.filter(|l| l.contains("OpMemberDecorate") && l.contains("Offset"))
		.map(|l| l.rsplit(' ').next().unwrap())
		.collect();
	// Inner (0, 16), then P140
	assert_eq!(
		offsets,
		["0", "16", "0", "16", "32", "64", "128", "176", "208"],
		"std140 offsets:\n{dis}"
	);
	for needle in [
		"ArrayStride 16",
		"ArrayStride 32",
		"RowMajor",
		"MatrixStride 16",
		"DepthReplacing",
		"BuiltIn FragDepth",
	] {
		assert!(dis.contains(needle), "expected `{needle}`:\n{dis}");
	}
	let entry = dis.lines().find(|l| l.contains("OpEntryPoint")).unwrap();
	assert_eq!(
		entry.split_whitespace().count(),
		9,
		"the interface lists the four pipeline variables and the global:\n{entry}"
	);
}

#[test]
fn spirv_scalar_layout_and_invariant() {
	let env = ShaderTestEnv::new("scalar_layout");
	let dis = env.compile_validate_disasm_with(
		r#"
use core::gpu::*;

![layout: scalar]
struct PS { pub a: f32; pub v: vec3; pub b: f32; }

![vertex]
pub fun vs_main(![push_constant] pc: PS) -> ![builtin: position, invariant] vec4 {
	vec4::new(pc.v.x, pc.a, pc.b, 1.0)
}
"#,
		&["--scalar-block-layout"],
	);
	let offsets: Vec<&str> = dis
		.lines()
		.filter(|l| l.contains("OpMemberDecorate") && l.contains("Offset"))
		.map(|l| l.rsplit(' ').next().unwrap())
		.collect();
	assert_eq!(offsets, ["0", "4", "16"], "scalar offsets:\n{dis}");
	assert!(dis.contains("Invariant"), "expected `Invariant`:\n{dis}");
}

#[test]
fn spirv_stage_io_errors() {
	let env = ShaderTestEnv::new("stage_io_errors");
	env.compile_err("![compute] pub fun a(x: u32) {}", "E0067");
	env.compile_err("pub fun a(![loc = 0] x: u32) -> u32 { x }", "E0065");
	env.compile_err(
		"![fragment] pub fun a(![loc = 0] x: f32) -> f32 { x }",
		"E0068",
	);
	env.compile_err(
		"struct O { ![loc = 0] pub a: f32; pub b: f32; }\n![fragment] pub fun a() -> O { O { a: 1.0, b: 2.0 } }",
		"E0068",
	);
	env.compile_err("![compute] pub fun a(![builtin: nope] x: u32) {}", "E0064");
	env.compile_err("![compute(1, 2, 3, 4)] pub fun a() {}", "E0063");
	env.compile_err("![compute] pub fun a(![loc] x: u32) {}", "E0063");
	env.compile_err(
		"![fragment] pub fun a(![loc = 0, push_constant] x: f32) {}",
		"E0066",
	);
	env.compile_err("![layout: std999] struct S { pub a: f32; }", "E0003");
}

#[test]
fn spirv_stage_builtins_and_derivatives() {
	let env = ShaderTestEnv::new("stage_builtins");
	let dis = env.compile_validate_disasm(
		r#"
use core::gpu::*;

fun helper() -> f32 { (vertex_id() + instance_id()) as f32 }

![vertex]
pub fun vs_main(![builtin: vertex_index] vid: u32) -> ![builtin: position] vec4 {
	vec4::new(vid as f32, helper(), 0.0, 1.0)
}

![fragment]
pub fun fs_main(![loc = 0] uv: vec2) -> ![loc = 0] vec4 {
	let fc = frag_coord();
	let w = uv.fwidth();
	if fc.x.dpdx() + uv.y.dpdy() > 1.0 { discard(); }
	if front_facing() { discard(); }
	vec4::new(w.x, w.y, fc.z, 1.0)
}

![compute(8, 8)]
pub fun cs_main() {
	let g = global_invocation_id();
	let l = local_invocation_id();
	let _i = local_invocation_index() + workgroup_id().x + num_workgroups().y + g.x + l.y;
}
"#,
	);
	for needle in [
		"OpCapability DemoteToHelperInvocation",
		"OpDemoteToHelperInvocation",
		"OpFwidth",
		"OpDPdx",
		"OpDPdy",
		"BuiltIn InstanceIndex",
		"BuiltIn FragCoord",
		"BuiltIn FrontFacing",
		"BuiltIn GlobalInvocationId",
		"BuiltIn LocalInvocationId",
		"BuiltIn LocalInvocationIndex",
		"BuiltIn WorkgroupId",
		"BuiltIn NumWorkgroups",
		"LocalSize 8 8 1",
	] {
		assert!(dis.contains(needle), "expected `{needle}`:\n{dis}");
	}
	assert_eq!(
		dis.matches("BuiltIn VertexIndex").count(),
		1,
		"the parameter and `vertex_id()` share one variable:\n{dis}"
	);
}

#[test]
fn spirv_fullscreen_triangle_and_sky() {
	let env = ShaderTestEnv::new("fullscreen_sky");
	env.compile_and_validate(
		r#"
use core::gpu::*;

![layout: std430]
struct Sky { pub sun: vec4; pub zenith: vec4; pub horizon: vec4; pub inv_view_proj: mat4; }

struct VsOut {
	![builtin: position, invariant] pub pos: vec4;
	![loc = 0, no_perspective] pub uv: vec2;
}

![vertex]
pub fun fullscreen() -> VsOut {
	let id = vertex_id();
	let uv = vec2::new(((id << 1) & 2) as f32, (id & 2) as f32);
	VsOut { pos: vec4::new(uv.x * 2.0 - 1.0, uv.y * 2.0 - 1.0, 0.0, 1.0), uv: uv }
}

struct FsOut {
	![loc = 0] pub color: vec4;
	![builtin: frag_depth] pub depth: f32;
}

![fragment]
pub fun sky(![loc = 0, no_perspective] uv: vec2, ![push_constant] p: Sky) -> FsOut {
	let ndc = vec4::new(uv.x * 2.0 - 1.0, uv.y * 2.0 - 1.0, 1.0, 1.0);
	let world = p.inv_view_proj * ndc;
	let dir = vec3::new(world.x, world.y, world.z).normalize();
	let t = dir.y.max(0.0);
	let sun = vec3::new(p.sun.x, p.sun.y, p.sun.z).normalize();
	let glow = dir.dot(sun).max(0.0);
	let c = p.horizon * (1.0 - t) + p.zenith * t + vec4::splat(glow * glow * glow);
	FsOut { color: c, depth: 1.0 }
}
"#,
	);
}

#[test]
fn spirv_stage_rule_errors() {
	let env = ShaderTestEnv::new("stage_rule_errors");
	let p = "use core::gpu::*;\n";
	let cases = [
		(
			"fun h() -> u32 { vertex_id() }\n![fragment] pub fun a() -> ![loc = 0] vec4 { let _x = h(); vec4::splat(1.0) }",
			"E0069",
		),
		(
			"![vertex] pub fun a() -> ![builtin: position] vec4 { discard(); vec4::splat(1.0) }",
			"E0069",
		),
		(
			"![compute] pub fun a() { let v: f32 = 1.0; let _x = v.fwidth(); }",
			"E0069",
		),
		(
			"![fragment] pub fun a(![loc = 0] x: vec2, ![loc = 0] y: vec2) -> ![loc = 0] vec4 { vec4::splat(1.0) }",
			"E006a",
		),
		(
			"![fragment] pub fun a(![loc = 0] x: bool) -> ![loc = 0] vec4 { vec4::splat(1.0) }",
			"E006b",
		),
		(
			"![fragment] pub fun a(![loc = 0] x: u32) -> ![loc = 0] vec4 { vec4::splat(1.0) }",
			"E006b",
		),
		(
			"![vertex] pub fun a(![push_constant] x: f32) -> ![builtin: position] vec4 { vec4::splat(1.0) }",
			"E006b",
		),
		(
			"![fragment] pub fun a(![builtin: vertex_index] x: u32) -> ![loc = 0] vec4 { vec4::splat(1.0) }",
			"E006c",
		),
		(
			"![vertex] pub fun a(![builtin: vertex_index] x: i32) -> ![builtin: position] vec4 { vec4::splat(1.0) }",
			"E006d",
		),
	];
	for (src, code) in cases {
		env.compile_err(&format!("{p}{src}"), code);
	}
}

#[test]
fn spirv_buffer_resources() {
	let env = ShaderTestEnv::new("buffer_resources");
	let dis = env.compile_validate_disasm(
		r#"
use core::gpu::*;
use core::marker::Copy;

struct Particle { pub pos: vec3; pub vel: vec3; pub life: f32; }
impl Particle: Copy {}

struct Sim { pub dt: f32; pub gravity: vec3; }

fun step(parts: &:3 uniq [Particle], i: usize, dt: f32) {
	parts[i].life = parts[i].life - dt;
}

![compute(64)]
pub fun cs_main(
	![builtin: global_invocation_id] gid: uvec3,
	![group = 0, binding = 0] parts: &uniq [Particle],
	![group = 0, binding = 1] weights: &[f32],
	![group = 1, binding = 0] sim: &Sim,
) {
	let i = gid.x as usize;
	if i < parts.len() {
		let w = weights[i % weights.len()];
		var p = parts[i];
		p.vel = p.vel + sim.gravity * (sim.dt * w);
		p.pos = p.pos + p.vel * sim.dt;
		parts[i] = p;
		step(parts, i, sim.dt);
	}
}
"#,
	);
	for needle in [
		"OpTypeRuntimeArray",
		"ArrayStride 32",
		"ArrayStride 4",
		"Offset 28",
		"DescriptorSet 1",
		"NonWritable",
		"OpArrayLength",
		"OpCopyLogical",
		"StorageBuffer",
		"OpTypePointer Uniform",
	] {
		assert!(dis.contains(needle), "expected `{needle}`:\n{dis}");
	}
	assert_eq!(
		dis.matches("OpFunction ").count(),
		1,
		"`step` is inlined:\n{dis}"
	);
}

#[test]
fn spirv_buffer_resource_errors() {
	let env = ShaderTestEnv::new("buffer_resource_errors");
	env.compile_err(
		"![compute] pub fun a(![group = 0, binding = 0] x: f32) {}",
		"E006b",
	);
}

#[test]
fn spirv_functions_taking_buffers_are_inlined() {
	let env = ShaderTestEnv::new("inline_buffers");
	let dis = env.compile_validate_disasm(
		r#"
use core::gpu::*;

struct Cam { pub scale: f32; pub bias: f32; }

fun scale(c: &:2 Cam) -> f32 { c.scale }

fun pick(c: &:2 Cam, x: f32) -> f32 {
	if x > 1.0 { ret c.bias; }
	if x < 0.0 { ret scale(c); }
	x * scale(c)
}

fun count(parts: &:3 uniq [f32]) -> usize { parts.len() }

fun bump(parts: &:3 uniq [f32], i: usize, c: &:2 Cam) {
	parts[i] = pick(c, parts[i]);
}

![compute(64)]
pub fun cs_main(
	![builtin: global_invocation_id] gid: uvec3,
	![group = 0, binding = 0] parts: &uniq [f32],
	![group = 0, binding = 1] cam: &Cam,
) {
	var i = gid.x as usize;
	while i < count(parts) {
		bump(parts, i, cam);
		i = i + 64;
	}
}
"#,
	);
	assert_eq!(
		dis.matches("OpFunction ").count(),
		1,
		"every helper is inlined:\n{dis}"
	);
	assert!(
		dis.contains("OpPhi"),
		"`pick` returns from three places:\n{dis}"
	);
	assert!(
		!dis.contains("VariablePointers"),
		"no variable pointers:\n{dis}"
	);
}

#[test]
fn spirv_bufptr_device_address() {
	let env = ShaderTestEnv::new("bufptr");
	let dis = env.compile_validate_disasm(
		r#"
use core::gpu::*;
use core::marker::Copy;

struct Particle { pub pos: vec3; pub life: f32; }
impl Particle: Copy {}

struct Push { pub parts: BufPtr<[Particle]>; pub one: BufPtr<Particle>; pub dt: f32; }

![compute(64)]
pub fun cs_main(![builtin: global_invocation_id] gid: uvec3, ![push_constant] pc: Push) {
	let i = gid.x as usize;
	var parts = pc.parts;
	let life = parts[i].life;
	parts[i].life = life - pc.dt;
	parts[i + 1] = parts[i];
	var one = pc.one;
	one.^.pos = parts.^[i].pos;
	var q = BufPtr::<f32>::from_addr(one.addr() + 16);
	q.^ = 2.0;
}
"#,
	);
	for needle in [
		"OpCapability PhysicalStorageBufferAddresses",
		"OpMemoryModel PhysicalStorageBuffer64 GLSL450",
		"OpTypePointer PhysicalStorageBuffer",
		"OpConvertUToPtr",
		"OpConvertPtrToU",
		"Aligned 4",
		"ArrayStride 16",
	] {
		assert!(dis.contains(needle), "expected `{needle}`:\n{dis}");
	}
}

#[test]
fn spirv_bufptr_bits_need_no_int64() {
	let env = ShaderTestEnv::new("bufptr_bits");
	let dis = env.compile_validate_disasm(
		r#"
use core::gpu::*;

struct Push { pub list: BufPtr<[f32]>; pub one: uvec2; }

![compute(64)]
pub fun cs_main(![builtin: global_invocation_id] gid: uvec3, ![push_constant] pc: Push) {
	var list = pc.list;
	if !list.is_null() {
		var one = BufPtr::<f32>::from_bits(pc.one);
		one.^ = list[gid.x as usize];
		list[0] = list.to_bits().y as f32;
	}
}
"#,
	);
	assert!(dis.contains("OpBitcast"), "{dis}");
	for needle in ["Int64", "OpConvertUToPtr", "OpConvertPtrToU"] {
		assert!(!dis.contains(needle), "unexpected `{needle}`:\n{dis}");
	}
}

#[test]
fn spirv_usize_has_32_bits() {
	let env = ShaderTestEnv::new("usize_bits");
	let dis = env.compile_validate_disasm(
		r#"
use core::gpu::*;

let LAST: usize = usize::MAX;
let HALF: isize = isize::MAX;

![compute(1)]
pub fun cs_main(![builtin: global_invocation_id] gid: uvec3, ![push_constant] list: BufPtr<[u32]>) {
	var to = list;
	let i = gid.x as usize;
	if i != LAST { to[i + 1] = to[0] + (core::size_of::<usize>() as u32); }
	if (i as isize) < HALF { to[2] = i as u32; }
}
"#,
	);
	assert!(!dis.contains("OpTypeInt 64"), "{dis}");
	assert!(dis.contains(" 2147483647"), "isize::MAX:\n{dis}");
}

#[test]
fn spirv_usize_literal_that_needs_more_bits_is_rejected() {
	let env = ShaderTestEnv::new("usize_literal");
	let (out, _) = env.run_compile("![compute] pub fun a() { let n: usize = 5000000000; }", &[]);
	assert!(!out.status.success());
}

#[test]
fn spirv_logical_pointer_from_integer_is_rejected() {
	let env = ShaderTestEnv::new("int_to_logical_ptr");
	let (out, _) = env.run_compile(
		"![compute] pub fun a() { let n: u64 = 16; unsafe { let p = n as ^:3 mut f32; p.^ = 1.0; } }",
		&[],
	);
	let stderr = strip_ansi(&String::from_utf8_lossy(&out.stderr));
	assert!(
		!out.status.success() && stderr.contains("only a physical storage buffer pointer"),
		"expected the pointer error:\n{stderr}"
	);
}

#[test]
fn spirv_texture_resources() {
	let env = ShaderTestEnv::new("textures");
	let dis = env.compile_validate_disasm(
		r#"
use core::gpu::*;

fun pass(t: Texture2D) -> Texture2D { t }

![fragment]
pub fun fs_main(
	![group = 0, binding = 0] tex: Texture2D,
	![group = 0, binding = 1] cube: TextureCube,
	![group = 0, binding = 2] smp: Sampler,
	![group = 0, binding = 3] out_img: RWTexture2D<format::rgba8>,
	![group = 1, binding = 0] counts: RWTexture2D<format::r32ui>,
) -> ![loc = 0] vec4 {
	let _t = pass(tex);
	vec4::new(1.0, 0.0, 0.0, 1.0)
}
"#,
	);
	for needle in [
		" 2D 0 0 0 1 Unknown",
		" Cube 0 0 0 1 Unknown",
		" 2D 0 0 0 2 Rgba8",
		" 2D 0 0 0 2 R32ui",
		"OpTypeSampler",
		"UniformConstant",
		"DescriptorSet 1",
	] {
		assert!(dis.contains(needle), "expected `{needle}`:\n{dis}");
	}
}

#[test]
fn spirv_texture_resource_errors() {
	let env = ShaderTestEnv::new("texture_errors");
	env.compile_err(
		"use core::gpu::*;\n![compute] pub fun a(![group = 0, binding = 0] i: RWTexture2D<f32>) {}",
		"E006e",
	);
}

#[test]
fn spirv_bindless_texture_arrays() {
	let env = ShaderTestEnv::new("bindless");
	let dis = env.compile_validate_disasm(
		r#"
use core::gpu::*;

fun pick(texs: &:8 [Texture2D], i: usize) -> Texture2D { texs[i] }

![fragment]
pub fun fs_main(
	![loc = 0, flat] id: u32,
	![group = 0, binding = 0] texs: &[Texture2D],
	![group = 1, binding = 0] four: &[Texture2D; 4],
) -> ![loc = 0] vec4 {
	let _t = texs[id as usize];
	let _u = four[1];
	let _v = pick(texs, 2);
	vec4::new(1.0, 0.0, 0.0, 1.0)
}
"#,
	);
	for needle in [
		"OpCapability RuntimeDescriptorArray",
		"OpTypeRuntimeArray",
		"OpTypeArray",
		"OpTypePointer UniformConstant",
	] {
		assert!(dis.contains(needle), "expected `{needle}`:\n{dis}");
	}
	assert!(
		!dis.contains("ArrayStride"),
		"descriptor arrays have no layout:\n{dis}"
	);

	let (out, _) = env.run_compile(
		"use core::gpu::*;\n![compute] pub fun a(![group = 0, binding = 0] t: &[Texture2D]) { let _n = t.len(); }",
		&[],
	);
	let stderr = strip_ansi(&String::from_utf8_lossy(&out.stderr));
	assert!(
		!out.status.success() && stderr.contains("length of an array of textures"),
		"expected the length error:\n{stderr}"
	);
}

#[test]
fn spirv_nonuniform_indexing() {
	let env = ShaderTestEnv::new("nonuniform");
	let dis = env.compile_validate_disasm(
		r#"
use core::gpu::*;

![fragment]
pub fun fs_main(
	![loc = 0, flat] id: u32,
	![group = 0, binding = 0] texs: &[Texture2D],
	![group = 0, binding = 1] imgs: &[RWTexture2D<format::rgba8>],
	![group = 1, binding = 0] data: &[f32],
) -> ![loc = 0] vec4 {
	let _t = texs[id.nonuniform() as usize];
	let _u = imgs[(id as usize).nonuniform()];
	let x = data[(id as usize).nonuniform()];
	vec4::new(x, 0.0, 0.0, 1.0)
}
"#,
	);
	for needle in [
		"OpCapability ShaderNonUniform",
		"OpCapability SampledImageArrayNonUniformIndexing",
		"OpCapability StorageImageArrayNonUniformIndexing",
		"OpCapability StorageBufferArrayNonUniformIndexing",
		"NonUniform",
	] {
		assert!(dis.contains(needle), "expected `{needle}`:\n{dis}");
	}
}

#[test]
fn spirv_texture_methods() {
	let env = ShaderTestEnv::new("texture_methods");
	let dis = env.compile_validate_disasm(
		r#"
use core::gpu::*;

![fragment]
pub fun fs_main(
	![loc = 0] uv: vec2,
	![group = 0, binding = 0] tex: Texture2D,
	![group = 0, binding = 1] sky: TextureCube,
	![group = 0, binding = 2] raw: Texture2D,
	![group = 0, binding = 3] shadow: Texture2D,
	![group = 0, binding = 4] smp: Sampler,
) -> ![loc = 0] vec4 {
	let a = tex.sample(smp, uv);
	let b = tex.sample_lod(smp, uv, 0.0);
	let c = tex.sample_lod_offset(smp, uv, 1.0, ivec2 { x: 1, y: 0 });
	let d = tex.sample_grad(smp, uv, uv.dpdx(), uv.dpdy());
	let e = tex.gather(smp, uv, 1);
	let f = tex.fetch(ivec2 { x: 3, y: 4 }, 0);
	let s = tex.size(0);
	let g = sky.sample(smp, vec3::new(0.0, 1.0, 0.0));
	let h = raw.fetch(ivec2 { x: 0, y: 0 }, 0);
	let k = shadow.sample_cmp(smp, uv, 0.5);
	let w = s.x as f32;
	a + b + c + d + e + f + g + h + vec4::new(k, w, 0.0, 0.0)
}

![compute(8, 8)]
pub fun cs_main(
	![builtin: global_invocation_id] gid: uvec3,
	![group = 0, binding = 0] src: Texture2D,
	![group = 0, binding = 1] smp: Sampler,
	![group = 0, binding = 2] dst: RWTexture2D<format::rgba8>,
	![group = 0, binding = 3] counts: RWTexture2D<format::r32ui>,
) {
	let p = ivec2 { x: gid.x as i32, y: gid.y as i32 };
	let size = dst.size();
	let v = src.sample_lod(smp, vec2::new(0.5, 0.5), 0.0);
	dst.store(p, v + dst.load(p));
	let n = counts.load(p);
	counts.store(p, n + n);
	let _w = size.x;
}
"#,
	);
	for needle in [
		"OpImageSampleImplicitLod",
		"Lod|ConstOffset",
		"Grad",
		"OpImageSampleDrefImplicitLod",
		"OpImageGather",
		"OpImageFetch",
		"OpImageQuerySizeLod",
		"OpImageQuerySize ",
		"OpImageRead",
		"OpImageWrite",
		"OpCapability ImageQuery",
	] {
		assert!(dis.contains(needle), "expected `{needle}`:\n{dis}");
	}
}

#[test]
fn spirv_volume_textures() {
	let env = ShaderTestEnv::new("volume_textures");
	let dis = env.compile_validate_disasm(include_str!("../../../tests/shaders/volume_textures.qw"));
	for needle in [
		" 3D 0 0 0 1 Unknown",
		" 3D 0 0 0 2 Rgba16f",
		" 3D 0 0 0 2 R32ui",
		"OpImageSampleExplicitLod",
		"OpImageFetch",
		"OpImageQuerySizeLod",
		"OpImageWrite",
	] {
		assert!(dis.contains(needle), "expected `{needle}`:\n{dis}");
	}
	env.compile_err(
		"use core::gpu::*;\n![compute] pub fun a(![group = 0, binding = 0] i: RWTexture3D<f32>) {}",
		"E006e",
	);
}

#[test]
fn spirv_texture_method_errors() {
	let env = ShaderTestEnv::new("texture_method_errors");
	env.compile_err(
		"use core::gpu::*;\n![compute] pub fun a(![group = 0, binding = 0] t: Texture2D, ![group = 0, binding = 1] s: Sampler) { let _c = t.sample(s, vec2::new(0.5, 0.5)); }",
		"E0069",
	);
	for call in [
		"let o = ivec2 { x: 1, y: 0 }; let _c = t.sample_lod_offset(s, vec2::new(0.5, 0.5), 0.0, o);",
		"let c = 1; let _c = t.gather(s, vec2::new(0.5, 0.5), c);",
	] {
		let src = format!(
			"use core::gpu::*;\n![compute] pub fun a(![group = 0, binding = 0] t: Texture2D, ![group = 0, binding = 1] s: Sampler) {{ {call} }}"
		);
		env.compile_err(&src, "E00b7");
	}
}


// Reference shaders (`tests/shaders`)

/// Compiles and validates the reference shader `name`, and checks its disassembly for `needles`.
fn reference_shader(name: &str, src: &str, needles: &[&str]) {
	let env = ShaderTestEnv::new(name);
	let dis = env.compile_validate_disasm(src);
	for needle in needles {
		assert!(dis.contains(needle), "{name}: expected `{needle}`:\n{dis}");
	}
}

#[test]
fn reference_fullscreen() {
	reference_shader(
		"fullscreen",
		include_str!("../../../tests/shaders/fullscreen.qw"),
		&[
			"OpEntryPoint Vertex",
			"BuiltIn VertexIndex",
			"BuiltIn Position",
		],
	);
}

#[test]
fn reference_fullscreen_blit() {
	reference_shader(
		"fullscreen_blit",
		include_str!("../../../tests/shaders/fullscreen_blit.qw"),
		&[
			"OpEntryPoint Fragment",
			"OpCapability RuntimeDescriptorArray",
			"NonUniform",
			"OpImageSampleImplicitLod",
			"PushConstant",
		],
	);
}

#[test]
fn reference_debug_grid() {
	reference_shader(
		"debug_grid",
		include_str!("../../../tests/shaders/debug_grid.qw"),
		&[
			"OpMemoryModel PhysicalStorageBuffer64",
			"RowMajor",
			"OpFwidth",
			"OpDemoteToHelperInvocation",
			"BuiltIn FragDepth",
			"DepthReplacing",
		],
	);
}

#[test]
fn reference_skybox() {
	reference_shader(
		"skybox",
		include_str!("../../../tests/shaders/skybox.qw"),
		&[
			"OpEntryPoint Vertex",
			"OpEntryPoint Fragment",
			" Cube 0 0 0 1 Unknown",
			"OpImageSampleExplicitLod",
			"OpMatrixTimesVector",
		],
	);
}

#[test]
fn reference_pbr_vert() {
	reference_shader(
		"pbr_vert",
		include_str!("../../../tests/shaders/pbr_vert.qw"),
		&[
			"BuiltIn InstanceIndex",
			"Invariant",
			"OpLoopMerge",
			"MatrixStride 16",
			"ColMajor",
			"OpTypePointer PhysicalStorageBuffer",
		],
	);
}

#[test]
fn reference_pbr_frag() {
	reference_shader(
		"pbr_frag",
		include_str!("../../../tests/shaders/pbr_frag.qw"),
		&[
			"BuiltIn FragCoord",
			"OpImageGather",
			"OpImageFetch",
			"OpImageQuerySizeLod",
			"OpImageSampleExplicitLod",
			"OpFwidth",
			"NonUniform",
			"OpLoopMerge",
			"OpCapability ImageQuery",
		],
	);
}

#[test]
fn reference_smaa() {
	reference_shader(
		"smaa",
		include_str!("../../../tests/shaders/smaa.qw"),
		&[
			"OpEntryPoint Fragment",
			"ConstOffset",
			"OpDemoteToHelperInvocation",
			"OpLoopMerge",
		],
	);
}

#[test]
fn spirv_workgroup_memory() {
	let env = ShaderTestEnv::new("workgroup_memory");
	let dis = env.compile_validate_disasm(
		r#"
use core::gpu::*;

![workgroup] var tile: [u32; 64];

![compute(64)]
pub fun cs_main(
	![builtin: local_invocation_index] li: u32,
	![group = 0, binding = 0] out: &uniq [u32],
) {
	tile[li as usize] = li;
	barrier();
	out[li as usize] = tile[(63 - li) as usize];
}
"#,
	);
	for needle in ["OpTypePointer Workgroup", "OpControlBarrier"] {
		assert!(dis.contains(needle), "expected `{needle}`:\n{dis}");
	}
}

#[test]
fn spirv_atomics() {
	let env = ShaderTestEnv::new("atomics");
	let dis = env.compile_validate_disasm(
		r#"
use core::gpu::*;

![workgroup] var hist: [u32; 16];

struct Push { pub counts: BufPtr<[u32]>; }

![compute(64)]
pub fun cs_main(
	![builtin: local_invocation_index] li: u32,
	![push_constant] push: Push,
	![group = 0, binding = 0] data: &uniq [i32],
) {
	if li < 16 {
		hist[li as usize].atomic_store(0);
	}
	barrier();
	let v = data[li as usize];
	hist[(v as u32 % 16) as usize].atomic_add(1);
	data[0].atomic_min(v);
	data[1].atomic_max(v);
	data[2].atomic_compare_exchange(0, v);
	storage_barrier();
	var counts = push.counts;
	if li < 16 {
		counts[li as usize].atomic_add(hist[li as usize].atomic_load());
	}
}
"#,
	);
	for needle in [
		"OpAtomicStore",
		"OpAtomicIAdd",
		"OpAtomicSMin",
		"OpAtomicSMax",
		"OpAtomicCompareExchange",
		"OpAtomicLoad",
	] {
		assert!(dis.contains(needle), "expected `{needle}`:\n{dis}");
	}
}

#[test]
fn spirv_subgroup_ops() {
	let env = ShaderTestEnv::new("subgroup_ops");
	let dis = env.compile_validate_disasm(
		r#"
use core::gpu::*;

![compute(64)]
pub fun cs_main(
	![builtin: local_invocation_index] li: u32,
	![group = 0, binding = 0] data: &uniq [f32],
) {
	let v = data[li as usize];
	let sum = v.subgroup_add();
	let hi = v.subgroup_max();
	let first = v.subgroup_broadcast_first();
	let next = v.subgroup_shuffle((subgroup_invocation_id() + 1) % subgroup_size());
	if (v > 0.0).subgroup_any() && subgroup_elect() {
		data[li as usize] = sum + hi + first + next;
	}
}
"#,
	);
	for needle in [
		"OpCapability GroupNonUniformArithmetic",
		"OpCapability GroupNonUniformVote",
		"OpCapability GroupNonUniformBallot",
		"OpCapability GroupNonUniformShuffle",
		"OpGroupNonUniformFAdd",
		"OpGroupNonUniformElect",
		"BuiltIn SubgroupSize",
	] {
		assert!(dis.contains(needle), "expected `{needle}`:\n{dis}");
	}
}

#[test]
fn spirv_compute_extras_errors() {
	let env = ShaderTestEnv::new("compute_extras_errors");
	for (src, code) in [
		(
			"use core::gpu::*;\n![fragment] pub fun f() -> ![loc = 0] vec4 { barrier(); vec4::splat(0.0) }",
			"E0069",
		),
		(
			"use core::gpu::*;\n![workgroup] var t: [u32; 4];\n![fragment] pub fun f() -> ![loc = 0] vec4 { vec4::splat(t[0] as f32) }",
			"E0069",
		),
		("![workgroup] var t: [u32; 4] = [0, 0, 0, 0];", "E006f"),
		("![workgroup] let t: [u32; 4];", "E006f"),
		("var t: u32;", "E0070"),
	] {
		env.compile_err(src, code);
	}
}

#[test]
fn reference_luminance_histogram() {
	reference_shader(
		"luminance_histogram",
		include_str!("../../../tests/shaders/luminance_histogram.qw"),
		&[
			"OpEntryPoint GLCompute",
			"OpTypePointer Workgroup",
			"OpControlBarrier",
			"OpAtomicIAdd",
			"OpTypePointer PhysicalStorageBuffer",
			"NonUniform",
		],
	);
}

#[test]
fn reference_luminance_avg() {
	reference_shader(
		"luminance_avg",
		include_str!("../../../tests/shaders/luminance_avg.qw"),
		&[
			"OpEntryPoint GLCompute",
			"OpTypePointer Workgroup",
			"OpControlBarrier",
			"OpLoopMerge",
		],
	);
}

#[test]
fn spirv_sequence_literal_vectors() {
	let env = ShaderTestEnv::new("sequence_literal_vectors");
	let disasm = env.compile_validate_disasm(
		r#"
![compute]
pub fun cs_main() {
	var x: f32 = 1.0;
	let v: [f32 * 4] = [x, 2.0; 2];
	var w: [f32 * 4] = [1.0; 4];
	w = v;
	let a = [x + 1.0, x; 2];
	x = a[3];
}
"#,
	);
	assert!(disasm.contains("OpCompositeConstruct"), "{disasm}");
	assert!(disasm.contains("OpConstantComposite"), "{disasm}");
}

#[test]
fn spirv_generic_requirements() {
	let env = ShaderTestEnv::new("generic_requirements");
	let disasm = env.compile_validate_disasm(
		r#"
use core::gpu::*;
use core::ops::*;
use core::marker::Copy;

pub trait Scale { fun scale(&self, by: f32) -> f32; }
struct S { k: f32; }
impl S: Scale { fun scale(&self, by: f32) -> f32 { self.k * by } }

generic<T> reqs T: Scale { pub fun apply(x: &T, by: f32) -> f32 { x.scale(by) } }
generic<T> reqs T: Copy + Add(self, T) -> T { pub fun twice(x: T) -> T { x + x } }

![compute]
pub fun cs_main() {
	let s = S { k: 2.0 };
	var x: f32 = 1.0;
	x = apply::<S>(s.&, x) + twice::<f32>(x);
	let v = twice::<vec2<f32>>(vec2::<f32> { x: x, y: x });
	x = v.x;
}
"#,
	);
	assert!(disasm.contains("OpFAdd"), "{disasm}");
}

#[test]
fn spirv_closures() {
	let env = ShaderTestEnv::new("closures");
	env.compile_and_validate(
		r#"
![compute]
pub fun cs_main() {
	let f: fun(i32) -> i32 = |x| x + 1;
	let _r = f(3);
}
"#,
	);
	env.compile_err(
		r#"
![compute]
pub fun cs_main() {
	let n = 3;
	let f = |x: i32| x + n;
	let _r = f(3);
}
"#,
		"E0069",
	);
}

#[test]
fn spirv_method_of_a_field() {
	let env = ShaderTestEnv::new("method_of_a_field");
	env.compile_and_validate(
		r#"
use core::gpu::*;

![layout: std430]
pub struct Params { pub intensity: f32; pub k: f32; }
![layout: std430]
pub struct Push { pub time: f32; pub params: BufPtr<Params>; }

struct In { v: f32; }
impl In {
	fun get(&self) -> f32 { self.v }
	fun set(&uniq self, v: f32) { self.v = v; }
	fun twice(&self) -> f32 { self.get() + self.get() }
}
struct Out { a: In; b: In; }

![fragment]
pub fun main(![loc = 0] uv: vec2, ![push_constant] pc: Push) -> ![loc = 0] vec4 {
	var o = Out { a: In { v: uv.x }, b: In { v: 1.0 } };
	o.b.set(o.a.twice());
	vec4::new(pc.params.^.intensity, pc.params.^.k, o.b.get(), pc.time)
}
"#,
	);
}

#[test]
fn spirv_descriptor_arrays_in_functions() {
	let env = ShaderTestEnv::new("descriptor_arrays");
	let asm = env.compile_validate_disasm_with(
		include_str!("../../../tests/shaders/descriptor_arrays.qw"),
		&["--scalar-block-layout"],
	);
	let mut sampled = 0;
	for line in asm.lines().filter(|line| line.contains("OpSampledImage ")) {
		let word = line.trim().split(' ').next().unwrap();
		assert!(
			asm.contains(&format!("OpDecorate {word} NonUniform")),
			"{word} is not marked:\n{asm}"
		);
		sampled += 1;
	}
	assert_eq!(sampled, 2, "{asm}");
}

/// A shader leaves only the innermost loop at once; `break` and `continue` of an outer one go
/// through the end of each loop on the way.
#[test]
fn spirv_jumps_to_outer_loops() {
	let env = ShaderTestEnv::new("outer_loops");
	let asm = env.compile_validate_disasm_with(
		include_str!("../../../tests/shaders/outer_loops.qw"),
		&["--scalar-block-layout"],
	);
	assert_eq!(asm.matches("OpLoopMerge").count(), 3, "{asm}");
}

#[test]
fn spirv_optimized() {
	let env = ShaderTestEnv::new("optimized");
	let src = r#"
use core::gpu::*;

struct Sum { pub total: f32; pub count: u32; }
impl Sum {
	fun add(&uniq self, x: f32) { self.total = self.total + x; self.count = self.count + 1; }
	fun mean(&self) -> f32 { if self.count == 0 { ret 0.0; } self.total / (self.count as f32) }
}

![compute(64)]
pub fun cs_main(
	![builtin: global_invocation_id] gid: uvec3,
	![group = 0, binding = 0] data: &uniq [f32],
) {
	var sum = Sum { total: 0.0, count: 0 };
	for i in 0..8 {
		if i == 3 { continue; }
		sum.add(data[i]);
	}
	data[gid.x as usize] = sum.mean() * (2.0 - 1.0);
}
"#;
	let dis = |level: &str| {
		let (out, spv) = env.run_compile(src, &[level, "--dump", "target"]);
		assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
		assert_spirv_valid(&spv);
		strip_ansi(&String::from_utf8_lossy(&out.stderr))
	};
	let (plain, small) = (dis("-O0"), dis("-O1"));
	let is_variable = |line: &str| line.contains("OpVariable") && line.contains(" Function");
	assert!(plain.lines().any(is_variable) && plain.contains("OpFMul"), "{plain}");
	assert!(!small.lines().any(is_variable), "a variable is left:\n{small}");
	assert!(!small.contains("OpFunctionCall"), "a call is left:\n{small}");
	assert!(!small.contains("OpFMul"), "a product with 1.0 is left:\n{small}");
	assert!(small.contains("OpPhi"), "the sum is a value:\n{small}");
	assert!(small.len() < plain.len() / 2, "{small}");
}
