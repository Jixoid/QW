// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::Span;

use crate::{AnyRng, DefPathId, ExprId, FieldRng, Ident, ThingRng, TypeId, TypeRng};


pub enum FunAttrs {
	Pure = 0x01,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum Lifetime {
	/// No explicit lifetime written (`&T`).
	Elided,
	/// `&.a T` or `&.static T`.
	Named(Ident),
	/// `&._ T`.
	Anon(Span),
	/// `&@x T` (parameter-bound lifetime in return type).
	Param(Ident),
	/// `&@(x, y) T` (intersection of parameter lifetimes in return type).
	Params(ThingRng, Span),
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum SamReceiver {
	/// No receiver specified (`Trait(A, B) -> R`).
	None,
	/// Owned `self` receiver (`Trait(self, A) -> R`).
	ByValue,
	/// Shared `&` / `&self` receiver (`Trait(&, A) -> R`).
	Ref,
	/// Unique `&uniq` / `&uniq self` receiver (`Trait(&uniq, A) -> R`).
	RefUniq,
	/// Polymorphic `&?uniq` / `&?uniq self` receiver (`Trait(&?uniq, A) -> R`).
	RefPoly,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum TypeKind {
	// Must Resolve
	Nick(Ident),
	Path(TypeRng),

	// Pointer
	Ptr {
		kind: TypeId,
		ism: bool,
		addrspace: Option<(ExprId, Span)>,
	},
	Ref {
		kind: TypeId,
		ism: bool,
		poly_mut: bool,
		addrspace: Option<(ExprId, Span)>,
		lifetime: Lifetime,
		view: Option<ThingRng>, /* ViewField */
	},

	/// Vector
	Vector(TypeId, ExprId),
	VScale(TypeId),

	// Sequential
	Array(TypeId, ExprId),
	Slice(TypeId),

	// Must Context
	Type,
	SelfT,

	// Basic
	Unit,
	Never,
	Range(TypeId),

	// Variant
	Option(TypeId),
	Result {
		sub: TypeId,
		err: TypeId,
	},
	Variant {
		fields: ThingRng, /* Name | NamedType */
		path: DefPathId,
	},

	// Enum
	Enum {
		repr: Option<TypeId>,
		fields: ThingRng, /* Name | NamedExpr */
		path: DefPathId,
	},
	Flags {
		repr: Option<TypeId>,
		fields: ThingRng, /* Name | NamedExpr */
		path: DefPathId,
	},

	// Combinated
	Struct {
		vars: ThingRng, /* NamedType => name: type */
		path: DefPathId,
	},
	Tuple {
		vars: TypeRng,
		path: DefPathId,
	},
	TupleAnon(TypeRng),

	// Impl
	Dyn(TypeId),
	Trait {
		fields: FieldRng,
		reqs: TypeRng,
		path: DefPathId,
	},

	// Function
	Fun {
		self_kind: Option<TypeId>,
		args: ThingRng, /* NamedType */
		ret: Option<TypeId>,
		attr: u8, /* FunAttrs */
		/// The last `named` parameters are given by name (`?active: bool`).
		named: u16,
	},
	Task {
		self_kind: Option<TypeId>,
		args: ThingRng, /* NamedType */
		ret: Option<TypeId>,
		attr: u8, /* FunAttrs */
	},
	Init {
		args: ThingRng, /* NamedType */
		attr: u8,       /* FunAttrs */
	},
	Fini {
		args: ThingRng, /* NamedType */
		attr: u8,       /* FunAttrs */
	},

	// Specialize
	Spec {
		base: TypeId,
		args: AnyRng, /* TypeId | ExprId */
	},
	/// Parenthesized SAM trait syntax: `Trait(receiver?, Arg1, ...) -> Ret?`.
	Sam {
		base: TypeId,
		receiver: SamReceiver,
		args: TypeRng,
		ret: Option<TypeId>,
	},
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct Type {
	pub pos: Span,
	pub kind: TypeKind,
}
