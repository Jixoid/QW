// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::{path::Path, process::Command};
use owo_colors::OwoColorize;

use crate::{
	BuildStartRoutine, BuildVariant, CodeModel, DumpStage, Error, OptLevel, RelocMode, build, exec,
};


pub struct RunInfo<'a> {
	pub path: &'a Path,
	pub verbose: u8,
	pub timings: bool,
	pub usages: bool,
	pub dump: Vec<DumpStage>,
}

/// Gives the exit code of the program.
pub fn run(info: RunInfo) -> Result<i32, Error> {
	let dir = build::build(build::BuildInfo {
		path: info.path,
		opt_level: OptLevel::O0,
		verbose: info.verbose,
		timings: info.timings,
		usages: info.usages,
		dump: info.dump,
		check_only: false,
		dolink: true,
		variant: BuildVariant::Debug,
		start_routine: BuildStartRoutine::CQRT,
		target: None,
		rtl: None,
		reloc: RelocMode::PIC,
		mcmodel: CodeModel::Small,
		test: false,
	})?;

	let exe = exec::program_in(&dir);
	if !info.path.join("src/main.qw").exists() || !exe.is_file() {
		return Err(Error::New | "the package has no program to run");
	}
	if info.verbose > 0 {
		eprintln!("{}", "Running".green().bold());
	}
	let status = Command::new(&exe)
		.status()
		.map_err(|err| Error::New | format!("program: {err}"))?;
	let Some(code) = status.code() else {
		return Err(Error::New | format!("the program crashed, {status}"));
	};
	if code != 0 {
		eprintln!(
			"{}{} {code}",
			"Exit Code".green().bold(),
			":".bright_black()
		);
	}
	Ok(code)
}
