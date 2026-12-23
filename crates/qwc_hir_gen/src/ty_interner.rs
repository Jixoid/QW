// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_hir::{
	ExprId, ItemId, Krate, Layout, Lifetime, PushOkApi, Rng, Type, TypeAttr, TypeId, TypeKind,
	ViewMask,
};
use rustc_hash::FxHashMap;


type RefKey = (TypeId, bool, bool, Option<ExprId>, Lifetime, ViewMask);

pub struct TypeInterner {
	ty_meta: FxHashMap<TypeId, TypeId>,

	ty_ref: FxHashMap<RefKey, TypeId>,
	ty_ptr: FxHashMap<(TypeId, bool, Option<ExprId>), TypeId>,

	ty_trait_from: FxHashMap<(TypeId, TypeId), TypeId>,
	ty_dyn_trait: FxHashMap<TypeId, TypeId>,

	ty_slice: FxHashMap<TypeId, TypeId>,
	ty_vscale: FxHashMap<TypeId, TypeId>,

	ty_range: FxHashMap<TypeId, TypeId>,

	ty_generic_type: FxHashMap<(ItemId, u32), TypeId>,

	/// The integers whose width `core` does not bind.
	ty_int: FxHashMap<(u16, bool), TypeId>,
}


impl TypeInterner {
	pub fn new() -> Self {
		Self {
			ty_meta: FxHashMap::default(),
			ty_ref: FxHashMap::default(),
			ty_ptr: FxHashMap::default(),
			ty_trait_from: FxHashMap::default(),
			ty_dyn_trait: FxHashMap::default(),
			ty_slice: FxHashMap::default(),
			ty_vscale: FxHashMap::default(),
			ty_range: FxHashMap::default(),
			ty_generic_type: FxHashMap::default(),
			ty_int: FxHashMap::default(),
		}
	}

	/// The integer of `bits` bits, and whether the crate names it for the first time.
	pub fn ty_int(&mut self, cre: &mut Krate, bits: u16, signed: bool) -> (TypeId, bool) {
		use std::collections::hash_map::Entry;

		match self.ty_int.entry((bits, signed)) {
			Entry::Occupied(entry) => (*entry.get(), false),
			Entry::Vacant(entry) => {
				let this = Type {
					kind: TypeKind::Int(bits, signed),
					layout: Layout::STATIC,
					attr: TypeAttr::empty(),
				};
				(*entry.insert(this.push(cre)), true)
			}
		}
	}

	pub fn ty_meta(&mut self, cre: &mut Krate, id: TypeId) -> TypeId {
		use std::collections::hash_map::Entry;

		match self.ty_meta.entry(id) {
			Entry::Occupied(entry) => *entry.get(),
			Entry::Vacant(entry) => {
				let this = Type {
					kind: TypeKind::Meta(id),
					layout: Layout::META,
					attr: TypeAttr::empty(),
				};

				let id = cre.push(this);

				entry.insert(id);
				id
			}
		}
	}

	pub fn ty_ref(
		&mut self,
		cre: &mut Krate,
		id: TypeId,
		ism: bool,
		addrspace: Option<ExprId>,
	) -> TypeId {
		self.ty_ref_lt(cre, id, ism, addrspace, Lifetime::Elided)
	}

	pub fn ty_ref_lt(
		&mut self,
		cre: &mut Krate,
		id: TypeId,
		ism: bool,
		addrspace: Option<ExprId>,
		lifetime: Lifetime,
	) -> TypeId {
		self.ty_ref_view(cre, id, ism, addrspace, lifetime, ViewMask::NONE)
	}

	pub fn ty_ref_view(
		&mut self,
		cre: &mut Krate,
		id: TypeId,
		ism: bool,
		addrspace: Option<ExprId>,
		lifetime: Lifetime,
		view: ViewMask,
	) -> TypeId {
		self.ty_ref_full(cre, id, ism, false, addrspace, lifetime, view)
	}

	#[allow(clippy::too_many_arguments)]
	pub fn ty_ref_full(
		&mut self,
		cre: &mut Krate,
		id: TypeId,
		ism: bool,
		poly_mut: bool,
		addrspace: Option<ExprId>,
		lifetime: Lifetime,
		view: ViewMask,
	) -> TypeId {
		use std::collections::hash_map::Entry;

		match self
			.ty_ref
			.entry((id, ism, poly_mut, addrspace, lifetime, view))
		{
			Entry::Occupied(entry) => *entry.get(),
			Entry::Vacant(entry) => {
				let this = Type {
					kind: TypeKind::Ref {
						kind: id,
						ism,
						poly_mut,
						addrspace,
						lifetime,
						view,
					},
					layout: Layout::STATIC,
					attr: TypeAttr::empty(),
				};

				let id = cre.push(this);

				entry.insert(id);
				id
			}
		}
	}

	pub fn ty_ptr(
		&mut self,
		cre: &mut Krate,
		id: TypeId,
		ism: bool,
		addrspace: Option<ExprId>,
	) -> TypeId {
		use std::collections::hash_map::Entry;

		match self.ty_ptr.entry((id, ism, addrspace)) {
			Entry::Occupied(entry) => *entry.get(),
			Entry::Vacant(entry) => {
				let this = Type {
					kind: TypeKind::Ptr {
						kind: id,
						ism,
						addrspace,
					},
					layout: Layout::STATIC,
					attr: TypeAttr::empty(),
				};

				let id = cre.push(this);

				entry.insert(id);
				id
			}
		}
	}

	pub fn ty_trait_from(&mut self, cre: &mut Krate, id: TypeId, trait_ty: TypeId) -> TypeId {
		use std::collections::hash_map::Entry;

		match self.ty_trait_from.entry((id, trait_ty)) {
			Entry::Occupied(entry) => *entry.get(),
			Entry::Vacant(entry) => {
				let this = Type {
					kind: TypeKind::TraitFrom {
						hidden: id,
						trait_ty,
					},
					layout: Layout::STATIC,
					attr: TypeAttr::empty(),
				};

				let id = cre.push(this);

				entry.insert(id);
				id
			}
		}
	}

	pub fn ty_dyn_trait(&mut self, cre: &mut Krate, trait_ty: TypeId) -> TypeId {
		use std::collections::hash_map::Entry;
		match self.ty_dyn_trait.entry(trait_ty) {
			Entry::Occupied(entry) => *entry.get(),
			Entry::Vacant(entry) => {
				let id = cre.push(Type {
					kind: TypeKind::DynTrait(trait_ty, Rng::empty(cre.cid())),
					layout: Layout::STATIC,
					attr: TypeAttr::empty(),
				});
				entry.insert(id);
				id
			}
		}
	}

	pub fn ty_slice(&mut self, cre: &mut Krate, id: TypeId) -> TypeId {
		use std::collections::hash_map::Entry;

		match self.ty_slice.entry(id) {
			Entry::Occupied(entry) => *entry.get(),
			Entry::Vacant(entry) => {
				let this = Type {
					kind: TypeKind::Slice(id),
					layout: Layout::STATIC,
					attr: TypeAttr::empty(),
				};

				let id = cre.push(this);

				entry.insert(id);
				id
			}
		}
	}

	pub fn ty_vscale(&mut self, cre: &mut Krate, id: TypeId) -> TypeId {
		use std::collections::hash_map::Entry;

		match self.ty_vscale.entry(id) {
			Entry::Occupied(entry) => *entry.get(),
			Entry::Vacant(entry) => {
				let this = Type {
					kind: TypeKind::VScale(id),
					layout: Layout::STATIC,
					attr: TypeAttr::empty(),
				};

				let id = cre.push(this);

				entry.insert(id);
				id
			}
		}
	}

	pub fn ty_range(&mut self, cre: &mut Krate, id: TypeId) -> TypeId {
		use std::collections::hash_map::Entry;

		match self.ty_range.entry(id) {
			Entry::Occupied(entry) => *entry.get(),
			Entry::Vacant(entry) => {
				let this = Type {
					kind: TypeKind::Range(id),
					layout: Layout::STATIC,
					attr: TypeAttr::empty(),
				};

				let id = cre.push(this);

				entry.insert(id);
				id
			}
		}
	}

	pub fn ty_generic_type(&mut self, cre: &mut Krate, generic: ItemId, idx: u32) -> TypeId {
		use std::collections::hash_map::Entry;

		match self.ty_generic_type.entry((generic, idx)) {
			Entry::Occupied(entry) => *entry.get(),
			Entry::Vacant(entry) => {
				let this = Type {
					kind: TypeKind::GenericType { generic, idx },
					layout: Layout::STATIC,
					attr: TypeAttr::empty(),
				};

				let id = cre.push(this);

				entry.insert(id);
				id
			}
		}
	}
}
