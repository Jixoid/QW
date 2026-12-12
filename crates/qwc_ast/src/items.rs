// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::Span;

use crate::{DefPathId, ExprId, FieldRng, ItemRng, ThingRng, TypeId, ident::Ident};


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum Visibility {
	Inherited,
	Public,
	Private,
	Protected,
	Crate,
	Super,
	Group,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum ItemKind {
	/// Global Variable Decl
	///
	/// To define constant value: `let pi: f32 = 3.14;`
	///
	/// To define variable: `var a: bool = true;`
	///
	/// Only shader memory (`![workgroup] var a: [u32; 64];`) has no value.
	Let {
		kind: Option<TypeId>,
		value: Option<ExprId>,
		ism: bool,
	},

	/// Function Decl
	///
	/// To define static function: `fun main() {...}`
	///
	Fun {
		kind: TypeId,
		blok: Option<ExprId>,
	},

	/// Task Decl
	///
	/// To define static task: `task do_it() {...}`
	///
	Task {
		kind: TypeId,
		blok: Option<ExprId>,
	},

	/// Using Decl
	///
	/// e.g., `using IVec = std::Vec<i32>;`, or `![lang = "type::i32"] using i32;` whose type the
	/// compiler defines
	///
	Using(Option<TypeId>),

	/// Hidden Using Decl
	///
	/// e.g., `struct A {...}`
	///
	ItemTy(TypeId),

	// Module
	Krate(ItemRng),
	Module(ItemRng),
	ModuleUnloaded,
	ModuleFile(ItemRng, u16 /* fid */),

	// Generic
	Generic {
		params: ThingRng, /* Name | NamedType */
		reqs: ThingRng,   /* NamedTypeList */
		ctn: ItemRng,
	},

	// Impl
	Impl {
		type_ty: TypeId,
		trait_ty: Option<TypeId>,
		ctn: FieldRng,
	},

	// Import
	Import(ThingRng),
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct Item {
	pub pos: Span,
	pub vis: Visibility,
	pub name: Option<Ident>,
	pub kind: ItemKind,
	pub path: DefPathId,
}
