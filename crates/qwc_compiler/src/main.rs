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


/// Deeply nested code and generics recurse deeper than the main thread's stack allows, which is
/// only 1 MiB on Windows.
const STACK_SIZE: usize = 256 << 20;


fn main() {
	ICE::register();
	let cli = CompilerCli::parse();
	let compiler = std::thread::Builder::new()
		.name("compiler".into())
		.stack_size(STACK_SIZE)
		.spawn(move || run(cli).map_err(|e| e.to_string()))
		.expect("cannot start the compiler's thread");
	match compiler.join() {
		Ok(Ok(())) => {}
		Ok(Err(e)) => {
			eprintln!("{e}");
			std::process::exit(1);
		}
		// The panic is already reported.
		Err(_) => std::process::exit(101),
	}
}
