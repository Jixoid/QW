// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_serial_macro::{Decode, Encode};
use qwc_string_interner::Sid;

use crate::{AnyRng, CID, DefPathId, DefPathRng, ItemId, Krate, TypeId};


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum SpecOrigin {
	Item(ItemId),
	Type(TypeId),
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum DefPath {
	Root(Sid),
	Path {
		base: DefPathId,
		name: Sid,
	},
	Impl {
		base: DefPathId,
		spec: DefPathId,
	},
	Spec {
		base: DefPathId,
		generic: ItemId,
		origin: SpecOrigin,
		args: AnyRng,
		key: u64,
	},
	AnonymousTuple(DefPathRng),
	/// The closure number `idx` of its crate.
	Closure {
		base: DefPathId,
		idx: u32,
	},
}

impl DefPath {
	/// Whether this is the path of a closure or of an instance of one.
	pub fn is_closure<'a>(mut self, krate: impl Fn(CID) -> &'a Krate) -> bool {
		while let DefPath::Spec { base, .. } = self {
			self = *krate(base.cid()).get(base);
		}
		matches!(self, DefPath::Closure { .. })
	}
}
