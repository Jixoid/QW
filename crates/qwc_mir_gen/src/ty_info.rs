// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{
	Label, Message, Summary,
	msg::{COPY_AND_DROP_CONFLICT, LINEAR_CANNOT_IMPL_X},
};
use qwc_hir::{self as hir, DefPathId, ItemId, LangKey, TypeAttr, TypeId, TypeKind};
use rustc_hash::{FxHashMap, FxHashSet};


/// Precomputed ownership traits (`Copy`, `Drop`, `![linear]`) for types in a crate.
#[derive(Debug, Default)]
pub struct TypeInfo {
	copy_paths: FxHashSet<DefPathId>,
	drop_paths: FxHashSet<DefPathId>,
	drop_fn_items: FxHashSet<ItemId>,
	drop_fn_by_type: FxHashMap<DefPathId, ItemId>,
	/// Structural `Copy` lang types (`Option`, `Result`, `Range`, `vecN`, `matN`).
	structural_copy_paths: FxHashSet<DefPathId>,
	copy_cache: FxHashMap<TypeId, bool>,
	linear_cache: FxHashMap<TypeId, bool>,
}

impl TypeInfo {
	pub fn build(cre: &hir::Krate, deps: &hir::Deps, sum: &mut Summary) -> Self {
		let mut info = Self::default();

		// Find lang trait DefPaths for Copy and Drop (from core or current crate).
		let copy_trait_path = find_lang_trait_path(cre, deps, LangKey::TraitCopy);
		let drop_trait_path = find_lang_trait_path(cre, deps, LangKey::TraitDrop);

		// Structural Copy lang types (vec2..4, mat2..4, Option, Result, Range).
		for key in [
			LangKey::TypeVec2,
			LangKey::TypeVec3,
			LangKey::TypeVec4,
			LangKey::TypeMat2,
			LangKey::TypeMat3,
			LangKey::TypeMat4,
			LangKey::TypeOption,
			LangKey::TypeResult,
			LangKey::TypeRange,
			LangKey::TypeOrdering,
			LangKey::TypeSimdMask,
			LangKey::TypeTexture2D,
			LangKey::TypeTextureCube,
			LangKey::TypeSampler,
			LangKey::TypeRWTexture2D,
		] {
			for p in find_lang_type_paths(cre, deps, key) {
				info.structural_copy_paths.insert(p);
			}
		}

		// Collect impls from dependencies first (no errors reported for deps).
		for dep in deps.iter() {
			info.collect_impls(dep, deps, copy_trait_path, drop_trait_path, None);
		}
		// Collect impls from current crate and validate conflicts.
		info.collect_impls(cre, deps, copy_trait_path, drop_trait_path, Some(sum));

		info
	}

	fn collect_impls(
		&mut self,
		cre: &hir::Krate,
		deps: &hir::Deps,
		copy_trait_path: Option<DefPathId>,
		drop_trait_path: Option<DefPathId>,
		mut sum: Option<&mut Summary>,
	) {
		for imp_id in cre.impl_items() {
			let imp = cre.get(imp_id);
			let hir::ItemKind::Impl {
				type_ty,
				trait_ty: Some(trait_ty),
				methods,
			} = imp.kind
			else {
				continue;
			};

			let Some(trt_path) = krate_of(cre, deps, trait_ty.cid()).get(trait_ty).path() else {
				continue;
			};
			let ty_node = krate_of(cre, deps, type_ty.cid()).get(type_ty);
			let Some(ty_path) = ty_node.path() else {
				continue;
			};
			let ty_is_linear = ty_node.attr.contains(TypeAttr::Linear);
			let err_span = qwc_diagnostic::Span::BUILTIN;

			if copy_trait_path.is_some_and(|p| same_base_path(cre, deps, trt_path, p)) {
				if ty_is_linear && let Some(s) = sum.as_deref_mut() {
					s.add(Message::error(
						LINEAR_CANNOT_IMPL_X.args(&["Copy"]),
						Label::new_pos(err_span),
					));
				}
				self.copy_paths.insert(ty_path);
				if self.drop_paths.contains(&ty_path)
					&& let Some(s) = sum.as_deref_mut()
				{
					s.add(Message::error(
						COPY_AND_DROP_CONFLICT,
						Label::new_pos(err_span),
					));
				}
			}

			if drop_trait_path.is_some_and(|p| same_base_path(cre, deps, trt_path, p)) {
				if ty_is_linear && let Some(s) = sum.as_deref_mut() {
					s.add(Message::error(
						LINEAR_CANNOT_IMPL_X.args(&["Drop"]),
						Label::new_pos(err_span),
					));
				}
				self.drop_paths.insert(ty_path);
				for mid in cre.extra_get(methods) {
					self.drop_fn_items.insert(mid);
					self.drop_fn_by_type.entry(ty_path).or_insert(mid);
				}
				if self.copy_paths.contains(&ty_path)
					&& let Some(s) = sum.as_deref_mut()
				{
					s.add(Message::error(
						COPY_AND_DROP_CONFLICT,
						Label::new_pos(err_span),
					));
				}
			}
		}
	}

	pub fn is_drop_fn(&self, item: ItemId) -> bool {
		self.drop_fn_items.contains(&item)
	}

	pub fn drop_fns(&self) -> &FxHashMap<DefPathId, ItemId> {
		&self.drop_fn_by_type
	}

	pub fn is_copy(&self, cre: &hir::Krate, deps: &hir::Deps, ty: TypeId) -> bool {
		if let Some(&cached) = self.copy_cache.get(&ty) {
			return cached;
		}
		let mut visiting = FxHashSet::default();
		self.is_copy_inner(cre, deps, ty, &mut visiting)
	}

	fn is_copy_inner(
		&self,
		cre: &hir::Krate,
		deps: &hir::Deps,
		ty: TypeId,
		visiting: &mut FxHashSet<TypeId>,
	) -> bool {
		if !visiting.insert(ty) {
			return false;
		}
		let owner = krate_of(cre, deps, ty.cid());
		let t = owner.get(ty);
		if t.attr.contains(TypeAttr::Linear) {
			return false;
		}

		match t.kind {
			TypeKind::Error
			| TypeKind::Unit
			| TypeKind::Never
			| TypeKind::Int(..)
			| TypeKind::ArchInt(..)
			| TypeKind::Float(..)
			| TypeKind::InferInt(..)
			| TypeKind::InferFloat(..)
			| TypeKind::Bool
			| TypeKind::Char
			| TypeKind::Ptr { .. }
			| TypeKind::Fun { .. }
			| TypeKind::ItemEnum { .. }
			| TypeKind::ItemFlag { .. }
			| TypeKind::Vector(..)
			| TypeKind::VScale(..)
			| TypeKind::Meta(..) => true,

			// Shared references `&T` are Copy; `&uniq T` are NOT Copy.
			TypeKind::Ref { ism, .. } => !ism,

			TypeKind::Str
			| TypeKind::Slice(..)
			| TypeKind::ItemTrait { .. }
			| TypeKind::DynTrait(..)
			| TypeKind::TraitFrom { .. }
			| TypeKind::GenericType { .. }
			| TypeKind::GenericRaw { .. }
			| TypeKind::GenericSelfType
			| TypeKind::AssociatedType { .. } => false,

			TypeKind::Array(elem, _) | TypeKind::Range(elem) => {
				self.is_copy_inner(cre, deps, elem, visiting)
			}

			TypeKind::Tuple(elems) | TypeKind::ItemTuple { fields: elems, .. } => owner
				.extra_get(elems)
				.all(|e| self.is_copy_inner(cre, deps, e, visiting)),

			TypeKind::Struct(fields) => owner.extra_get(fields).all(|fid| {
				let hir::Thing::NamedType(_, fty) = *krate_of(cre, deps, fid.cid()).get(fid) else {
					return true;
				};
				self.is_copy_inner(cre, deps, fty, visiting)
			}),

			TypeKind::ItemStruct { fields, path } => {
				if self.has_path_or_origin(cre, deps, &self.drop_paths, path) {
					return false;
				}
				if self.has_path_or_origin(cre, deps, &self.copy_paths, path) {
					return true;
				}
				if self.has_path_or_origin(cre, deps, &self.structural_copy_paths, path) {
					return owner.extra_get(fields).all(|fid| {
						let hir::Thing::NamedType(_, fty) =
							*krate_of(cre, deps, fid.cid()).get(fid)
						else {
							return true;
						};
						self.is_copy_inner(cre, deps, fty, visiting)
					});
				}
				false
			}

			TypeKind::ItemVariant { cases, path } => {
				if self.has_path_or_origin(cre, deps, &self.drop_paths, path) {
					return false;
				}
				if self.has_path_or_origin(cre, deps, &self.copy_paths, path) {
					return true;
				}
				if self.has_path_or_origin(cre, deps, &self.structural_copy_paths, path) {
					return owner.extra_get(cases).all(|cid| {
						let (hir::Thing::Case(_, cty, _) | hir::Thing::NamedType(_, cty)) =
							*krate_of(cre, deps, cid.cid()).get(cid)
						else {
							return true;
						};
						self.is_copy_inner(cre, deps, cty, visiting)
					});
				}
				false
			}
		}
	}

	/// Returns true if `ty` itself is `![linear]` or contains any `![linear]` field.
	pub fn is_linear(&self, cre: &hir::Krate, deps: &hir::Deps, ty: TypeId) -> bool {
		if let Some(&cached) = self.linear_cache.get(&ty) {
			return cached;
		}
		let mut visiting = FxHashSet::default();
		self.is_linear_inner(cre, deps, ty, &mut visiting)
	}

	fn is_linear_inner(
		&self,
		cre: &hir::Krate,
		deps: &hir::Deps,
		ty: TypeId,
		visiting: &mut FxHashSet<TypeId>,
	) -> bool {
		if !visiting.insert(ty) {
			return false;
		}
		let owner = krate_of(cre, deps, ty.cid());
		let t = owner.get(ty);
		if t.attr.contains(TypeAttr::Linear) {
			return true;
		}
		// If the type explicitly implements `Drop`, `Drop::drop(self)` consumes any linear fields.
		if let Some(p) = t.path()
			&& self.drop_paths.contains(&p)
		{
			return false;
		}

		match t.kind {
			TypeKind::Array(elem, _) | TypeKind::Range(elem) => {
				self.is_linear_inner(cre, deps, elem, visiting)
			}
			TypeKind::Tuple(elems) | TypeKind::ItemTuple { fields: elems, .. } => owner
				.extra_get(elems)
				.any(|e| self.is_linear_inner(cre, deps, e, visiting)),
			TypeKind::Struct(fields) | TypeKind::ItemStruct { fields, .. } => {
				owner.extra_get(fields).any(|fid| {
					let hir::Thing::NamedType(_, fty) = *krate_of(cre, deps, fid.cid()).get(fid)
					else {
						return false;
					};
					self.is_linear_inner(cre, deps, fty, visiting)
				})
			}
			TypeKind::ItemVariant { cases, .. } => owner.extra_get(cases).any(|cid| {
				let (hir::Thing::Case(_, cty, _) | hir::Thing::NamedType(_, cty)) =
					*krate_of(cre, deps, cid.cid()).get(cid)
				else {
					return false;
				};
				self.is_linear_inner(cre, deps, cty, visiting)
			}),
			_ => false,
		}
	}

	/// Returns true if `ty` itself directly implements `Drop` (not merely a field).
	pub fn has_direct_drop(&self, cre: &hir::Krate, deps: &hir::Deps, ty: TypeId) -> bool {
		let owner = krate_of(cre, deps, ty.cid());
		if let Some(p) = owner.get(ty).path() {
			return self.has_path_or_origin(cre, deps, &self.drop_paths, p);
		}
		false
	}

	/// Returns true if dropping a value of `ty` runs custom `Drop::drop` logic (directly or on fields).
	pub fn needs_drop(&self, cre: &hir::Krate, deps: &hir::Deps, ty: TypeId) -> bool {
		let mut visiting = FxHashSet::default();
		self.needs_drop_inner(cre, deps, ty, &mut visiting)
	}

	fn needs_drop_inner(
		&self,
		cre: &hir::Krate,
		deps: &hir::Deps,
		ty: TypeId,
		visiting: &mut FxHashSet<TypeId>,
	) -> bool {
		if !visiting.insert(ty) {
			return false;
		}
		let owner = krate_of(cre, deps, ty.cid());
		let t = owner.get(ty);
		if let Some(p) = t.path()
			&& self.drop_paths.contains(&p)
		{
			return true;
		}
		match t.kind {
			TypeKind::Array(elem, _) | TypeKind::Range(elem) => {
				self.needs_drop_inner(cre, deps, elem, visiting)
			}
			TypeKind::Tuple(elems) | TypeKind::ItemTuple { fields: elems, .. } => owner
				.extra_get(elems)
				.any(|e| self.needs_drop_inner(cre, deps, e, visiting)),
			TypeKind::Struct(fields) | TypeKind::ItemStruct { fields, .. } => {
				owner.extra_get(fields).any(|fid| {
					let hir::Thing::NamedType(_, fty) = *krate_of(cre, deps, fid.cid()).get(fid)
					else {
						return false;
					};
					self.needs_drop_inner(cre, deps, fty, visiting)
				})
			}
			TypeKind::ItemVariant { cases, .. } => owner.extra_get(cases).any(|cid| {
				let (hir::Thing::Case(_, cty, _) | hir::Thing::NamedType(_, cty)) =
					*krate_of(cre, deps, cid.cid()).get(cid)
				else {
					return false;
				};
				self.needs_drop_inner(cre, deps, cty, visiting)
			}),
			_ => false,
		}
	}

	/// Returns true if `ty` is or may contain a safe reference (`&T` or `&uniq T`).
	pub fn may_contain_ref(&self, cre: &hir::Krate, deps: &hir::Deps, ty: TypeId) -> bool {
		let mut visiting = FxHashSet::default();
		self.may_contain_ref_inner(cre, deps, ty, &mut visiting)
	}

	fn may_contain_ref_inner(
		&self,
		cre: &hir::Krate,
		deps: &hir::Deps,
		ty: TypeId,
		visiting: &mut FxHashSet<TypeId>,
	) -> bool {
		if !visiting.insert(ty) {
			return false;
		}
		let owner = krate_of(cre, deps, ty.cid());
		match owner.get(ty).kind {
			TypeKind::Ref { .. } => true,
			TypeKind::Array(elem, _) | TypeKind::Range(elem) | TypeKind::Slice(elem) => {
				self.may_contain_ref_inner(cre, deps, elem, visiting)
			}
			TypeKind::Tuple(elems) | TypeKind::ItemTuple { fields: elems, .. } => owner
				.extra_get(elems)
				.any(|e| self.may_contain_ref_inner(cre, deps, e, visiting)),
			TypeKind::Struct(fields) | TypeKind::ItemStruct { fields, .. } => {
				owner.extra_get(fields).any(|fid| {
					let hir::Thing::NamedType(_, fty) = *krate_of(cre, deps, fid.cid()).get(fid)
					else {
						return false;
					};
					self.may_contain_ref_inner(cre, deps, fty, visiting)
				})
			}
			TypeKind::ItemVariant { cases, .. } => owner.extra_get(cases).any(|cid| {
				let (hir::Thing::Case(_, cty, _) | hir::Thing::NamedType(_, cty)) =
					*krate_of(cre, deps, cid.cid()).get(cid)
				else {
					return false;
				};
				self.may_contain_ref_inner(cre, deps, cty, visiting)
			}),
			_ => false,
		}
	}

	fn has_path_or_origin(
		&self,
		cre: &hir::Krate,
		deps: &hir::Deps,
		set: &FxHashSet<DefPathId>,
		path: DefPathId,
	) -> bool {
		if set.contains(&path) {
			return true;
		}
		let owner = krate_of(cre, deps, path.cid());
		if let hir::DefPath::Spec { origin, .. } = *owner.get(path)
			&& let Some(orig_path) = origin_path(cre, deps, origin)
		{
			return set.contains(&orig_path);
		}
		false
	}
}


pub fn krate_of<'a>(cre: &'a hir::Krate, deps: &'a hir::Deps, cid: hir::CID) -> &'a hir::Krate {
	if cid == cre.cid() {
		cre
	} else {
		deps.get(cid)
	}
}

fn origin_path(cre: &hir::Krate, deps: &hir::Deps, origin: hir::SpecOrigin) -> Option<DefPathId> {
	match origin {
		hir::SpecOrigin::Item(id) => Some(krate_of(cre, deps, id.cid()).get(id).path),
		hir::SpecOrigin::Type(id) => krate_of(cre, deps, id.cid()).get(id).path(),
	}
}

fn same_base_path(cre: &hir::Krate, deps: &hir::Deps, a: DefPathId, b: DefPathId) -> bool {
	if a == b {
		return true;
	}
	let owner = krate_of(cre, deps, a.cid());
	if let hir::DefPath::Spec { origin, .. } = *owner.get(a)
		&& origin_path(cre, deps, origin) == Some(b)
	{
		return true;
	}
	false
}

fn unwrap_type_path(cre: &hir::Krate, deps: &hir::Deps, mut ty: TypeId) -> Option<DefPathId> {
	loop {
		let owner = krate_of(cre, deps, ty.cid());
		let node = owner.get(ty);
		match node.kind {
			TypeKind::GenericRaw { kind, .. } => ty = kind,
			_ => return node.path(),
		}
	}
}

fn find_lang_trait_path(cre: &hir::Krate, deps: &hir::Deps, key: LangKey) -> Option<DefPathId> {
	let item_id = cre.lang_item(key).or_else(|| deps.lang_item(key))?;
	let owner = krate_of(cre, deps, item_id.cid());
	let item = owner.get(item_id);
	if let hir::ItemKind::Using { kind } = item.kind {
		unwrap_type_path(cre, deps, kind).or(Some(item.path))
	} else {
		Some(item.path)
	}
}

fn find_lang_type_paths(cre: &hir::Krate, deps: &hir::Deps, key: LangKey) -> Vec<DefPathId> {
	let mut out = Vec::new();
	let mut collect = |k: &hir::Krate| {
		if let Some(id) = k.lang_item(key) {
			let item = k.get(id);
			out.push(item.path);
			if let hir::ItemKind::Using { kind } = item.kind
				&& let Some(p) = unwrap_type_path(cre, deps, kind)
			{
				out.push(p);
			}
		}
	};
	collect(cre);
	for dep in deps.iter() {
		collect(dep);
	}
	out
}
