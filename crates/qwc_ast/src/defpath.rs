// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_string_interner::Sid;

use crate::DefPathId;


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum DefPath {
	Root(Sid),

	Path { base: DefPathId, name: Sid },

	Impl(DefPathId),
	Generic(DefPathId),
	Use(DefPathId),
}
