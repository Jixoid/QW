// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use clap::Parser;

use qwc_fmt::{Formatter, Refusal};


/// Writes QW code in its one style
#[derive(Parser)]
#[command(name = "qw-fmt", version)]
struct Cli {
	/// Files, and folders with all `.qw` files in them
	#[arg(default_value = ".")]
	paths: Vec<PathBuf>,

	/// Change nothing; fail if a file is not in the style
	#[arg(long)]
	check: bool,

	/// Read code from the standard input and write it to the standard output
	#[arg(long, conflicts_with_all = ["check", "paths"])]
	stdin: bool,
}

impl Cli {
	/// The `.qw` files in `dir`, but not those of builds and hidden folders.
	fn collect(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
		let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
		entries.sort_by_key(|entry| entry.file_name());
		for entry in entries {
			let (path, name) = (entry.path(), entry.file_name());
			let name = name.to_string_lossy();
			// A link could lead out of the folder, or around in it.
			let kind = entry.file_type()?;
			if kind.is_dir() && !name.starts_with('.') && name != "build" {
				Self::collect(&path, out)?;
			} else if kind.is_file() && name.ends_with(".qw") {
				out.push(path);
			}
		}
		Ok(())
	}

	fn refuse(name: &str, why: Refusal) {
		match why {
			Refusal::Broken(messages) => {
				eprintln!("{name}: left as it is, for it has errors");
				messages.iter().for_each(|msg| eprintln!("{msg}"));
			}
			Refusal::Changed => {
				eprintln!(
					"{name}: left as it is, for the result would not be the same code; this is a bug in QW"
				);
			}
		}
	}

	/// Gives whether the file is in the style now.
	fn format(&self, path: &Path) -> Result<bool, String> {
		let name = path.display();
		let text = std::fs::read_to_string(path).map_err(|e| format!("{name}: {e}"))?;
		let new = match Formatter::format(&text) {
			Ok(new) => new,
			Err(why) => {
				Self::refuse(&name.to_string(), why);
				return Ok(false);
			}
		};
		if new == text {
			return Ok(true);
		}
		println!("{name}");
		if self.check {
			return Ok(false);
		}
		std::fs::write(path, new).map_err(|e| format!("{name}: {e}"))?;
		Ok(true)
	}

	fn run(&self) -> Result<bool, String> {
		if self.stdin {
			let mut text = String::new();
			let read = std::io::stdin().read_to_string(&mut text);
			read.map_err(|e| format!("standard input: {e}"))?;
			return match Formatter::format(&text) {
				Ok(new) => {
					print!("{new}");
					Ok(true)
				}
				Err(why) => {
					Self::refuse("standard input", why);
					Ok(false)
				}
			};
		}

		let mut files = vec![];
		for path in &self.paths {
			match path.is_dir() {
				true => {
					let found = Self::collect(path, &mut files);
					found.map_err(|e| format!("{}: {e}", path.display()))?;
				}
				false => files.push(path.clone()),
			}
		}
		let mut good = true;
		for file in files {
			good &= self.format(&file)?;
		}
		Ok(good)
	}
}


fn main() -> ExitCode {
	match Cli::parse().run() {
		Ok(true) => ExitCode::SUCCESS,
		Ok(false) => ExitCode::FAILURE,
		Err(why) => {
			eprintln!("{why}");
			ExitCode::FAILURE
		}
	}
}
