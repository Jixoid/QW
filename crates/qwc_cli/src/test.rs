// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::{
	fs, io,
	num::NonZeroUsize,
	path::Path,
	process::{Command, ExitStatus, Output, Stdio},
	sync::{
		atomic::{AtomicUsize, Ordering},
		mpsc,
	},
	thread,
	time::Instant,
};
use owo_colors::OwoColorize;

use crate::{BuildStartRoutine, BuildVariant, CodeModel, Error, OptLevel, RelocMode, build, exec};


pub struct TestInfo<'a> {
	pub path: &'a Path,
	pub filter: &'a str,
	pub opt_level: OptLevel,
	pub jobs: Option<NonZeroUsize>,
	pub list: bool,
	pub verbose: u8,
}

/// Runs each test in a process of its own, for a failed one ends it. Gives whether all passed.
pub fn test(info: TestInfo) -> Result<bool, Error> {
	let dir = build::build(build::BuildInfo {
		path: info.path,
		opt_level: info.opt_level.clone(),
		verbose: info.verbose,
		timings: false,
		usages: false,
		dump: vec![],
		check_only: false,
		execute: false,
		dolink: true,
		test: true,
		variant: BuildVariant::Debug,
		start_routine: BuildStartRoutine::CQRT,
		target: None,
		rtl: None,
		reloc: RelocMode::PIC,
		mcmodel: CodeModel::Small,
	})?;

	let names = fs::read_to_string(dir.join("out.tests"))?;
	let all: Vec<(usize, &str)> = names.lines().enumerate().collect();
	let tests: Vec<_> = all
		.iter()
		.copied()
		.filter(|(_, name)| name.contains(info.filter))
		.collect();
	if info.list {
		tests.iter().for_each(|(_, name)| println!("{name}"));
		return Ok(true);
	}

	Runner {
		program: &exec::program_in(&dir),
		tests: &tests,
		left_out: all.len() - tests.len(),
	}
	.run(info.jobs)
}


struct Runner<'a> {
	program: &'a Path,
	/// The numbers and paths of the tests.
	tests: &'a [(usize, &'a str)],
	left_out: usize,
}

impl Runner<'_> {
	fn run(&self, jobs: Option<NonZeroUsize>) -> Result<bool, Error> {
		let start = Instant::now();
		let jobs = jobs
			.or_else(|| thread::available_parallelism().ok())
			.map_or(1, NonZeroUsize::get);
		let next = AtomicUsize::new(0);
		let (tx, rx) = mpsc::channel();

		let mut failed = vec![];
		thread::scope(|scope| {
			for _ in 0..jobs.min(self.tests.len()) {
				let (tx, next) = (tx.clone(), &next);
				scope.spawn(move || {
					while let Some(&(number, name)) = self.tests.get(next.fetch_add(1, Ordering::Relaxed)) {
						if tx.send((name, self.start(number))).is_err() {
							break;
						}
					}
				});
			}
			drop(tx);
			for (name, out) in rx {
				let out = out.map_err(|err| Error::New | format!("test program: {err}"))?;
				if out.status.success() {
					println!("test {name} ... {}", "ok".green());
				} else {
					let why = Self::why(out.status);
					println!("test {name} ... {} ({why})", "FAILED".red().bold());
					failed.push((name, out));
				}
			}
			Ok::<_, Error>(())
		})?;

		failed.sort_by_key(|(name, _)| *name);
		for (name, out) in &failed {
			println!("\n{} {name}", "Output of".red().bold());
			for text in [&out.stdout, &out.stderr] {
				let text = String::from_utf8_lossy(text);
				if !text.is_empty() {
					println!("{}", text.trim_end());
				}
			}
		}
		let passed = self.tests.len() - failed.len();
		let left_out = match self.left_out {
			0 => String::new(),
			count => format!(", {count} left out"),
		};
		println!(
			"\n{passed} passed, {} failed{left_out} ({:.2} s)",
			failed.len(),
			start.elapsed().as_secs_f32()
		);
		Ok(failed.is_empty())
	}

	fn start(&self, number: usize) -> io::Result<Output> {
		Command::new(self.program)
			.env("QW_TEST", number.to_string())
			.stdin(Stdio::null())
			.output()
	}

	fn why(status: ExitStatus) -> String {
		match status.code() {
			// How Windows says that a program crashed.
			Some(code) if code < 0 => format!("crashed, {code:#x}"),
			Some(code) => format!("exit code {code}"),
			None => format!("crashed, {status}"),
		}
	}
}
