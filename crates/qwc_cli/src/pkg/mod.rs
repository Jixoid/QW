// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::path::PathBuf;

use owo_colors::OwoColorize;
use clap::Subcommand;

pub mod install;


#[derive(Subcommand)]
pub enum PkgCommands {
  #[command(alias = "i")]
  /// Install to system
  Install {
    /// Project path
    #[arg(long, default_value = ".")]
    path: PathBuf,

    /// Install to user local
    #[arg(short, long)]
    force: bool
  }
}


pub fn pkg_cmd(cmd: PkgCommands) {
  match cmd {

    PkgCommands::Install{path, force} => {
      let info = install::InstallInfo {
        path: path.to_str().unwrap_or("").to_string(),
        force,
      };

      match install::install(info) {
        Ok(()) => (),
        Err(e) => {
          eprintln!("{}{} {}", "error".red().bold(), ":".bright_black(), e);
          std::process::exit(1);
        }
      }
    }

  }
}
