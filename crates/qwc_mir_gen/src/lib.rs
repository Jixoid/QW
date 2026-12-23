// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


mod builder;
mod lower;
pub mod ty_info;

use qwc_diagnostic::Summary;
use qwc_hir as hir;
use qwc_mir as mir;
use qwc_string_interner::StrInterner;

pub use ty_info::{TypeInfo, krate_of};


pub struct MirGen;

impl MirGen {
	/// Lowers all non-template function and method bodies in `hir_cre` into high-level `qwc_mir`.
	pub fn lower(
		hir_cre: &hir::Krate,
		deps: &hir::Deps,
		sin: &StrInterner,
	) -> (mir::Krate, TypeInfo, Summary) {
		let mut sum = Summary::default();
		let ty_info = TypeInfo::build(hir_cre, deps, &mut sum);
		let mut mir_cre = mir::Krate {
			drop_fns: ty_info.drop_fns().clone(),
			..Default::default()
		};

		if let Some(root) = hir_cre.root() {
			lower::lower_item(hir_cre, deps, &ty_info, sin, &mut mir_cre, root, false);
			lower::lower_instances(hir_cre, deps, &ty_info, sin, &mut mir_cre);
		}

		(mir_cre, ty_info, sum)
	}
}
