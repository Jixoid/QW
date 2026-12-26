// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::path::PathBuf;

use clap::{Parser, ValueEnum};
use owo_colors::OwoColorize;
use qwc_target::{Arch, Triple, get_dialect};

pub mod compile;
pub mod error;
mod harness;
pub mod report;
pub mod units;

pub use error::Error;


#[derive(Parser, Debug)]
#[command(name = "qw-compiler", version, about = "QW standalone compiler")]
pub struct CompilerCli {
	/// Directory or file to compile
	#[arg(long, default_value = ".")]
	pub path: PathBuf,

	/// Output directory
	#[arg(long)]
	pub outdir: Option<PathBuf>,

	/// Output file path
	#[arg(short = 'o', long = "out")]
	pub out: Option<PathBuf>,

	/// External dependencies (format: NAME=PATH_TO_DIR)
	#[arg(long = "dep", value_name = "NAME=PATH")]
	pub deps: Vec<String>,

	/// A crate that a dependency needs and this one may not name (format: NAME=PATH_TO_DIR)
	#[arg(long = "indirect-dep", value_name = "NAME=PATH")]
	pub indirect_deps: Vec<String>,

	/// Optimization Level
	#[arg(short = 'O', default_value = "O0", default_missing_value = "O1", num_args = 0..=1)]
	pub opt_level: OptLevel,

	/// Leave a pass of the optimizer out, to find the one at fault
	#[arg(long = "skip-pass", value_name = "NAME", hide = true)]
	pub skip_passes: Vec<String>,

	/// Target build destination
	#[arg(long, default_value = "debug")]
	pub variant: BuildVariant,

	/// Select start routine (only executable)
	#[arg(long, default_value = "cqrt")]
	pub start_routine: BuildStartRoutine,

	/// Target machine arch
	#[arg(long)]
	pub arch: Option<String>,

	/// Target triple (e.g. aarch64-linux-android, x86_64-linux-gnu)
	#[arg(long)]
	pub target: Option<String>,

	/// RTL Source
	#[arg(long)]
	pub rtl: Option<String>,

	/// PIC or Static
	#[arg(long, default_value = "pic")]
	pub reloc: RelocMode,

	/// Code Model
	#[arg(long, default_value = "small")]
	pub mcmodel: CodeModel,

	/// Link output type (executable or shared library)
	#[arg(long, value_enum, default_value = "exec")]
	pub link: LinkMode,

	/// Execute after build
	#[arg(long, short = 'e')]
	pub exec: bool,

	/// Only check syntax and semantics without generating code
	#[arg(long)]
	pub check_only: bool,

	/// Skip the link step
	#[arg(long)]
	pub no_link: bool,

	/// Build the program that runs the crate's tests instead, one per start: that with the number
	/// in `QW_TEST`, by the order in `out.tests`
	#[arg(long)]
	pub test: bool,

	/// Override crate name
	#[arg(long)]
	pub krate_name: Option<String>,

	/// Display execution times for each compiler phase
	#[arg(long)]
	pub timings: bool,

	/// Display memory storage for each compiler phase
	#[arg(long)]
	pub usages: bool,

	/// Use verbose output
	#[arg(short, long, action = clap::ArgAction::Count)]
	pub verbose: u8,

	#[arg(long, value_delimiter = ',', value_enum)]
	pub dump: Vec<DumpStage>,
}


pub fn run(cli: CompilerCli) -> Result<(), Error> {
	let variant_dir = match cli.variant {
		BuildVariant::Debug => "debug",
		BuildVariant::Release => "release",
		BuildVariant::RelWithDebInfo => "relwithdebinfo",
	};

	let outdir = cli.outdir.unwrap_or_else(|| {
		let base = if cli.path.is_file() {
			cli.path.parent().unwrap_or(&cli.path).to_path_buf()
		} else {
			cli.path.clone()
		};
		base.join("build").join(variant_dir)
	});

	let artifacts = |deps: &[String]| -> Vec<compile::DepArtifact> {
		deps
			.iter()
			.filter_map(|dep| dep.split_once('='))
			.map(|(name, path)| compile::DepArtifact {
				name: name.to_string(),
				path: PathBuf::from(path),
			})
			.collect()
	};
	let (deps, indirect) = (artifacts(&cli.deps), artifacts(&cli.indirect_deps));

	let triple = if let Some(target_str) = cli.target {
		let Some(t) = Triple::parse(&target_str) else {
			return Err(Error::New | format!("unknown target triple: {target_str}"));
		};
		t
	} else if let Some(arch) = cli.arch {
		let Some(arch) = Arch::parse_name(&arch) else {
			return Err(Error::New | format!("unknown arch: {arch}"));
		};
		let host = Triple::host();
		Triple(arch, host.1, host.2, host.3)
	} else {
		Triple::host()
	};
	let dialect = get_dialect(triple);

	let execute = if cli.link == LinkMode::Shared && cli.exec {
		eprintln!(
			"{}{} cannot execute a shared library; --exec is ignored",
			"warning".yellow().bold(),
			":".bright_black()
		);
		false
	} else {
		cli.exec
	};

	let info = compile::CompileInfo {
		path: &cli.path,
		outdir,
		outfile: cli.out,
		dialect,
		triple,
		opt_level: cli.opt_level,
		skip_passes: cli.skip_passes,
		variant: cli.variant,
		start_routine: cli.start_routine,
		rtl: cli.rtl,
		reloc: cli.reloc,
		mcmodel: cli.mcmodel,
		link: cli.link,
		verbose: cli.verbose,
		timings: cli.timings,
		usages: cli.usages,
		dump: cli.dump,
		check_only: cli.check_only,
		execute,
		deps,
		indirect,
		krate_name: cli.krate_name,
		dolink: !cli.no_link,
		test: cli.test,
	};

	compile::compile(info)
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
pub enum BuildVariant {
	Debug,
	Release,
	RelWithDebInfo,
}

#[allow(clippy::upper_case_acronyms)]
#[derive(ValueEnum, Clone, Debug)]
pub enum BuildStartRoutine {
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
pub enum DumpStage {
	Ast,
	Scope,
	Hir,
	Export,
	Mir,
	Lir,
	/// LIR as the optimizer leaves it
	Opt,
	Target,
}
