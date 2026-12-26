// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın

//! End-to-end tests for the HLSL SM 6.6 / DirectX shader backend (`hlsl-unknown-directx`).

use std::{
	fs,
	path::PathBuf,
	process::Command,
	sync::atomic::{AtomicU64, Ordering},
};


const HLSL_TRIPLE: &str = "hlsl-unknown-directx";
const CORE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../libs/core");

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);


fn has_dxc() -> bool {
	let found = Command::new("dxc").arg("--version").output().is_ok();
	assert!(
		found || std::env::var_os("CI").is_none(),
		"dxc is required on CI for DXIL tests"
	);
	found
}


struct HlslTestEnv {
	dir: PathBuf,
}

impl HlslTestEnv {
	fn new(name: &str) -> Self {
		let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
		let dir = std::env::temp_dir().join(format!("qw_hlsl_e2e_{name}_{}_{id}", std::process::id()));
		let _ = fs::remove_dir_all(&dir);
		fs::create_dir_all(&dir).expect("failed to create temp test dir");
		Self { dir }
	}

	/// The HLSL at `-O0`, once DXC has taken that of `-O2`.
	fn compile(&self, src: &str) -> String {
		if has_dxc() {
			self.compile_dxil_at("-O2", src);
		}
		let main_path = self.dir.join("main.qw");
		fs::write(&main_path, src).expect("failed to write source file");
		let outdir = self.dir.join("out");
		fs::create_dir_all(&outdir).unwrap();
		let hlsl_path = self.dir.join("main.hlsl");

		let out = Command::new(env!("CARGO_BIN_EXE_qw"))
			.env("QW_CORE", CORE_DIR)
			.args([
				"compile",
				"--path",
				main_path.to_str().unwrap(),
				"--outdir",
				outdir.to_str().unwrap(),
				"--target",
				HLSL_TRIPLE,
				"-o",
				hlsl_path.to_str().unwrap(),
			])
			.output()
			.expect("failed to invoke qw");

		if !out.status.success() {
			panic!(
				"HLSL compilation failed.\nstdout:\n{}\nstderr:\n{}",
				String::from_utf8_lossy(&out.stdout),
				String::from_utf8_lossy(&out.stderr)
			);
		}
		fs::read_to_string(&hlsl_path).expect("failed to read main.hlsl")
	}

	/// The DXIL of each entry point.
	fn compile_dxil(&self, src: &str) -> Vec<(String, Vec<u8>)> {
		self.compile_dxil_at("-O2", src);
		self.compile_dxil_at("-O0", src)
	}

	fn compile_dxil_at(&self, level: &str, src: &str) -> Vec<(String, Vec<u8>)> {
		let main_path = self.dir.join("main.qw");
		fs::write(&main_path, src).expect("failed to write source file");
		let outdir = self.dir.join("out_dxil");
		fs::create_dir_all(&outdir).unwrap();

		let out = Command::new(env!("CARGO_BIN_EXE_qw"))
			.env("QW_CORE", CORE_DIR)
			.args([
				"compile",
				level,
				"--target",
				"dxil-unknown-directx",
				"--path",
			])
			.arg(&main_path)
			.arg("--outdir")
			.arg(&outdir)
			.output()
			.expect("failed to invoke qw");

		if !out.status.success() {
			panic!(
				"DXIL compilation failed at {level}.\nstdout:\n{}\nstderr:\n{}",
				String::from_utf8_lossy(&out.stdout),
				String::from_utf8_lossy(&out.stderr)
			);
		}
		let mut files: Vec<(String, Vec<u8>)> = (fs::read_dir(&outdir).unwrap().flatten())
			.filter_map(|file| {
				let name = file.file_name().into_string().unwrap();
				let entry = name.strip_prefix("out.")?.strip_suffix(".dxil")?;
				Some((entry.to_string(), fs::read(file.path()).unwrap()))
			})
			.collect();
		files.sort();
		for (entry, dxil) in &files {
			assert!(
				dxil.starts_with(b"DXBC"),
				"{entry}: no DXBC container magic"
			);
		}
		assert!(!files.is_empty(), "no DXIL");
		files
	}
}

impl Drop for HlslTestEnv {
	fn drop(&mut self) {
		let _ = fs::remove_dir_all(&self.dir);
	}
}


#[test]
fn hlsl_bda_and_bindless_textures() {
	let env = HlslTestEnv::new("bda_bindless");
	let hlsl = env.compile(
		r#"
use core::gpu::*;
use core::marker::Copy;

![layout: scalar]
struct Data {
	pub color: vec4;
}

impl Data: Copy {}

![layout: scalar]
struct Push {
	pub data_ptr: BufPtr<Data>;
	pub tex_id: u32;
	pub smp_id: u32;
}

![fragment]
pub fun fs_main(
	![loc = 0] uv: vec2,
	![push_constant] pc: Push,
	![group = 0, binding = 0] textures: &[Texture2D],
	![group = 0, binding = 2] samplers: &[Sampler],
) -> ![loc = 0] vec4 {
	let d = pc.data_ptr.^;
	let t = textures[pc.tex_id.nonuniform() as usize];
	let s = samplers[pc.smp_id as usize];
	let c = t.sample(s, uv);
	vec4::new(c.x * d.color.x, c.y * d.color.y, c.z * d.color.z, c.w)
}
"#,
	);
	for needle in [
		"cbuffer _qw_pc : register(b0, space0)",
		"uint64_t",
		"ptr >> 32",
		"ptr & 0xFFFFFFFFu",
		"ByteAddressBuffer",
		"ResourceDescriptorHeap[NonUniformResourceIndex(",
		"SamplerDescriptorHeap[",
		".Sample(",
		"SV_Target0",
	] {
		assert!(
			hlsl.contains(needle),
			"expected `{needle}` in HLSL:\n{hlsl}"
		);
	}
}

#[test]
fn hlsl_local_matrix_column_access() {
	let env = HlslTestEnv::new("mat_column");
	let hlsl = env.compile(
		r#"
use core::gpu::*;

![layout: scalar]
struct Push {
	pub m_ptr: BufPtr<mat4>;
}

fun mul_cols(m: mat4, v: vec4) -> vec4 {
	vec4::new(m.c0.dot(v), m.c1.dot(v), m.c2.dot(v), m.c3.dot(v))
}

![vertex]
pub fun vs_main(![push_constant] pc: Push) -> ![builtin: position] vec4 {
	let m = pc.m_ptr.^;
	mul_cols(m, vec4::new(1.0, 2.0, 3.0, 1.0))
}
"#,
	);
	// HLSL matrices are `M[row][col]`, so `m[i]` is a row; columns must use component swizzles.
	for needle in [
		"._m00_m10_m20_m30",
		"._m01_m11_m21_m31",
		"._m02_m12_m22_m32",
		"._m03_m13_m23_m33",
	] {
		assert!(
			hlsl.contains(needle),
			"expected `{needle}` in HLSL:\n{hlsl}"
		);
	}
}

/// Memory has the same layout as in SPIR-V: std430 where a struct says nothing.
#[test]
fn hlsl_default_layout_is_std430() {
	let env = HlslTestEnv::new("default_layout");
	let hlsl = env.compile(
		r#"
use core::gpu::*;

struct Inner { pub a: f32; pub b: vec3; }
![layout: scalar]
struct Push { pub p: BufPtr<Inner>; }

![vertex]
pub fun vs_main(![push_constant] pc: Push) -> ![builtin: position] vec4 {
	vec4::splat(pc.p.b.x)
}
"#,
	);
	assert!(hlsl.contains("+ 16ULL"), "{hlsl}");
}

#[test]
fn hlsl_vertex_and_instance_index_include_draw_base() {
	let src = r#"
use core::gpu::*;

![layout: scalar]
struct Push {
	pub data: BufPtr<[vec4]>;
}

![vertex]
pub fun vs_main(
	![push_constant] pc: Push,
	![builtin: vertex_index] vid: u32,
	![builtin: instance_index] iid: u32,
) -> ![builtin: position] vec4 {
	let buf = pc.data;
	buf[(vid + iid) as usize]
}
"#;
	let env = HlslTestEnv::new("draw_base");
	let hlsl = env.compile(src);
	// D3D's SV_VertexID/SV_InstanceID exclude the draw's start offsets; SPIR-V's VertexIndex/InstanceIndex include them.
	for needle in [
		"SV_StartVertexLocation",
		"SV_StartInstanceLocation",
		"(_in.b_VertexIndex + uint(_in.b_VertexIndex_start))",
		"(_in.b_InstanceIndex + uint(_in.b_InstanceIndex_start))",
	] {
		assert!(
			hlsl.contains(needle),
			"expected `{needle}` in HLSL:\n{hlsl}"
		);
	}
	if has_dxc() {
		env.compile_dxil(src);
	}
}

#[test]
fn hlsl_compute_atomics_and_barriers() {
	let env = HlslTestEnv::new("compute_atomics");
	let hlsl = env.compile(
		r#"
use core::gpu::*;

![layout: scalar]
struct State {
	pub total: u32;
}

![layout: scalar]
struct Push {
	pub state: BufPtr<State>;
}

![workgroup] var local_sum: u32;

![compute(8, 8)]
pub fun cs_main(
	![builtin: local_invocation_index] local_idx: u32,
	![push_constant] pc: Push,
) {
	if local_idx == 0 {
		local_sum = 0;
	}
	barrier();
	local_sum.atomic_add(1);
	barrier();
	if local_idx == 0 {
		var s = pc.state;
		s.^.total.atomic_add(local_sum);
	}
}
"#,
	);
	for needle in [
		"[numthreads(8, 8, 1)]",
		"groupshared uint",
		"GroupMemoryBarrierWithGroupSync();",
		"InterlockedAdd(",
		"RWByteAddressBuffer",
		"+ 1u",
	] {
		assert!(
			hlsl.contains(needle),
			"expected `{needle}` in HLSL:\n{hlsl}"
		);
	}
}

#[test]
fn hlsl_reference_shaders() {
	let cases = [
		(
			"fullscreen",
			include_str!("../../../tests/shaders/fullscreen.qw"),
		),
		(
			"fullscreen_blit",
			include_str!("../../../tests/shaders/fullscreen_blit.qw"),
		),
		(
			"debug_grid",
			include_str!("../../../tests/shaders/debug_grid.qw"),
		),
		("skybox", include_str!("../../../tests/shaders/skybox.qw")),
		(
			"luminance_histogram",
			include_str!("../../../tests/shaders/luminance_histogram.qw"),
		),
		(
			"luminance_avg",
			include_str!("../../../tests/shaders/luminance_avg.qw"),
		),
		(
			"pbr_vert",
			include_str!("../../../tests/shaders/pbr_vert.qw"),
		),
		(
			"pbr_frag",
			include_str!("../../../tests/shaders/pbr_frag.qw"),
		),
		("smaa", include_str!("../../../tests/shaders/smaa.qw")),
	];
	for (name, src) in cases {
		let env = HlslTestEnv::new(name);
		let hlsl = env.compile(src);
		assert!(!hlsl.is_empty(), "{name}: empty HLSL");
	}
}

#[test]
fn dxil_reference_shaders() {
	if !has_dxc() {
		return;
	}
	let cases = [
		(
			"fullscreen",
			include_str!("../../../tests/shaders/fullscreen.qw"),
		),
		(
			"fullscreen_blit",
			include_str!("../../../tests/shaders/fullscreen_blit.qw"),
		),
		(
			"debug_grid",
			include_str!("../../../tests/shaders/debug_grid.qw"),
		),
		("skybox", include_str!("../../../tests/shaders/skybox.qw")),
		(
			"luminance_histogram",
			include_str!("../../../tests/shaders/luminance_histogram.qw"),
		),
		(
			"luminance_avg",
			include_str!("../../../tests/shaders/luminance_avg.qw"),
		),
		(
			"pbr_vert",
			include_str!("../../../tests/shaders/pbr_vert.qw"),
		),
		(
			"pbr_frag",
			include_str!("../../../tests/shaders/pbr_frag.qw"),
		),
		("smaa", include_str!("../../../tests/shaders/smaa.qw")),
	];
	for (name, src) in cases {
		let env = HlslTestEnv::new(&format!("dxil_{name}"));
		env.compile_dxil(src);
	}
}

#[test]
fn hlsl_sequence_literal_vectors() {
	let env = HlslTestEnv::new("sequence_literal_vectors");
	let hlsl = env.compile(
		r#"
![compute(1, 1)]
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
	assert!(hlsl.contains("float4"), "{hlsl}");
}

/// The heaps are global in HLSL, so a function takes no argument for an array of descriptors.
#[test]
fn hlsl_descriptor_arrays_in_functions() {
	let src = include_str!("../../../tests/shaders/descriptor_arrays.qw");
	let env = HlslTestEnv::new("descriptor_arrays");
	let hlsl = env.compile(src);
	assert_eq!(
		hlsl
			.matches("ResourceDescriptorHeap[NonUniformResourceIndex(uint(")
			.count(),
		2,
		"{hlsl}"
	);
	if has_dxc() {
		env.compile_dxil(src);
	}
}

#[test]
fn hlsl_volume_textures() {
	let src = include_str!("../../../tests/shaders/volume_textures.qw");
	let hlsl = HlslTestEnv::new("volume_textures").compile(src);
	for needle in [
		"Texture3D<float4>",
		"RWTexture3D<float4>",
		"RWTexture3D<uint>",
		".Load(int4(",
	] {
		assert!(hlsl.contains(needle), "expected `{needle}`:\n{hlsl}");
	}
	if has_dxc() {
		HlslTestEnv::new("dxil_volume_textures").compile_dxil(src);
	}
}

#[test]
fn hlsl_jumps_to_outer_loops() {
	let src = include_str!("../../../tests/shaders/outer_loops.qw");
	let env = HlslTestEnv::new("outer_loops");
	let hlsl = env.compile(src);
	assert_eq!(hlsl.matches("for (;;)").count(), 3, "{hlsl}");
	if has_dxc() {
		env.compile_dxil(src);
	}
}


/// `floor` is a function of HLSL, and the other entry point calls it.
#[test]
fn dxil_of_entry_points_named_like_hlsl() {
	if !has_dxc() {
		return;
	}
	let env = HlslTestEnv::new("dxil_hlsl_names");
	let files = env.compile_dxil(
		r#"
use core::gpu::*;

![fragment]
pub fun floor(![loc = 0] uv: vec2) -> ![loc = 0] vec4 { vec4::splat(uv.x.floor()) }

![fragment]
pub fun wall(![loc = 0] uv: vec2) -> ![loc = 0] vec4 { vec4::splat(uv.y.floor()) }
"#,
	);
	let entries: Vec<&str> = files.iter().map(|(entry, _)| entry.as_str()).collect();
	assert_eq!(entries, ["floor", "wall"]);
}

#[test]
fn dxil_for_each_entry_point() {
	if !has_dxc() {
		return;
	}
	let env = HlslTestEnv::new("dxil_entries");
	let files = env.compile_dxil(
		r#"
use core::gpu::*;

![vertex]
pub fun wave(![builtin: vertex_index] vid: u32) -> ![builtin: position] vec4 {
	vec4::new(vid as f32, 0.0, 0.0, 1.0)
}

![fragment]
pub fun paint() -> ![loc = 0] vec4 {
	vec4::new(1.0, 0.0, 0.0, 1.0)
}

![compute(8, 8, 1)]
pub fun count(![builtin: global_invocation_id] gid: uvec3, ![group = 0, binding = 0] out: &uniq [u32]) {
	out[gid.x as usize] = gid.x;
}
"#,
	);
	let entries: Vec<&str> = files.iter().map(|(entry, _)| entry.as_str()).collect();
	assert_eq!(entries, ["count", "paint", "wave"]);

	let out = Command::new(env!("CARGO_BIN_EXE_qw"))
		.env("QW_CORE", CORE_DIR)
		.args(["compile", "--target", "dxil-unknown-directx", "--path"])
		.arg(env.dir.join("main.qw"))
		.arg("--outdir")
		.arg(env.dir.join("one"))
		.arg("-o")
		.arg(env.dir.join("one.dxil"))
		.output()
		.unwrap();
	assert!(!out.status.success());
	assert!(String::from_utf8_lossy(&out.stderr).contains("3 entry points do not fit"));
}

#[test]
fn a_function_without_result_that_ends_with_a_loop_compiles() {
	if !has_dxc() {
		return;
	}
	let env = HlslTestEnv::new("unit_return");
	env.compile_dxil(
		r#"
use core::gpu::*;

fun fill(out: BufPtr<[u32]>, n: u32) {
	var to = out;
	for i in 0..n { to[i as usize] = i; }
}

fun put(out: BufPtr<[u32]>, at: u32) {
	var to = out;
	if at < 8 { to[at as usize] = at; }
}

![compute(8)]
pub fun main(![builtin: global_invocation_id] gid: uvec3, ![push_constant] out: BufPtr<[u32]>) {
	fill(out, gid.x);
	put(out, gid.y);
}
"#,
	);
}

#[test]
fn a_buffer_pointer_goes_through_its_bits() {
	if !has_dxc() {
		return;
	}
	let env = HlslTestEnv::new("bufptr_bits");
	env.compile_dxil(
		r#"
use core::gpu::*;

struct Push { pub list: BufPtr<[f32]>; pub one: uvec2; }

![compute(8)]
pub fun main(![builtin: global_invocation_id] gid: uvec3, ![push_constant] pc: Push) {
	var list = pc.list;
	if !list.is_null() {
		var one = BufPtr::<f32>::from_bits(pc.one);
		one.^ = list[gid.x as usize];
		list[0] = list.to_bits().y as f32;
	}
}
"#,
	);
}
