// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::cell::RefCell;
use qwc_arena::Files;
use qwc_diagnostic::Summary;

use crate::Error;


/// Prints diagnostics and keeps their text, so that a build that is skipped because nothing
/// changed can still show the warnings.
#[derive(Default)]
pub struct Report {
	shown: RefCell<String>,
}

impl Report {
	pub const FILE: &'static str = "out.diag";

	/// Fails when there are errors among them.
	pub fn show(&self, sum: &Summary, far: &Files) -> Result<(), Error> {
		if sum.is_empty() {
			return Ok(());
		}

		let mut text = String::new();
		for emsg in sum {
			text += &format!("{}\n", emsg.display_human(far));
		}
		text += &sum.to_string();
		eprint!("{text}");
		*self.shown.borrow_mut() += &text;

		match sum.sumerr() {
			0 => Ok(()),
			_ => Err(Error::New | ""),
		}
	}

	pub fn into_text(self) -> String {
		self.shown.into_inner()
	}
}
