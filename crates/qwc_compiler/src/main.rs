/*
	This file is part of QAOS

	This file is licensed under the GNU General Public License version 3 (GPL3).

	You should have received a copy of the GNU General Public License
	along with QAOS. If not, see <https://www.gnu.org/licenses/>.

	Copyright (c) 2025-2026 by Kadir Aydın.
*/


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
