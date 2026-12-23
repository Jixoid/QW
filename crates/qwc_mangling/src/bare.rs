// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_hir::{DefPath, DefPathId, Deps, Krate};
use qwc_string_interner::StrInterner;

use crate::Mangler;


pub struct ManglerBare;

impl Mangler for ManglerBare {
	fn generate(cre: &Krate, deps: &Deps, sin: &StrInterner, id: DefPathId) -> String {
		let target_cre = if id.cid() == cre.cid() {
			cre
		} else {
			deps.get(id.cid())
		};
		let it = *target_cre.get(id);

		match it {
			DefPath::Root(name) => sin.str(name).to_string(),
			DefPath::Path { name, .. } => sin.str(name).to_string(),
			DefPath::Impl { base, .. } => Self::generate(cre, deps, sin, base),
			DefPath::Spec { base, key, .. } => {
				format!("{}_{key:016x}", Self::generate(cre, deps, sin, base))
			}
			DefPath::Closure { idx, .. } => format!("closure_{idx}"),
			DefPath::AnonymousTuple(..) => String::from("tuple"),
		}
	}
}
