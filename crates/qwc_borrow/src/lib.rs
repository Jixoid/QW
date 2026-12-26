// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


mod loan_check;
mod move_check;

use qwc_diagnostic::Summary;
use qwc_mir as mir;
use qwc_string_interner::StrInterner;


pub struct BorrowChecker;

impl BorrowChecker {
	/// Runs Move/Copy/`![linear]` analysis, Drop elaboration, and Polonius borrow checking on every
	/// MIR body in `mir_cre`.
	pub fn check(mir_cre: &mut mir::Krate, sin: &StrInterner, sum: &mut Summary) {
		// What is wrong with a template is wrong with each instance.
		let mut instances = Summary::new();
		let mut foreign = Summary::new();
		let types = &mir_cre.types;
		for body in &mut mir_cre.bodies {
			let sum = match (body.foreign, body.instance) {
				(true, _) => &mut foreign,
				(false, true) => &mut instances,
				(false, false) => &mut *sum,
			};
			move_check::MoveCheck::check_and_elaborate(types, body, sin, sum);
			if !body.foreign {
				loan_check::check_borrows(types, body, sin, sum);
			}
		}
		sum.add_unseen(instances);
	}
}
