// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_hir::{AnyId, CID, ItemId, TypeId};
use qwc_serial_macro::{Decode, Encode};
use rustc_hash::FxHashMap;

use crate::ScopeKindHir;


#[derive(Clone, Encode, Decode)]
pub struct ExportMap {
	pub(crate) cid: CID,
	pub(crate) root: Option<ItemId>,
	pub(crate) map: FxHashMap<AnyId, Export>,
	/// The cases of the types this crate declares.
	pub(crate) members: FxHashMap<TypeId, Vec<String>>,
	pub symbols: FxHashMap<ItemId, String>,
}


impl ExportMap {
	pub fn new(cid: CID, root: Option<ItemId>) -> Self {
		Self {
			cid,
			root,
			map: FxHashMap::default(),
			members: FxHashMap::default(),
			symbols: FxHashMap::default(),
		}
	}

	pub fn cid(&self) -> CID {
		self.cid
	}

	pub fn root(&self) -> Option<ItemId> {
		self.root
	}

	pub fn symbol(&self, id: &ItemId) -> Option<&str> {
		self.symbols.get(id).map(|s| s.as_str())
	}

	pub fn add_symbol(&mut self, id: ItemId, name: String) {
		self.symbols.insert(id, name);
	}

	pub fn get(&self, id: &AnyId) -> Option<&Export> {
		self.map.get(id)
	}

	/// The names of the cases of `ty`, an `enum`, `flags` or `variant` of this crate.
	pub fn members(&self, ty: TypeId) -> Option<&[String]> {
		self.members.get(&ty).map(Vec::as_slice)
	}

	pub fn iter(&self) -> impl Iterator<Item = (&AnyId, &Export)> {
		self.map.iter()
	}

	pub fn len(&self) -> usize {
		self.map.len()
	}

	pub fn is_empty(&self) -> bool {
		self.map.is_empty()
	}

	pub fn dump<'a>(
		&'a self,
		cre: &'a qwc_hir::Krate,
		sin: &'a qwc_string_interner::StrInterner,
		root: AnyId,
	) -> crate::dump_exp::Dump<'a> {
		crate::dump_exp::Dump {
			exp: self,
			cre,
			deps: None,
			sin,
			root,
		}
	}
}


#[derive(Clone, Copy, Debug, Encode, Decode)]
pub enum ExportKind {
	Type(TypeId),
	GenericType(ItemId, TypeId),

	Expr(ItemId, TypeId),
	GenericExpr(ItemId, ItemId, TypeId),

	/// The case of a type at an index, and the generic block of that type.
	Member(Option<ItemId>, TypeId, u32),

	NameSpace(ItemId),
}

impl From<ExportKind> for ScopeKindHir {
	fn from(kind: ExportKind) -> Self {
		match kind {
			ExportKind::Type(ty) => Self::Type(ty),
			ExportKind::GenericType(generic, ty) => Self::GenericType(generic, ty),
			ExportKind::Expr(item, ty) => Self::Expr(item, ty),
			ExportKind::GenericExpr(generic, item, ty) => Self::GenericExpr(generic, item, ty),
			ExportKind::Member(generic, ty, idx) => Self::Member(generic, ty, idx),
			ExportKind::NameSpace(item) => Self::Module(item),
		}
	}
}


#[derive(Clone, Encode, Decode)]
pub struct Export {
	pub parent: Option<AnyId>,
	pub(crate) map: FxHashMap<String, ExportKind>,
}

impl Export {
	#[cfg(feature = "unit-internal")]
	pub fn from_raw(parent: Option<AnyId>, map: FxHashMap<String, ExportKind>) -> Self {
		Self { parent, map }
	}

	pub fn new(parent: Option<AnyId>) -> Self {
		Self {
			parent,
			map: FxHashMap::default(),
		}
	}

	pub fn insert(&mut self, name: String, kind: ExportKind) {
		self.map.insert(name, kind);
	}

	pub fn get(&self, name: &str) -> Option<&ExportKind> {
		self.map.get(name)
	}

	pub fn iter(&self) -> impl Iterator<Item = (&String, &ExportKind)> {
		self.map.iter()
	}

	pub fn len(&self) -> usize {
		self.map.len()
	}

	pub fn is_empty(&self) -> bool {
		self.map.is_empty()
	}
}
