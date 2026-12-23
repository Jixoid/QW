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
use qwc_hir as hir;
use qwc_mir as mir;
use qwc_mir_gen::TypeInfo;
use qwc_string_interner::StrInterner;


pub struct BorrowChecker;

impl BorrowChecker {
	/// Runs Move/Copy/`![linear]` analysis, Drop elaboration, and Polonius borrow checking on every
	/// MIR body in `mir_cre`.
	pub fn check(
		hir_cre: &hir::Krate,
		deps: &hir::Deps,
		mir_cre: &mut mir::Krate,
		ty_info: &TypeInfo,
		sin: &StrInterner,
		sum: &mut Summary,
	) {
		// What is wrong with a template is wrong with each instance.
		let mut instances = Summary::new();
		for body in &mut mir_cre.bodies {
			let path = hir_cre.get(body.item).path;
			let sum = match hir_cre.get(path) {
				hir::DefPath::Spec { .. } => &mut instances,
				_ => &mut *sum,
			};
			move_check::MoveCheck::check_and_elaborate(hir_cre, deps, body, ty_info, sin, sum);
			loan_check::check_borrows(hir_cre, deps, body, ty_info, sin, sum);
		}
		sum.add_unseen(instances);
	}
}
