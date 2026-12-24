// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::Span;

use crate::{ExprId, ExprRng, Ident, ThingId, ThingRng, TypeId, TypeRng, Visibility};


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum ThingKind {
	Name(Ident),
	List(ThingRng),
	Path(ThingRng),

	Wildcard,
	Crate,
	Super,
	Self_,

	NamedExpr(Ident, ExprId),
	NamedType(Ident, TypeId),
	DefaultType(Ident, TypeId),

	Alias(ThingId, Ident),

	TypeVis(TypeId, Visibility),

	NamedTypeVis(Ident, Visibility, TypeId),

	NamedTypeList(Ident, TypeRng),
	NamedExprList(Ident, ExprRng),

	MatchArm(
		ExprId,         /* pat */
		Option<ExprId>, /* guard */
		ExprId,         /* body */
	),

	/// Field entry inside a partial borrow view (`&{data, uniq stat} T`).
	ViewField(Ident, bool /* ism */),
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct Thing {
	pub kind: ThingKind,
	pub pos: Span,
}
