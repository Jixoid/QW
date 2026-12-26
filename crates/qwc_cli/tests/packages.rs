// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


#![cfg(target_os = "linux")]


use std::{fs, path::PathBuf, process::Command};


/// Packages in a directory of their own, built with `qw`.
struct Packages {
	dir: PathBuf,
}

impl Packages {
	/// `packages` are a name, the names of its dependencies, and its source; one with an entry
	/// point becomes a program.
	fn new(test: &str, packages: &[(&str, &[&str], &str)]) -> Self {
		let dir = std::env::temp_dir().join(format!("qw_packages_{test}_{}", std::process::id()));
		let _ = fs::remove_dir_all(&dir);
		let this = Self { dir };
		for (name, deps, src) in packages {
			let deps: String = deps
				.iter()
				.map(|dep| format!("\t{dep}: {{ path: \"../{dep}\" }}\n"))
				.collect();
			let conf = format!("name: \"{name}\"\ndesc: \"\"\nvers: \"0.1.0\"\ndeps: {{\n{deps}}}\n");
			fs::create_dir_all(this.dir.join(name).join("src")).unwrap();
			fs::write(this.dir.join(name).join("qw.conf"), conf).unwrap();
			this.write(name, src);
		}
		this
	}

	fn src(&self, name: &str) -> PathBuf {
		let src = self.dir.join(name).join("src");
		let main = src.join("main.qw");
		if main.exists() { main } else { src.join("lib.qw") }
	}

	fn write(&self, name: &str, src: &str) {
		let file = if src.contains("![entry]") { "main.qw" } else { "lib.qw" };
		fs::write(self.dir.join(name).join("src").join(file), src).unwrap();
	}

	/// Whether `qw <args>` in the package succeeds, and what it prints without colors.
	fn qw(&self, name: &str, args: &[&str]) -> (bool, String) {
		let out = Command::new(env!("CARGO_BIN_EXE_qw"))
			.args(args)
			.current_dir(self.dir.join(name))
			.output()
			.unwrap();
		let text = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
		let mut plain = String::new();
		for (idx, part) in text.split('\x1b').enumerate() {
			plain += if idx == 0 { part } else { part.split_once('m').unwrap().1 };
		}
		(out.status.success(), plain)
	}

	/// The packages `qw run` compiled and those it left as they were.
	fn run(&self, name: &str) -> (Vec<String>, Vec<String>) {
		let (ok, text) = self.qw(name, &["run", "-v"]);
		assert!(!ok && text.contains("Exit Code: 42"), "{text}");
		let list = |what: &str| {
			let mut names: Vec<_> = text
				.lines()
				.filter_map(|line| line.strip_prefix(what))
				.map(str::to_string)
				.collect();
			names.sort();
			names
		};
		(list("Compiling: "), list("Fresh: "))
	}
}

impl Drop for Packages {
	fn drop(&mut self) {
		let _ = fs::remove_dir_all(&self.dir);
	}
}


const BASE: &str = "pub struct Num { pub v: i32; }\nimpl Num { pub fun get(&self) -> i32 { ret self.v; } }\npub fun two() -> i32 { ret 2; }\n";
const LEFT: &str = "pub fun left() -> base::Num { ret base::Num { v: base::two() * 10 }; }\n";
const RIGHT: &str = "pub fun right() -> base::Num { ret base::Num { v: base::two() + 20 }; }\n";
const APP: &str = "![C] fun exit(code: i32);\n![entry] pub fun main() { exit(alpha::left().get() + zeta::right().get()); }\n";

/// `base` is needed twice, and `app` does not name it itself.
fn diamond(test: &str) -> Packages {
	Packages::new(
		test,
		&[
			("base", &[], BASE),
			("alpha", &["base"], LEFT),
			("zeta", &["base"], RIGHT),
			("app", &["alpha", "zeta"], APP),
		],
	)
}


#[test]
fn each_package_is_compiled_once() {
	let pkg = diamond("once");
	let (compiled, fresh) = pkg.run("app");
	assert_eq!(compiled, ["alpha", "app", "base", "zeta"]);
	assert!(fresh.is_empty());

	let (compiled, fresh) = pkg.run("app");
	assert!(compiled.is_empty(), "{compiled:?}");
	assert_eq!(fresh, ["alpha", "app", "base", "zeta"]);
}

#[test]
fn a_change_reaches_what_depends_on_it() {
	let pkg = diamond("change");
	pkg.run("app");

	pkg.write("alpha", &format!("// moved\n{LEFT}"));
	let (compiled, fresh) = pkg.run("app");
	assert_eq!((compiled, fresh), (vec!["alpha".into(), "app".into()], vec!["base".into(), "zeta".into()]));

	pkg.write("base", &format!("// moved\n{BASE}"));
	assert_eq!(pkg.run("app").0, ["alpha", "app", "base", "zeta"]);

	fs::remove_file(pkg.dir.join("zeta/build/debug/out.o")).unwrap();
	let (compiled, _) = pkg.run("app");
	assert!(compiled.iter().any(|name| name == "zeta"), "{compiled:?}");

	fs::remove_file(pkg.dir.join("app/build/debug/out")).unwrap();
	assert_eq!(pkg.run("app").0, ["app"]);

	let (ok, text) = pkg.qw("app", &["build", "-v", "-O", "O2"]);
	assert!(ok && text.contains("Compiling: base"), "{text}");
}

#[test]
fn a_failed_build_is_not_fresh() {
	let pkg = diamond("failed");
	pkg.run("app");
	pkg.write("base", "pub fun two() -> i32 { ret nothing; }\n");
	for _ in 0..2 {
		let (ok, text) = pkg.qw("app", &["run"]);
		assert!(!ok && text.contains("nothing"), "{text}");
	}
	pkg.write("base", BASE);
	pkg.run("app");
}

#[test]
fn an_indirect_dependency_has_no_name() {
	let pkg = diamond("indirect");
	let src = APP.replace("alpha::left().get()", "base::two()");
	pkg.write("app", &src);
	let (ok, text) = pkg.qw("app", &["build"]);
	assert!(!ok && text.contains("base"), "{text}");

	pkg.write("app", &format!("use base::two;\n{APP}"));
	assert!(!pkg.qw("app", &["build"]).0);
}

#[test]
fn check_builds_what_it_needs() {
	let pkg = diamond("check");
	for _ in 0..2 {
		let (ok, text) = pkg.qw("app", &["check"]);
		assert!(ok, "{text}");
	}
	assert!(!pkg.dir.join("app/build/debug/out.qwu").exists());

	pkg.write("app", &APP.replace("left()", "nothing()"));
	assert!(!pkg.qw("app", &["check"]).0);
}

#[test]
fn a_skipped_package_still_warns() {
	let src = "![C] fun exit(code: i32);\n![entry] pub fun main() { exit(42); exit(1); ret; exit(2); }\n";
	let pkg = Packages::new("warns", &[("app", &[], src)]);
	let (ok, first) = pkg.qw("app", &["build"]);
	assert!(ok && first.contains("unreachable"), "{first}");
	let (_, second) = pkg.qw("app", &["build"]);
	assert_eq!(first, second);
}

#[test]
fn packages_that_depend_on_each_other() {
	let pkg = Packages::new("cycle", &[("a", &["b"], ""), ("b", &["a"], "")]);
	let (ok, text) = pkg.qw("a", &["build"]);
	assert!(!ok && text.contains("depend on each other"), "{text}");
	assert!(pkg.qw("a", &["clean"]).0);
}

#[test]
fn two_packages_of_one_name() {
	let pkg = diamond("twins");
	let conf = pkg.dir.join("zeta/qw.conf");
	let text = fs::read_to_string(&conf).unwrap();
	fs::write(conf, text.replace("name: \"zeta\"", "name: \"alpha\"")).unwrap();
	let (ok, text) = pkg.qw("app", &["build"]);
	assert!(!ok && text.contains("two packages are named `alpha`"), "{text}");
}

#[test]
fn a_unit_of_another_build_is_refused() {
	let pkg = diamond("other");
	pkg.run("app");
	pkg.write("base", &format!("pub fun one() -> i32 {{ ret 1; }}\n{BASE}"));
	assert!(pkg.qw("base", &["build"]).0);

	let dep = |name: &str| format!("{name}={}", pkg.dir.join(name).join("build/debug").display());
	let main = pkg.src("app");
	let args = ["compile", "--no-link", "--path", main.to_str().unwrap(), "--dep"];
	let (alpha, zeta, base) = (dep("alpha"), dep("zeta"), dep("base"));
	let (ok, text) = pkg.qw("app", &[&args[..], &[&alpha, "--dep", &zeta]].concat());
	assert!(!ok && text.contains("--indirect-dep base="), "{text}");
	let all = [&args[..], &[&alpha, "--dep", &zeta, "--indirect-dep", &base]].concat();
	let (ok, text) = pkg.qw("app", &all);
	assert!(!ok && text.contains("another build of `base`"), "{text}");
}

#[test]
fn two_crates_with_the_same_instance_of_a_generic() {
	let base = "pub trait Get { fun get(&self) -> i32; }
generic<T> { pub struct Boxed { pub v: T; } }
generic<T> { impl Boxed<T>: Get { fun get(&self) -> i32 { 21 } } }
generic<T> { pub fun show(v: T) -> i32 { let b = Boxed::<T> { v: v }; (b.& as &dyn Get).get() } }
";
	let mid = "pub fun mid() -> i32 { base::show(1) }\n";
	let app = "![C] fun exit(code: i32);\n![entry] pub fun main() { exit(mid::mid() + base::show(2)); }\n";
	let pkg = Packages::new(
		"instances",
		&[("base", &[], base), ("mid", &["base"], mid), ("app", &["mid", "base"], app)],
	);
	pkg.run("app");
}


const LIGHTS: &str = "use core::gpu::*;
pub let SCALE: f32 = 0.5;
fun scaled(x: f32) -> f32 { x * SCALE }
pub fun half(x: f32) -> f32 { scaled(x) }
pub fun turn(c: vec4) -> vec4 { mat4::<f32>::identity() * c }
pub struct Light { pub power: f32; }
impl Light {
	pub fun at(self, x: f32) -> f32 { self.power * half(x).to_radians() }
	pub fun flux(&self) -> f32 { scaled(self.power) }
}
pub fun weight(i: u32) -> f32 {
	let table = [0.25, 0.5, 0.125];
	table[i as usize]
}
generic<T> { pub fun second(x: T, y: f32) -> f32 { scaled(y) } }
";
const SCENE: &str = "pub fun lit(x: f32) -> f32 { lights::half(x) + lights::SCALE }\n";
const SHADER: &str = "use core::gpu::*;
![fragment]
pub fun fs(![loc = 0] uv: vec2) -> ![loc = 0] vec4 {
	let light = lights::Light { power: uv.y };
	let a = light.&.flux() + light.at(uv.x) + lights::second(1, uv.x) + scene::lit(uv.x) + lights::weight(uv.x as u32);
	lights::turn(vec4::new(a, lights::SCALE, a, 1.0))
}
";

/// Small functions of another package take the place of their calls, except those that need what only
/// that package can name.
#[test]
fn small_functions_of_other_packages() {
	let lib = r#"
var count: i32 = 0;
pub let STEP: i32 = 3;

fun hidden(x: i32) -> i32 { ret x * 2; }
generic<T> { fun second(x: i32, y: T) -> T { ret y; } }

pub struct Pair { pub a: i32; pub b: i32; }
pub trait Total { fun total(&self) -> i32; }
impl Pair: Total { fun total(&self) -> i32 { ret self.a + self.b; } }

pub fun counted() -> i32 { count = count + 1; ret count; }
pub fun twice(x: i32) -> i32 { ret hidden(x); }
pub fun plain(x: i32) -> i32 { ret x + STEP; }
pub fun put(x: i32) -> i32 { ret second(1, x); }
pub fun sum(pair: &Pair) -> i32 { ret pair.total(); }
"#;
	let app = r#"
![C] fun exit(code: i32);
![entry] pub fun main() {
	let pair = base::Pair { a: 4, b: 5 };
	let first = base::counted();
	exit(first + base::counted() + base::twice(5) + base::plain(1) + base::put(16) + base::sum(pair.&));
}
"#;
	let pkg = Packages::new("small", &[("base", &[], lib), ("app", &["base"], app)]);
	for level in ["-O0", "-O2"] {
		let (ok, text) = pkg.qw("app", &["build", level, "--dump", "target"]);
		assert!(ok, "{level}: {text}");
		let build = pkg.dir.join("app/build");
		let status = Command::new(build.join("debug/out")).status().unwrap();
		assert_eq!(status.code(), Some(42), "{level}");
		let code = fs::read_to_string(find(&build, "out.ll").unwrap()).unwrap();
		let calls = |name: &str| (code.lines()).any(|it| it.contains("call ") && it.contains(name));
		assert_eq!(calls("4base5plain"), level == "-O0", "{level}:\n{code}");
		assert_eq!(calls("4base3sum"), level == "-O0", "{level}:\n{code}");
		assert!(calls("4base7counted"), "{level}:\n{code}");
	}
}

fn found(tool: &str) -> bool {
	let found = Command::new(tool).arg("--version").output().is_ok();
	assert!(found || std::env::var_os("CI").is_none(), "{tool} is required on CI");
	found
}

/// Shaders are not linked, so a module holds what it uses of other packages.
#[test]
fn shaders_use_other_packages() {
	let pkg = Packages::new(
		"shaders",
		&[
			("lights", &[], LIGHTS),
			("scene", &["lights"], SCENE),
			("app", &["lights", "scene"], SHADER),
		],
	);
	let build = |target: &str| {
		let (ok, text) = pkg.qw("app", &["build", "--target", target]);
		assert!(ok, "{target}\n{text}");
		pkg.dir.join("app/build").join(target).join("debug")
	};

	let spv = build("spirv64-unknown-vulkan").join("out.spv");
	if found("spirv-val") {
		let out = Command::new("spirv-val").arg(&spv).output().unwrap();
		assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
	}

	let hlsl = fs::read_to_string(build("hlsl-unknown-directx").join("out.hlsl")).unwrap();
	assert!(hlsl.contains("lights5SCALE = 0.5;"), "{hlsl}");
	if found("dxc") {
		assert!(build("dxil-unknown-directx").join("out.fs.dxil").exists());
	}
}

#[test]
fn a_package_for_hardware() {
	let pkg = Packages::new(
		"hardware",
		&[("top", &[], "pub fun top(x: i32) -> i32 { x + 1 }\n")],
	);
	let (ok, text) = pkg.qw("top", &["build", "--target", "circt"]);
	assert!(ok, "{text}");
	let mlir = fs::read_to_string(pkg.dir.join("top/build/circt/debug/out.mlir")).unwrap();
	assert!(mlir.contains("comb.add"), "{mlir}");
}


const BUFFERS: &str = "use core::gpu::*;

![layout: scalar, derive(Copy)]
pub struct Light { pub color: vec4; }

![layout: scalar, derive(Copy)]
pub struct Scene { pub tint: vec4; pub lights: BufPtr<[Light]>; }

![layout: scalar, derive(Copy)]
pub struct Push { pub scene: BufPtr<Scene>; }

generic<T> reqs T: Copy {
	pub fun lit(pc: Push, other: T) -> vec4 {
		if pc.scene.lights.is_null() { ret pc.scene.tint; }
		pc.scene.tint * 2.0
	}
}

pub fun plain(pc: Push) -> vec4 {
	if pc.scene.lights.is_null() { ret pc.scene.tint; }
	pc.scene.tint * 2.0
}
";

/// `BufPtr<Scene>` of the library and that of the program are one type.
#[test]
fn an_instance_is_one_type_in_every_package() {
	for (name, call) in [("lit", "lit(pc, 1.0)"), ("plain", "plain(pc)")] {
		let top = format!(
			"use core::gpu::*;\nuse lights::{{Push, {name}}};\n\n![fragment]\npub fun paint(![push_constant] pc: Push) -> ![loc = 0] vec4 {{ {call} }}\n"
		);
		let pkg = Packages::new(
			&format!("instances_{name}"),
			&[("lights", &[], BUFFERS), ("top", &["lights"], &top)],
		);
		let (ok, text) = pkg.qw("top", &["build", "--target", "spirv64-unknown-vulkan"]);
		assert!(ok, "{text}");
		let spv = find(&pkg.dir.join("top/build"), "out.spv").expect("the shader is written");
		let Ok(out) = Command::new("spirv-val")
			.args(["--target-env", "vulkan1.3", "--scalar-block-layout"])
			.arg(spv)
			.output()
		else {
			eprintln!("warning: `spirv-val` not found, the shader is not validated");
			return;
		};
		assert!(
			out.status.success(),
			"{}",
			String::from_utf8_lossy(&[out.stdout, out.stderr].concat())
		);
	}
}

fn find(dir: &std::path::Path, name: &str) -> Option<PathBuf> {
	fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
		let path = entry.path();
		if path.is_dir() {
			find(&path, name)
		} else {
			(path.file_name()? == name).then_some(path)
		}
	})
}
