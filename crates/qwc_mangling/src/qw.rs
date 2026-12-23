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


pub struct ManglerQW;

impl Mangler for ManglerQW {
	fn generate(cre: &Krate, deps: &Deps, sin: &StrInterner, id: DefPathId) -> String {
		let body = read(cre, deps, sin, id);
		format!("qw_{}", body.trim_start_matches('_'))
	}
}


fn read(cre: &Krate, deps: &Deps, sin: &StrInterner, id: DefPathId) -> String {
	let target_cre = if id.cid() == cre.cid() {
		cre
	} else {
		deps.get(id.cid())
	};
	let it = *target_cre.get(id);

	match it {
		DefPath::Root(name) => {
			let str = sin.str(name);
			format!("{}{}", str.len(), str)
		}

		DefPath::Path { base, name } => {
			let str = sin.str(name);
			let str = format!("{}{}", str.len(), str);

			format!("{}{}", read(cre, deps, sin, base), str)
		}

		DefPath::Impl { base, spec } => {
			format!(
				"_impl_{}_{}",
				read(cre, deps, sin, base),
				read(cre, deps, sin, spec)
			)
		}

		DefPath::Spec { base, key, .. } => {
			format!("_spec_{}_{key:016x}", read(cre, deps, sin, base))
		}

		DefPath::Closure { base, idx } => format!("{}_closure_{idx}", read(cre, deps, sin, base)),

		DefPath::AnonymousTuple(rng) => {
			let parts = target_cre
				.extra_get(rng)
				.map(|id| read(cre, deps, sin, id))
				.collect::<Vec<_>>();
			format!("_tup_{}_{}", parts.len(), parts.join("_"))
		}
	}
}
