// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_string_interner::Sid;
use crate::ExportMap;


#[derive(Clone, Copy)]
pub struct Imod<'a> {
	pub name: Sid,
	pub expmap: &'a ExportMap,
}

impl<'a> Imod<'a> {
	pub fn new(name: Sid, expmap: &'a ExportMap) -> Self {
		Self { name, expmap }
	}
}
