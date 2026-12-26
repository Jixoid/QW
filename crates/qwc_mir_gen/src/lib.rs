// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


mod builder;
mod conv;

mod lower;
mod ops;
mod params;
mod symbols;

use qwc_hir as hir;
use qwc_mir as mir;
use qwc_string_interner::StrInterner;

use conv::TypeConv;
use symbols::Gen;


pub struct MirGen;

impl MirGen {
	/// Lowers what `hir_cre` holds: its functions, its variables, and its templates to be checked.
	/// With `whole`, what it uses of other crates comes along.
	pub fn lower(
		hir_cre: &hir::Krate,
		deps: &hir::Deps,
		sin: &StrInterner,
		whole: bool,
	) -> mir::Krate {
		let mut it = Gen::new(hir_cre, deps, sin, whole);
		if let Some(root) = hir_cre.root() {
			lower::lower_item(&mut it, root, true);
			lower::lower_instances(&mut it);
		}
		it.finish()
	}
}

fn krate_of<'a>(cre: &'a hir::Krate, deps: &'a hir::Deps, cid: hir::CID) -> &'a hir::Krate {
	if cid == cre.cid() { cre } else { deps.get(cid) }
}
