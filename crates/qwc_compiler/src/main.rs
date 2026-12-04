// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use clap::Parser;
use qwc_compiler::{CompilerCli, run};
use qwc_diagnostic::ICE;


fn main() {
	ICE::register();
	let cli = CompilerCli::parse();
	if let Err(e) = run(cli) {
		eprintln!("{e}");
		std::process::exit(1);
	}
}
