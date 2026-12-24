// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::{
	path::{Path, PathBuf},
	process::{Command, exit},
};
use owo_colors::OwoColorize;

use crate::Error;


fn find_sibling_binary(candidates: &[&str]) -> Option<PathBuf> {
	let suffix = std::env::consts::EXE_SUFFIX;
	let exe = std::env::current_exe().ok()?;
	let dir = exe.parent()?;

	for name in candidates {
		let candidate = dir.join(format!("{name}{suffix}"));
		if candidate.is_file() {
			return Some(candidate);
		}
	}

	// Also check one level up when running from `target/debug/deps/` (e.g., cargo test)
	if let Some(parent) = dir.parent() {
		for name in candidates {
			let candidate = parent.join(format!("{name}{suffix}"));
			if candidate.is_file() {
				return Some(candidate);
			}
		}
	}

	None
}

/// The program `launch_external` and `run_external` would start.
pub fn find_binary(candidates: &[&str]) -> Option<PathBuf> {
	find_sibling_binary(candidates).or_else(|| {
		let dirs = std::env::var_os("PATH")?;
		let suffix = std::env::consts::EXE_SUFFIX;
		candidates.iter().find_map(|name| {
			std::env::split_paths(&dirs)
				.map(|dir| dir.join(format!("{name}{suffix}")))
				.find(|path| path.is_file())
		})
	})
}

/// The program that a build for this system leaves in `outdir`.
pub fn program_in(outdir: &Path) -> PathBuf {
	outdir.join(format!("out{}", std::env::consts::EXE_SUFFIX))
}

pub fn launch_external(label: &str, candidates: &[&str], args: &[String]) -> ! {
	if let Some(candidate) = find_sibling_binary(candidates) {
		match Command::new(&candidate).args(args).status() {
			Ok(status) => exit(status.code().unwrap_or(1)),
			Err(e) => {
				eprintln!(
					"{}{} failed to launch '{}': {e}",
					"error".red().bold(),
					":".bright_black(),
					candidate.display()
				);
				exit(1);
			}
		}
	}

	for name in candidates {
		match Command::new(name).args(args).status() {
			Ok(status) => exit(status.code().unwrap_or(1)),
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
			Err(e) => {
				eprintln!(
					"{}{} failed to launch '{name}': {e}",
					"error".red().bold(),
					":".bright_black()
				);
				exit(1);
			}
		}
	}

	eprintln!(
		"{}{} could not find {label} binary (tried: {})",
		"error".red().bold(),
		":".bright_black(),
		candidates.join(", ")
	);
	exit(1);
}

pub fn run_external(label: &str, candidates: &[&str], args: &[String]) -> Result<(), Error> {
	if let Some(candidate) = find_sibling_binary(candidates) {
		let status = Command::new(&candidate)
			.args(args)
			.status()
			.map_err(|e| Error::New | format!("failed to launch '{}': {e}", candidate.display()))?;
		return if status.success() {
			Ok(())
		} else {
			Err(Error::New | format!("{label} exited with status {}", status.code().unwrap_or(1)))
		};
	}

	for name in candidates {
		match Command::new(name).args(args).status() {
			Ok(status) => {
				return if status.success() {
					Ok(())
				} else {
					Err(Error::New | format!("{label} exited with status {}", status.code().unwrap_or(1)))
				};
			}
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
			Err(e) => {
				return Err(Error::New | format!("failed to launch '{name}': {e}"));
			}
		}
	}

	Err(
		Error::New
			| format!(
				"could not find {label} binary (tried: {})",
				candidates.join(", ")
			),
	)
}

pub fn compiler_candidates() -> &'static [&'static str] {
	#[cfg(debug_assertions)]
	{
		&["qw-compiler.debug", "qw-compiler"]
	}
	#[cfg(not(debug_assertions))]
	{
		&["qw-compiler"]
	}
}

pub fn fmt_candidates() -> &'static [&'static str] {
	#[cfg(debug_assertions)]
	{
		&["qw-fmt.debug", "qw-fmt"]
	}
	#[cfg(not(debug_assertions))]
	{
		&["qw-fmt"]
	}
}

pub fn lsp_candidates() -> &'static [&'static str] {
	#[cfg(debug_assertions)]
	{
		&["qw-lsp.debug", "qw-lsp"]
	}
	#[cfg(not(debug_assertions))]
	{
		&["qw-lsp"]
	}
}
