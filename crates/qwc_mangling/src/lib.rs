// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_hir::{DefPathId, Deps, Krate};
use qwc_string_interner::StrInterner;

mod qw;
pub use qw::ManglerQW;

mod bare;
pub use bare::ManglerBare;


pub trait Mangler {
	fn generate(cre: &Krate, deps: &Deps, sin: &StrInterner, id: DefPathId) -> String;
}
