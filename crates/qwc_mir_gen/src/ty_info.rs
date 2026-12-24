// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_hir::{self as hir, DefPathId, ItemId, LangKey, TypeAttr, TypeId, TypeKind};
use qwc_mir::{Place, Projection};
use rustc_hash::{FxHashMap, FxHashSet};


/// Precomputed ownership traits (`Copy`, `Drop`, `![linear]`) for types in a crate.
#[derive(Debug, Default)]
pub struct TypeInfo {
	copy_paths: FxHashSet<DefPathId>,
	drop_paths: FxHashSet<DefPathId>,
	drop_fn_items: FxHashSet<ItemId>,
	drop_fn_by_type: FxHashMap<DefPathId, ItemId>,
	copy_trait: Option<DefPathId>,
	copy_cache: FxHashMap<TypeId, bool>,
	linear_cache: FxHashMap<TypeId, bool>,
}

impl TypeInfo {
	pub fn build(cre: &hir::Krate, deps: &hir::Deps) -> Self {
		let mut info = Self::default();

		// Find lang trait DefPaths for Copy and Drop (from core or current crate).
		let copy_trait_path = find_lang_trait_path(cre, deps, LangKey::TraitCopy);
		let drop_trait_path = find_lang_trait_path(cre, deps, LangKey::TraitDrop);

		info.copy_trait = copy_trait_path;

		for dep in deps.iter() {
			info.collect_impls(dep, deps, copy_trait_path, drop_trait_path, false);
		}
		info.collect_impls(cre, deps, copy_trait_path, drop_trait_path, true);

		info
	}

	fn collect_impls(
		&mut self,
		cre: &hir::Krate,
		deps: &hir::Deps,
		copy_trait_path: Option<DefPathId>,
		drop_trait_path: Option<DefPathId>,
		own: bool,
	) {
		for imp_id in cre.impl_items() {
			let imp = cre.get(imp_id);
			let hir::ItemKind::Impl {
				type_ty,
				trait_ty: Some(trait_ty),
				methods,
				..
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

			if copy_trait_path.is_some_and(|p| same_base_path(cre, deps, trt_path, p)) {
				self.copy_paths.insert(ty_path);
			}

			if drop_trait_path.is_some_and(|p| same_base_path(cre, deps, trt_path, p)) {
				self.drop_paths.insert(ty_path);
				for mid in cre.extra_get(methods) {
					self.drop_fn_items.insert(mid);
					// An instance of a dependency is private to it; this crate has its own.
					if own {
						self.drop_fn_by_type.insert(ty_path, mid);
					} else {
						self.drop_fn_by_type.entry(ty_path).or_insert(mid);
					}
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

	/// Whether the block of the parameter `ty` requires it to be `Copy`.
	fn requires_copy(&self, cre: &hir::Krate, deps: &hir::Deps, ty: TypeId) -> bool {
		let param = krate_of(cre, deps, ty.cid()).get(ty).kind;
		let TypeKind::GenericType { generic, .. } = param else {
			return false;
		};
		let owner = krate_of(cre, deps, generic.cid());
		let hir::ItemKind::GenericNS { reqs, .. } = owner.get(generic).kind else {
			return false;
		};

		let mut traits: Vec<TypeId> = owner
			.extra_get(reqs)
			.filter_map(|id| match *owner.get(id) {
				hir::Thing::Require { ty, trait_ty, .. }
					if krate_of(cre, deps, ty.cid()).get(ty).kind == param =>
				{
					Some(trait_ty)
				}
				_ => None,
			})
			.collect();
		let mut next = 0;
		while let Some(&id) = traits.get(next) {
			let owner = krate_of(cre, deps, id.cid());
			let trait_ty = owner.get(id);
			if trait_ty.path().is_some() && trait_ty.path() == self.copy_trait {
				return true;
			}
			if let TypeKind::ItemTrait { reqs, .. } = trait_ty.kind {
				for id in owner.extra_get(reqs) {
					if !traits.contains(&id) {
						traits.push(id);
					}
				}
			}
			next += 1;
		}
		false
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

			TypeKind::GenericType { .. } => self.requires_copy(cre, deps, ty),

			// Shared references `&T` are Copy; `&uniq T` are NOT Copy.
			TypeKind::Ref { ism, .. } => !ism,

			TypeKind::Str
			| TypeKind::Slice(..)
			| TypeKind::ItemTrait { .. }
			| TypeKind::DynTrait(..)
			| TypeKind::TraitFrom { .. }
			| TypeKind::GenericRaw { .. }
			| TypeKind::GenericSelfType
			| TypeKind::AssociatedType { .. } => false,

			TypeKind::Array(elem, _) | TypeKind::Range(elem) => {
				self.is_copy_inner(cre, deps, elem, visiting)
			}

			TypeKind::Tuple(elems) | TypeKind::ItemTuple { fields: elems, .. } => owner
				.extra_get(elems)
				.all(|e| self.is_copy_inner(cre, deps, e, visiting)),

			TypeKind::ItemStruct { path, .. }
				if !krate_of(cre, deps, path.cid())
					.get(path)
					.is_closure(|cid| krate_of(cre, deps, cid)) =>
			{
				self.copy_paths.contains(&path) && !self.drop_paths.contains(&path)
			}

			TypeKind::Struct(fields) | TypeKind::ItemStruct { fields, .. } => {
				owner.extra_get(fields).all(|fid| {
					let hir::Thing::NamedType(_, fty) = *krate_of(cre, deps, fid.cid()).get(fid) else {
						return true;
					};
					self.is_copy_inner(cre, deps, fty, visiting)
				})
			}

			TypeKind::ItemVariant { path, .. } => {
				self.copy_paths.contains(&path) && !self.drop_paths.contains(&path)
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
					let hir::Thing::NamedType(_, fty) = *krate_of(cre, deps, fid.cid()).get(fid) else {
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
			return self.drop_paths.contains(&p);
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
			TypeKind::GenericType { .. } | TypeKind::AssociatedType { .. } => {
				!self.is_copy(cre, deps, ty)
			}
			TypeKind::Array(elem, _) | TypeKind::Range(elem) => {
				self.needs_drop_inner(cre, deps, elem, visiting)
			}
			TypeKind::Tuple(elems) | TypeKind::ItemTuple { fields: elems, .. } => owner
				.extra_get(elems)
				.any(|e| self.needs_drop_inner(cre, deps, e, visiting)),
			TypeKind::Struct(fields) | TypeKind::ItemStruct { fields, .. } => {
				owner.extra_get(fields).any(|fid| {
					let hir::Thing::NamedType(_, fty) = *krate_of(cre, deps, fid.cid()).get(fid) else {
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
					let hir::Thing::NamedType(_, fty) = *krate_of(cre, deps, fid.cid()).get(fid) else {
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
}


/// The type of `place`'s local, then the type after each of its projections, as far as known.
pub fn place_types(
	cre: &hir::Krate,
	deps: &hir::Deps,
	body: &qwc_mir::Body,
	place: &Place,
) -> Vec<TypeId> {
	let mut tys = vec![body.locals[place.local.0 as usize].ty];
	for proj in &place.proj {
		let Some(next) = project(cre, deps, tys[tys.len() - 1], proj) else {
			break;
		};
		tys.push(next);
	}
	tys
}

/// The type of the part `proj` of a value of type `ty`.
pub fn project(
	cre: &hir::Krate,
	deps: &hir::Deps,
	ty: TypeId,
	proj: &Projection,
) -> Option<TypeId> {
	let owner = krate_of(cre, deps, ty.cid());
	match (proj, owner.get(ty).kind) {
		(Projection::Deref, TypeKind::Ref { kind, .. } | TypeKind::Ptr { kind, .. }) => Some(kind),
		(Projection::Field(idx), TypeKind::Struct(fields) | TypeKind::ItemStruct { fields, .. }) => {
			let id = owner.extra_get(fields).nth(*idx as usize)?;
			match *krate_of(cre, deps, id.cid()).get(id) {
				hir::Thing::NamedType(_, ty) => Some(ty),
				_ => None,
			}
		}
		(
			Projection::Field(idx),
			TypeKind::Tuple(elems) | TypeKind::ItemTuple { fields: elems, .. },
		) => owner.extra_get(elems).nth(*idx as usize),
		(
			Projection::Index(_) | Projection::ConstIndex(_),
			TypeKind::Array(elem, _) | TypeKind::Slice(elem),
		) => Some(elem),
		(Projection::VariantPayload(case), TypeKind::ItemVariant { cases, .. }) => {
			let id = owner.extra_get(cases).nth(*case as usize)?;
			match *krate_of(cre, deps, id.cid()).get(id) {
				hir::Thing::Case(_, ty, _) | hir::Thing::NamedType(_, ty) => Some(ty),
				_ => None,
			}
		}
		_ => None,
	}
}

pub fn krate_of<'a>(cre: &'a hir::Krate, deps: &'a hir::Deps, cid: hir::CID) -> &'a hir::Krate {
	if cid == cre.cid() { cre } else { deps.get(cid) }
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

/// Whether an argument in `path` still names a parameter of a generic block, or one of `templates`,
/// the types of such blocks, which stand for the instances over their own parameters.
pub fn mentions_param(
	cre: &hir::Krate,
	deps: &hir::Deps,
	templates: &FxHashSet<TypeId>,
	path: DefPathId,
) -> bool {
	let owner = krate_of(cre, deps, path.cid());
	let hir::DefPath::Spec { base, args, .. } = *owner.get(path) else {
		return false;
	};
	mentions_param(cre, deps, templates, base)
		|| krate_of(cre, deps, args.cid())
			.extra_any_get(args)
			.any(|arg| match arg.kind() {
				hir::id::NodeKind::Type => param_in(cre, deps, templates, TypeId::from_any(arg)),
				hir::id::NodeKind::Expr => {
					let id = hir::ExprId::from_any(arg);
					param_in_expr(cre, deps, id)
				}
				_ => false,
			})
}

fn param_in(cre: &hir::Krate, deps: &hir::Deps, templates: &FxHashSet<TypeId>, ty: TypeId) -> bool {
	if templates.contains(&ty) {
		return true;
	}
	let owner = krate_of(cre, deps, ty.cid());
	let node = owner.get(ty);
	match node.kind {
		TypeKind::GenericType { .. } | TypeKind::GenericSelfType | TypeKind::AssociatedType { .. } => {
			true
		}
		TypeKind::Ref { kind, .. }
		| TypeKind::Ptr { kind, .. }
		| TypeKind::Slice(kind)
		| TypeKind::Range(kind)
		| TypeKind::VScale(kind) => param_in(cre, deps, templates, kind),
		// Its `Self` is whatever stands behind it.
		TypeKind::DynTrait(kind, types) => {
			let of_self = |ty: TypeId| match krate_of(cre, deps, ty.cid()).get(ty).kind {
				TypeKind::GenericSelfType => true,
				TypeKind::Ref { kind, .. } => matches!(
					krate_of(cre, deps, kind.cid()).get(kind).kind,
					TypeKind::GenericSelfType
				),
				_ => false,
			};
			let args = krate_of(cre, deps, kind.cid())
				.get(kind)
				.path()
				.and_then(|path| match *krate_of(cre, deps, path.cid()).get(path) {
					hir::DefPath::Spec { args, .. } => Some(args),
					_ => None,
				});
			args.is_some_and(|args| {
				krate_of(cre, deps, args.cid())
					.extra_any_get(args)
					.any(|arg| match arg.kind() {
						hir::id::NodeKind::Type => {
							let ty = TypeId::from_any(arg);
							!of_self(ty) && param_in(cre, deps, templates, ty)
						}
						hir::id::NodeKind::Expr => param_in_expr(cre, deps, hir::ExprId::from_any(arg)),
						_ => false,
					})
			}) || owner.extra_get(types).any(|id| match *owner.get(id) {
				hir::Thing::NamedType(_, ty) => param_in(cre, deps, templates, ty),
				_ => false,
			})
		}
		TypeKind::Array(kind, len) | TypeKind::Vector(kind, len) => {
			param_in(cre, deps, templates, kind) || param_in_expr(cre, deps, len)
		}
		TypeKind::Tuple(items) => owner
			.extra_get(items)
			.any(|ty| param_in(cre, deps, templates, ty)),
		TypeKind::Fun { args, ret, .. } => {
			param_in(cre, deps, templates, ret)
				|| owner.extra_get(args).any(|id| match *owner.get(id) {
					hir::Thing::NamedType(_, ty) => param_in(cre, deps, templates, ty),
					_ => false,
				})
		}
		_ => node
			.path()
			.is_some_and(|path| mentions_param(cre, deps, templates, path)),
	}
}

fn param_in_expr(cre: &hir::Krate, deps: &hir::Deps, id: hir::ExprId) -> bool {
	let owner = krate_of(cre, deps, id.cid());
	let node = owner.get(id);
	if matches!(node.kind, hir::ExprKind::GenericExpr { .. }) {
		return true;
	}
	let mut found = false;
	node
		.kind
		.for_each_child(owner, |id| found |= param_in_expr(cre, deps, id));
	found
}
