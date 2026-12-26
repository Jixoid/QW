// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


//! Runs each `std/<name>.qw` against `libs/std` and compares what it prints with `std/<name>.out`.
#![cfg(target_os = "linux")]


use std::{
	fs,
	path::{Path, PathBuf},
	process::Command,
	sync::atomic::{AtomicUsize, Ordering},
};


const QW: &str = env!("CARGO_BIN_EXE_qw");


/// `libs/sys` and `libs/std` built for `target` in a directory of their own.
struct Libs {
	dir: PathBuf,
	target: Option<&'static str>,
}

impl Libs {
	fn build(target: Option<&'static str>) -> Self {
		static COUNT: AtomicUsize = AtomicUsize::new(0);
		let count = COUNT.fetch_add(1, Ordering::Relaxed);
		let name = format!("qw_std_{count}_{}", std::process::id());
		let dir = std::env::temp_dir().join(name);
		let _ = fs::remove_dir_all(&dir);
		for lib in ["sys", "std"] {
			let from = Path::new(env!("CARGO_MANIFEST_DIR"))
				.join("../../libs")
				.join(lib);
			let to = dir.join(lib);
			fs::create_dir_all(&to).unwrap();
			fs::copy(from.join("qw.conf"), to.join("qw.conf")).unwrap();
			let copied = Command::new("cp")
				.arg("-r")
				.arg(from.join("src"))
				.arg(&to)
				.status();
			assert!(copied.unwrap().success());

			let mut cmd = Command::new(QW);
			cmd.arg("build").current_dir(&to);
			cmd.env("QW_SYS", dir.join("sys"));
			if let Some(target) = target {
				cmd.args(["--target", target]);
			}
			Self::succeed(&mut cmd, lib);
		}
		Self { dir, target }
	}

	fn succeed(cmd: &mut Command, what: &str) {
		let out = cmd.output().unwrap();
		assert!(
			out.status.success(),
			"{what} failed:\n{}{}",
			String::from_utf8_lossy(&out.stdout),
			String::from_utf8_lossy(&out.stderr)
		);
	}

	fn dep(&self, lib: &str) -> String {
		let build = self.dir.join(lib).join("build");
		let build = self
			.target
			.map_or(build.clone(), |target| build.join(target));
		format!("{lib}={}", build.join("debug").display())
	}

	/// The program made of `src`, linked with both libraries.
	fn compile(&self, src: &Path) -> PathBuf {
		let target = self.target.unwrap_or("x86_64-linux-gnu");
		let name = src.file_stem().unwrap().to_str().unwrap();
		let exe = self.dir.join(format!("{name}.exe"));
		let rtl = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../libs/rtl");
		let mut cmd = Command::new(QW);
		cmd.args(["compile", "--link", "exec", "--target", target, "--path"]);
		cmd.arg(src).arg("--outdir");
		cmd.arg(self.dir.join(format!("{name}_out"))).arg("--rtl");
		cmd.arg(rtl.join(target)).arg("-o").arg(&exe);
		cmd.args(["--dep", &self.dep("sys"), "--dep", &self.dep("std")]);
		Self::succeed(&mut cmd, name);
		exe
	}
}

impl Drop for Libs {
	fn drop(&mut self) {
		let _ = fs::remove_dir_all(&self.dir);
	}
}

fn programs() -> Vec<PathBuf> {
	let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/std");
	let mut found: Vec<_> = fs::read_dir(dir)
		.unwrap()
		.map(|entry| entry.unwrap().path())
		.filter(|path| path.extension().is_some_and(|ext| ext == "qw"))
		.collect();
	found.sort();
	assert!(!found.is_empty());
	found
}

/// Runs `test` on the programs, some at a time.
fn for_each_program(test: impl Fn(&Path) + Sync) {
	for some in programs().chunks(4) {
		std::thread::scope(|scope| {
			for src in some {
				scope.spawn(|| test(src));
			}
		});
	}
}


#[test]
fn std_programs_print_what_they_should() {
	let libs = Libs::build(None);
	for_each_program(|src| {
		let out = Command::new(libs.compile(src)).output().unwrap();
		let want = fs::read_to_string(src.with_extension("out")).unwrap();
		let got = String::from_utf8_lossy(&out.stdout);
		assert_eq!(got, want, "{}", src.display());
		assert!(out.status.success(), "{}: {}", src.display(), out.status);
	});
}

#[test]
fn the_tests_in_std_pass() {
	let libs = Libs::build(None);
	for level in ["-O0", "-O2"] {
		let mut cmd = Command::new(QW);
		cmd.args(["test", level]).current_dir(libs.dir.join("std"));
		cmd.env("QW_SYS", libs.dir.join("sys"));
		Libs::succeed(&mut cmd, "std");
	}
}

#[test]
fn std_programs_link_for_windows() {
	let libs = Libs::build(Some("x86_64-windows-gnu"));
	for_each_program(|src| {
		libs.compile(src);
	});
}
