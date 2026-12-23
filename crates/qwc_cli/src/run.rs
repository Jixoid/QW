// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::path::Path;

use crate::{BuildStartRoutine, BuildVariant, CodeModel, DumpStage, Error, OptLevel, RelocMode, build};


pub struct RunInfo<'a> {
	pub path: &'a Path,
	pub verbose: u8,
	pub timings: bool,
	pub usages: bool,
	pub dump: Vec<DumpStage>,
}

pub fn run(info: RunInfo) -> Result<(), Error> {
	build::build(build::BuildInfo {
		path: info.path,
		opt_level: OptLevel::O0,
		verbose: info.verbose,
		timings: info.timings,
		usages: info.usages,
		dump: info.dump,
		check_only: false,
		execute: true,
		dolink: true,
		variant: BuildVariant::Debug,
		start_routine: BuildStartRoutine::CQRT,
		target: None,
		rtl: None,
		reloc: RelocMode::PIC,
		mcmodel: CodeModel::Small,
		test: false,
	})?;
	Ok(())
}
