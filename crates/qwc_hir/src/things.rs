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

use crate::{Const, ExprId, LangKey, TypeId};


#[derive(Debug, Copy, Clone, PartialEq, Encode, Decode)]
pub enum Thing {
	Name(Sid),

	NamedType(Sid, TypeId),
	DefaultType(Sid, TypeId),
	NamedExpr(Sid, ExprId),
	NamedConst(Sid, Const),
	/// A case of a variant: its name, its payload and the `case::` key it is bound to.
	Case(Sid, TypeId, Option<LangKey>),
	/// `reqs ty: trait_ty`; `types` are the associated types the requirement fixes, by name.
	Require {
		ty: TypeId,
		trait_ty: TypeId,
		types: crate::ThingRng,
	},
}
