// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::num::NonZeroUsize;
use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

mod build;
mod clean;
mod error;
pub mod exec;
mod init;
mod run;
mod stamp;
mod test;
//mod deps;
//mod pkg;

use error::Error;


pub fn route() {
	main_cmd(Cli::parse_from(std::env::args()).command);
}


#[derive(Parser)]
#[command(name = "qw", version, about = "QW compiler & package manager")]
struct Cli {
	#[command(subcommand)]
	pub command: MainCommands,
}

#[derive(Subcommand)]
enum MainCommands {
	/// Create a new qw package
	Init {
		/// Directory to initialize
		#[arg(long, default_value = ".")]
		path: PathBuf,

		/// Set the package name
		#[arg(short, long)]
		name: Option<String>,

		/// Set the package description
		#[arg(short, long)]
		desc: Option<String>,

		/// Do not initialize a new git repository
		#[arg(long)]
		no_git: bool,

		/// Force init overwrite
		#[arg(short, long)]
		force: bool,
	},

	/// Compile and run the package
	Run {
		/// Directory to run
		#[arg(long, default_value = ".")]
		path: PathBuf,

		/// Display execution times for each compiler phase
		#[arg(long)]
		timings: bool,

		/// Display memory storage for each compiler phase
		#[arg(long)]
		usages: bool,

		/// Use verbose output
		#[arg(short, long, action = clap::ArgAction::Count)]
		verbose: u8,

		#[arg(long, value_delimiter = ',', value_enum)]
		dump: Vec<DumpStage>,
	},

	/// Compile a single crate directly (forwards all remaining arguments to qw-compiler)
	#[command(disable_help_flag = true)]
	Compile {
		/// Arguments forwarded directly to qw-compiler
		#[arg(trailing_var_arg = true, allow_hyphen_values = true)]
		args: Vec<String>,
	},

	/// Compile the package
	Build {
		/// Directory to build
		#[arg(long, default_value = ".")]
		path: PathBuf,

		/// Optimization Level
		#[arg(short = 'O', default_value = "O0", default_missing_value = "O1", num_args = 0..=1)]
		opt_level: OptLevel,

		/// Target build destination
		#[arg(long, default_value = "debug")]
		variant: BuildVariant,

		/// Select start routine (only executable)
		#[arg(long, default_value = "cqrt")]
		start_routine: BuildStartRoutine,

		/// Target triple (e.g. aarch64-linux-android, x86_64-linux-gnu)
		#[arg(long)]
		target: Option<String>,

		/// RTL Source
		#[arg(long)]
		rtl: Option<String>,

		/// PIC or Static
		#[arg(long, default_value = "pic")]
		reloc: RelocMode,

		/// Code Model
		#[arg(long, default_value = "small")]
		mcmodel: CodeModel,

		/// Display execution times for each compiler phase
		#[arg(long)]
		timings: bool,

		/// Display memory storage for each compiler phase
		#[arg(long)]
		usages: bool,

		/// Use verbose output
		#[arg(short, long, action = clap::ArgAction::Count)]
		verbose: u8,

		#[arg(long, value_delimiter = ',', value_enum)]
		dump: Vec<DumpStage>,
	},

	/// Build and run the tests of the package, the functions with `![test]`
	Test {
		/// Run only the tests with this in their path
		filter: Option<String>,

		/// Directory to test
		#[arg(long, default_value = ".")]
		path: PathBuf,

		/// Optimization Level
		#[arg(short = 'O', default_value = "O0", default_missing_value = "O1", num_args = 0..=1)]
		opt_level: OptLevel,

		/// Tests running at once; as many as there are cores by default
		#[arg(short, long)]
		jobs: Option<NonZeroUsize>,

		/// Only list the tests
		#[arg(long)]
		list: bool,

		/// Use verbose output
		#[arg(short, long, action = clap::ArgAction::Count)]
		verbose: u8,
	},

	/// Clean build artifacts
	Clean {
		/// Directory to clean
		#[arg(long, default_value = ".")]
		path: PathBuf,
	},

	/// Check the package for errors
	Check {
		/// Directory to check
		#[arg(long, default_value = ".")]
		path: PathBuf,

		/// Display execution times for each compiler phase
		#[arg(long)]
		timings: bool,

		/// Display memory storage for each compiler phase
		#[arg(long)]
		usages: bool,

		/// Use verbose output
		#[arg(short, long, action = clap::ArgAction::Count)]
		verbose: u8,

		#[arg(long, value_delimiter = ',', value_enum)]
		dump: Vec<DumpStage>,
	},

	/// Explain an error code
	Explain {
		/// Error code (e.g. E000c or 000c)
		code: String,
	},

	/// Write code in the one QW style (forwards all remaining arguments to qw-fmt)
	#[command(disable_help_flag = true)]
	Fmt {
		/// Arguments forwarded directly to qw-fmt
		#[arg(trailing_var_arg = true, allow_hyphen_values = true)]
		args: Vec<String>,
	},

	/// Start the QW language server (forwards all remaining arguments to qw-lsp)
	#[command(disable_help_flag = true)]
	Lsp {
		/// Arguments forwarded directly to qw-lsp
		#[arg(trailing_var_arg = true, allow_hyphen_values = true)]
		args: Vec<String>,
	},
}


fn main_cmd(cmd: MainCommands) {
	match cmd {
		MainCommands::Init {
			path,
			name,
			desc,
			no_git,
			force,
		} => {
			let info = init::InitInfo {
				path: path.to_string_lossy().into_owned(),
				name: name.unwrap_or_default(),
				desc: desc.unwrap_or_default(),
				no_git,
				force,
			};

			if let Err(e) = init::init(info) {
				eprintln!("{e}");
				std::process::exit(1);
			}
		}

		MainCommands::Run {
			path,
			timings,
			usages,
			verbose,
			dump,
		} => {
			let info = run::RunInfo {
				path: &path,
				verbose,
				timings,
				usages,
				dump,
			};

			match run::run(info) {
				Ok(code) => std::process::exit(code),
				Err(e) => {
					eprintln!("{e}");
					std::process::exit(1);
				}
			}
		}

		MainCommands::Compile { args } => {
			exec::launch_external("qw-compiler", exec::compiler_candidates(), &args);
		}

		MainCommands::Build {
			path,
			opt_level,
			variant,
			start_routine,
			target,
			rtl,
			reloc,
			mcmodel,
			verbose,
			timings,
			usages,
			dump,
		} => {
			let info = build::BuildInfo {
				path: &path,
				opt_level,
				variant,
				start_routine,
				target,
				rtl,
				reloc,
				mcmodel,
				verbose,
				timings,
				usages,
				dump,
				check_only: false,
				dolink: true,
				test: false,
			};

			if let Err(e) = build::build(info) {
				eprintln!("{e}");
				std::process::exit(1);
			}
		}

		MainCommands::Test {
			filter,
			path,
			opt_level,
			jobs,
			list,
			verbose,
		} => {
			let info = test::TestInfo {
				path: &path,
				filter: filter.as_deref().unwrap_or(""),
				opt_level,
				jobs,
				list,
				verbose,
			};

			match test::test(info) {
				Ok(true) => {}
				Ok(false) => std::process::exit(1),
				Err(e) => {
					eprintln!("{e}");
					std::process::exit(1);
				}
			}
		}

		MainCommands::Clean { path } => {
			let info = clean::CleanInfo { path: &path };

			if let Err(e) = clean::clean(info) {
				eprintln!("{e}");
				std::process::exit(1);
			}
		}

		MainCommands::Check {
			path,
			verbose,
			timings,
			usages,
			dump,
		} => {
			let info = build::BuildInfo {
				path: &path,
				opt_level: OptLevel::O0,
				variant: BuildVariant::Debug,
				start_routine: BuildStartRoutine::CQRT,
				target: None,
				rtl: None,
				reloc: RelocMode::PIC,
				mcmodel: CodeModel::Small,
				verbose,
				timings,
				usages,
				dump,
				check_only: true,
				dolink: false,
				test: false,
			};

			if let Err(e) = build::build(info) {
				eprintln!("{e}");
				std::process::exit(1);
			}
		}

		MainCommands::Explain { code } => {
			if !qwc_explain::explain(&code) {
				std::process::exit(1);
			}
		}

		MainCommands::Fmt { args } => {
			exec::launch_external("qw-fmt", exec::fmt_candidates(), &args);
		}

		MainCommands::Lsp { args } => {
			exec::launch_external("qw-lsp", exec::lsp_candidates(), &args);
		}
	}
}


#[derive(ValueEnum, Debug, Clone, PartialEq)]
#[value(rename_all = "uppercase")]
pub enum OptLevel {
	#[value(alias = "0")]
	O0,
	#[value(alias = "1")]
	O1,
	#[value(alias = "2")]
	O2,
	#[value(alias = "3")]
	O3,
}

#[derive(ValueEnum, Clone, Debug)]
enum BuildVariant {
	Debug,
	Release,
	RelWithDebInfo,
}

#[allow(clippy::upper_case_acronyms)]
#[derive(ValueEnum, Clone, Debug)]
enum BuildStartRoutine {
	CRT,
	QRT,
	CQRT,
}

#[derive(ValueEnum, Clone, Debug)]
pub enum RelocMode {
	PIC,
	Static,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkMode {
	Exec,
	Shared,
}

#[derive(ValueEnum, Clone, Debug)]
pub enum CodeModel {
	Small,
	Medium,
	Large,
	Kernel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, ValueEnum)]
enum DumpStage {
	Ast,
	Scope,
	Hir,
	Export,
	Mir,
	Lir,
	Opt,
	Target,
}
