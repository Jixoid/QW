// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::env;
use std::process::{Command, ExitCode};
use std::time::Instant;

use owo_colors::OwoColorize;


const TOTAL_STEPS: usize = 7;

pub fn main() -> ExitCode {
	match self_test() {
		Err(()) => ExitCode::FAILURE,
		Ok(()) => ExitCode::SUCCESS,
	}
}

fn self_test() -> Result<(), ()> {
	let total_start = Instant::now();

	run_step(1, "Build binaries (qw, qw-compiler, qw-lsp)", || {
		cargo_cmd(
			&[
				"build",
				"-p",
				"qwc_cli",
				"-p",
				"qwc_compiler",
				"-p",
				"qwc_lsp",
			],
			&[],
		)
	})?;

	run_step(2, "Clippy (workspace, default features)", || {
		cargo_cmd(
			&[
				"clippy",
				"--workspace",
				"--all-targets",
				"--",
				"-D",
				"warnings",
			],
			&[],
		)
	})?;

	run_step(3, "Clippy (workspace, --all-features)", || {
		cargo_cmd(
			&[
				"clippy",
				"--workspace",
				"--all-targets",
				"--all-features",
				"--",
				"-D",
				"warnings",
			],
			&[],
		)
	})?;

	run_step(4, "Tests (workspace, default features)", || {
		cargo_cmd(&["test", "--workspace"], &[])
	})?;

	run_step(5, "Tests (workspace, --all-features)", || {
		cargo_cmd(&["test", "--workspace", "--all-features"], &[])
	})?;

	run_step(6, "Cargo Deny (licenses & bans)", check_deny)?;

	run_step(7, "Cargo Audit (security advisories)", check_audit)?;

	let elapsed = total_start.elapsed().as_secs_f64();
	println!(
		"\n{:>12} all {TOTAL_STEPS} stages in {:.2}s!",
		"Passed".green().bold(),
		elapsed
	);

	Ok(())
}

fn run_step(idx: usize, label: &str, f: impl FnOnce() -> Result<(), ()>) -> Result<(), ()> {
	println!(
		"\n{} {}",
		format!("[{idx}/{TOTAL_STEPS}]").cyan().bold(),
		label.bold()
	);
	let start = Instant::now();
	match f() {
		Ok(()) => {
			println!(
				"{:>12} {} ({:.2}s)",
				"OK".green().bold(),
				label,
				start.elapsed().as_secs_f64()
			);
			Ok(())
		}
		Err(()) => {
			eprintln!(
				"{:>12} {} ({:.2}s)",
				"FAILED".red().bold(),
				label,
				start.elapsed().as_secs_f64()
			);
			Err(())
		}
	}
}

fn cargo_cmd(args: &[&str], envs: &[(&str, String)]) -> Result<(), ()> {
	let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
	let mut cmd = Command::new(cargo);
	cmd.args(args);
	for (k, v) in envs {
		cmd.env(k, v);
	}

	let status = cmd.status().map_err(|e| {
		eprintln!("failed to execute cargo {args:?}: {e}");
	})?;

	if !status.success() {
		eprintln!("command failed ({status}): cargo {}", args.join(" "));
		return Err(());
	}

	Ok(())
}

fn has_cargo_subcommand(name: &str) -> bool {
	Command::new(format!("cargo-{name}"))
		.arg("--version")
		.output()
		.is_ok_and(|o| o.status.success())
}

fn check_deny() -> Result<(), ()> {
	if !has_cargo_subcommand("deny") {
		println!(
			"{:>12} `cargo-deny` not found in PATH",
			"Skipped".yellow().bold()
		);
		return Ok(());
	}
	cargo_cmd(&["deny", "check", "--hide-inclusion-graph"], &[])
}

fn check_audit() -> Result<(), ()> {
	if !has_cargo_subcommand("audit") {
		println!(
			"{:>12} `cargo-audit` not found in PATH",
			"Skipped".yellow().bold()
		);
		return Ok(());
	}
	cargo_cmd(&["audit"], &[])
}
