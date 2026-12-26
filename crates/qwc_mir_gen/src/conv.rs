// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_comptime::{Evaluator, GetConst};
use qwc_diagnostic::{Status, Summary};
use qwc_hir::{self as hir, LangKey, TypeAttr};
use qwc_mir::{self as mir, Len, Role, TexelFormat, TextureDim, TypeKind};
use qwc_string_interner::Sid;
use rustc_apfloat::Float;
use rustc_hash::{FxHashMap, FxHashSet};


/// Gives every HIR type its one [`mir::TypeId`].
///
/// HIR makes a type of its own for each instance of a generic in each crate; here an instance is
/// what it was made from and with.
pub struct TypeConv<'a> {
	cre: &'a hir::Krate,
	deps: &'a hir::Deps,
	pub types: mir::Types,
	known: FxHashMap<hir::TypeId, mir::TypeId>,
	instances: FxHashMap<Instance, mir::TypeId>,
	params: FxHashMap<Param, u32>,
	langs: FxHashMap<hir::TypeId, LangKey>,
	copy_trait: Option<hir::DefPathId>,
	drop_methods: FxHashMap<mir::TypeId, hir::ItemId>,
	all_drop_methods: FxHashSet<hir::ItemId>,
}

#[derive(PartialEq, Eq, Hash)]
struct Instance {
	generic: hir::ItemId,
	origin: hir::SpecOrigin,
	args: Vec<Arg>,
}

#[derive(PartialEq, Eq, Hash)]
enum Arg {
	Type(mir::TypeId),
	Unit,
	Bool(bool),
	Char(char),
	Str(Sid),
	/// An integer or a float, as bits.
	Bits(u128),
	Open(u32),
}

/// What an id inside a template stands for.
#[derive(PartialEq, Eq, Hash)]
enum Param {
	Type(hir::ItemId, u32),
	Itself,
	Assoc(hir::TypeId),
	Value(hir::ItemId, u32),
	Expr(hir::ExprId),
}

impl<'a> TypeConv<'a> {
	pub fn new(cre: &'a hir::Krate, deps: &'a hir::Deps) -> Self {
		let mut it = Self {
			cre,
			deps,
			types: mir::Types::default(),
			known: FxHashMap::default(),
			instances: FxHashMap::default(),
			params: FxHashMap::default(),
			langs: FxHashMap::default(),
			copy_trait: None,
			drop_methods: FxHashMap::default(),
			all_drop_methods: FxHashSet::default(),
		};
		for &key in LangKey::ALL {
			if key.ns() == hir::LangNs::Type
				&& let Some(item) = cre.lang_item(key).or_else(|| deps.lang_item(key))
				&& let hir::ItemKind::Using { kind } = it.krate(item.cid()).get(item).kind
			{
				it.langs.insert(kind, key);
			}
		}
		it.copy_trait = it.lang_trait(LangKey::TraitCopy);
		it.add_impls();
		it
	}

	pub fn krate(&self, cid: hir::CID) -> &'a hir::Krate {
		if cid == self.cre.cid() {
			self.cre
		} else {
			self.deps.get(cid)
		}
	}

	fn get<T: hir::HirKind + hir::GetApi<T>>(&self, id: hir::HirId<T>) -> &'a T {
		self.krate(id.cid()).get(id)
	}

	/// The path of the trait bound to `key`.
	fn lang_trait(&self, key: LangKey) -> Option<hir::DefPathId> {
		let item = self
			.cre
			.lang_item(key)
			.or_else(|| self.deps.lang_item(key))?;
		let item = self.get(item);
		let hir::ItemKind::Using { mut kind } = item.kind else {
			return Some(item.path);
		};
		while let hir::TypeKind::GenericRaw { kind: inner, .. } = self.get(kind).kind {
			kind = inner;
		}
		self.get(kind).path().or(Some(item.path))
	}

	/// Notes which types implement `Copy` and `Drop`.
	fn add_impls(&mut self) {
		let drop_trait = self.lang_trait(LangKey::TraitDrop);
		let own = (!self.deps.iter().any(|krate| krate.cid() == self.cre.cid())).then_some(self.cre);
		for krate in self.deps.iter().chain(own) {
			for id in krate.impl_items() {
				let hir::ItemKind::Impl {
					type_ty,
					trait_ty: Some(trait_ty),
					methods,
					..
				} = krate.get(id).kind
				else {
					continue;
				};
				let Some(path) = self.get(trait_ty).path() else {
					continue;
				};
				let path = Some(self.template_path(path));
				if self.get(type_ty).path().is_none() {
					continue;
				}
				if path == self.copy_trait {
					let ty = self.ty(type_ty);
					self.types.add_copy(ty);
				}
				if path == drop_trait {
					let ty = self.ty(type_ty);
					self.types.add_drop(ty);
					for method in krate.extra_get(methods) {
						self.all_drop_methods.insert(method);
						// An instance in another crate is private to it; this crate has its own.
						if krate.cid() == self.cre.cid() {
							self.drop_methods.insert(ty, method);
						} else {
							self.drop_methods.entry(ty).or_insert(method);
						}
					}
				}
			}
		}
	}

	/// The `Drop::drop` of the type `id` itself.
	pub fn drop_method(&self, id: mir::TypeId) -> Option<hir::ItemId> {
		self.drop_methods.get(&id).copied()
	}

	pub fn is_drop_method(&self, id: hir::ItemId) -> bool {
		self.all_drop_methods.contains(&id)
	}

	pub fn ty(&mut self, id: hir::TypeId) -> mir::TypeId {
		if let Some(&ty) = self.known.get(&id) {
			return ty;
		}
		let ty = self.convert(id);
		self.known.insert(id, ty);
		ty
	}

	fn convert(&mut self, id: hir::TypeId) -> mir::TypeId {
		use hir::TypeKind as K;

		let krate = self.krate(id.cid());
		let kind = match krate.get(id).kind {
			K::GenericRaw { kind, .. } => return self.ty(kind),
			K::TraitFrom { hidden, .. } => return self.ty(hidden),

			K::GenericType { generic, idx } => TypeKind::Param {
				id: self.param(Param::Type(generic, idx)),
				copy: self.requires_copy(id),
			},
			K::GenericSelfType => TypeKind::Param {
				id: self.param(Param::Itself),
				copy: false,
			},
			K::AssociatedType { .. } => TypeKind::Param {
				id: self.param(Param::Assoc(id)),
				copy: false,
			},

			K::Error | K::Range(_) | K::Meta(_) | K::InferInt(_) | K::InferFloat(_) => TypeKind::Error,
			K::Unit => TypeKind::Unit,
			K::Never => TypeKind::Never,
			K::Bool => TypeKind::Bool,
			K::Char => TypeKind::Char,
			K::Str => TypeKind::Str,
			K::Int(bits, signed) => TypeKind::Int { bits, signed },
			K::ArchInt(signed) => TypeKind::Size { signed },
			K::Float(bits) => TypeKind::Float(bits),

			K::Ref {
				kind,
				ism,
				poly_mut,
				addrspace,
				view,
				..
			} => TypeKind::Ref {
				to: self.ty(kind),
				uniq: ism,
				poly: poly_mut,
				space: self.space(addrspace),
				view: mir::ViewMask {
					read: view.read,
					uniq: view.uniq,
				},
			},
			K::Ptr {
				kind,
				ism,
				addrspace,
			} => TypeKind::Ptr {
				to: self.ty(kind),
				uniq: ism,
				space: self.space(addrspace),
			},

			K::Array(elem, len) => TypeKind::Array(self.ty(elem), self.len(len)),
			K::Vector(elem, len) => TypeKind::Vector(self.ty(elem), self.len(len)),
			K::VScale(elem) => TypeKind::Scalable(self.ty(elem)),
			K::Slice(elem) => TypeKind::Slice(self.ty(elem)),
			K::Tuple(parts) => TypeKind::Tuple(krate.extra_get(parts).map(|ty| self.ty(ty)).collect()),

			K::Fun {
				self_kind,
				args,
				ret,
				..
			} => TypeKind::Fun {
				args: (self_kind.into_iter())
					.chain(self.named_types(krate, args))
					.map(|ty| self.ty(ty))
					.collect(),
				ret: self.ty(ret),
			},
			K::DynTrait(of, _) => TypeKind::Dyn(self.ty(of)),

			K::Struct(_)
			| K::ItemStruct { .. }
			| K::ItemTuple { .. }
			| K::ItemTrait { .. }
			| K::ItemEnum { .. }
			| K::ItemFlag { .. }
			| K::ItemVariant { .. } => return self.declared(id),
		};
		self.types.of(kind)
	}

	fn named_types(&self, krate: &hir::Krate, rng: hir::ThingRng) -> Vec<hir::TypeId> {
		krate
			.extra_get(rng)
			.map(|id| match *self.get(id) {
				hir::Thing::NamedType(_, ty) | hir::Thing::Case(_, ty, _) => ty,
				ref other => unreachable!("{other:?} among types"),
			})
			.collect()
	}

	/// A type that is known by its declaration, and for an instance by its arguments.
	fn declared(&mut self, id: hir::TypeId) -> mir::TypeId {
		let path = self.get(id).path();
		let instance = match path.map(|path| *self.get(path)) {
			Some(hir::DefPath::Spec {
				generic,
				origin,
				args,
				..
			}) => {
				let krate = self.krate(args.cid());
				let args = krate.extra_any_get(args).map(|arg| self.arg(arg)).collect();
				Some(Instance {
					generic,
					origin,
					args,
				})
			}
			_ => None,
		};
		// The arguments may have named `id` itself.
		if let Some(&ty) = self.known.get(&id) {
			return ty;
		}
		if let Some(&ty) = instance.as_ref().and_then(|it| self.instances.get(it)) {
			return ty;
		}

		let ty = self.types.declare();
		self.known.insert(id, ty);
		if let Some(instance) = instance {
			self.instances.insert(instance, ty);
		}
		let kind = self.declared_kind(id);
		self.types.define(
			ty,
			mir::Type {
				kind,
				name: path.and_then(|path| self.name(path)),
				linear: self.get(id).attr.contains(TypeAttr::Linear),
			},
		);
		ty
	}

	fn declared_kind(&mut self, id: hir::TypeId) -> TypeKind {
		use hir::TypeKind as K;

		let krate = self.krate(id.cid());
		let node = krate.get(id);
		match node.kind {
			K::Struct(fields) | K::ItemStruct { fields, .. } => {
				let copy_by_fields = match node.path() {
					Some(path) => self.get(path).is_closure(|cid| self.krate(cid)),
					None => true,
				};
				let fields: Box<[_]> = (self.named_types(krate, fields).into_iter())
					.map(|ty| self.ty(ty))
					.collect();
				TypeKind::Struct(mir::Struct {
					role: self.role(id, &fields),
					fields,
					repr: Self::repr(node.attr),
					copy_by_fields,
				})
			}
			K::ItemTuple { fields, .. } => TypeKind::Struct(mir::Struct {
				fields: krate.extra_get(fields).map(|ty| self.ty(ty)).collect(),
				role: Role::Plain,
				repr: mir::Repr::default(),
				copy_by_fields: true,
			}),
			K::ItemTrait { .. } => TypeKind::Trait {
				slots: hir::DynMethod::all(&|cid| self.krate(cid), id).len() as u32,
			},
			K::ItemEnum { repr, values, .. } => TypeKind::Enum {
				repr: self.ty(repr),
				values: krate
					.extra_get(values)
					.filter_map(|id| match *krate.get(id) {
						hir::Thing::NamedConst(_, val) => Some(val.int_bits().unwrap_or(0)),
						_ => None,
					})
					.collect(),
			},
			K::ItemFlag { repr, .. } => TypeKind::Flags {
				repr: self.ty(repr),
			},
			K::ItemVariant { cases, .. } => TypeKind::Variant(
				(self.named_types(krate, cases).into_iter())
					.map(|ty| self.ty(ty))
					.collect(),
			),
			_ => unreachable!(),
		}
	}

	fn repr(attr: TypeAttr) -> mir::Repr {
		mir::Repr {
			c: attr.contains(TypeAttr::C),
			layout: if attr.contains(TypeAttr::LayoutScalar) {
				mir::LayoutRule::Scalar
			} else if attr.contains(TypeAttr::LayoutStd430) {
				mir::LayoutRule::Std430
			} else if attr.contains(TypeAttr::LayoutStd140) {
				mir::LayoutRule::Std140
			} else {
				mir::LayoutRule::Natural
			},
			row_major: attr.contains(TypeAttr::RowMajor),
		}
	}

	/// The path of what `path` is an instance of, or `path` itself.
	fn template_path(&self, path: hir::DefPathId) -> hir::DefPathId {
		match *self.get(path) {
			hir::DefPath::Spec { origin, base, .. } => match origin {
				hir::SpecOrigin::Item(id) => self.get(id).path,
				hir::SpecOrigin::Type(id) => self.get(id).path().unwrap_or(base),
			},
			_ => path,
		}
	}

	/// The name a declaration was given, for dumps.
	fn name(&self, path: hir::DefPathId) -> Option<Sid> {
		match *self.get(self.template_path(path)) {
			hir::DefPath::Root(name) | hir::DefPath::Path { name, .. } => Some(name),
			_ => None,
		}
	}

	/// The `type::` key bound to `id`, or to the generic type `id` is an instance of.
	fn lang_key(&self, id: hir::TypeId) -> Option<LangKey> {
		let template = match self.get(id).path().map(|path| *self.get(path)) {
			Some(hir::DefPath::Spec {
				origin: hir::SpecOrigin::Type(template),
				..
			}) => template,
			_ => id,
		};
		self.langs.get(&template).copied()
	}

	/// The first type argument of the instance `id`.
	fn first_arg(&self, id: hir::TypeId) -> Option<hir::TypeId> {
		let hir::DefPath::Spec { args, .. } = *self.get(self.get(id).path()?) else {
			return None;
		};
		let arg = self.krate(args.cid()).extra_any_get(args).next()?;
		(arg.kind() == hir::id::NodeKind::Type).then(|| hir::TypeId::from_any(arg))
	}

	fn role(&mut self, id: hir::TypeId, fields: &[mir::TypeId]) -> Role {
		let Some(key) = self.lang_key(id) else {
			return Role::Plain;
		};
		if let Some(len) = key.vec_len() {
			let scalar = matches!(
				self.types.kind(fields[0]),
				TypeKind::Int { .. } | TypeKind::Size { .. } | TypeKind::Float(_) | TypeKind::Bool
			);
			return if scalar {
				Role::Vector(len)
			} else {
				Role::Plain
			};
		}
		if let Some(cols) = key.mat_len() {
			let of_vectors = matches!(
				self.types.kind(fields[0]),
				TypeKind::Struct(it) if matches!(it.role, Role::Vector(_))
			);
			return if of_vectors {
				Role::Matrix(cols)
			} else {
				Role::Plain
			};
		}
		match key {
			LangKey::TypeUnsafeCell => Role::UnsafeCell,
			LangKey::TypeNonNull => Role::NonNull,
			LangKey::TypeNonZero => match self.first_arg(id) {
				Some(arg) => Role::NonZero(self.ty(arg)),
				None => Role::Plain,
			},
			LangKey::TypeSimdMask => match self.first_arg(id) {
				Some(arg) => Role::SimdMask(self.ty(arg)),
				None => Role::Plain,
			},
			LangKey::TypeSampler => Role::Sampler,
			LangKey::TypeTexture2D => Role::Texture(TextureDim::D2),
			LangKey::TypeTexture3D => Role::Texture(TextureDim::D3),
			LangKey::TypeTextureCube => Role::Texture(TextureDim::Cube),
			LangKey::TypeRWTexture2D | LangKey::TypeRWTexture3D => {
				let dim = match key {
					LangKey::TypeRWTexture3D => TextureDim::D3,
					_ => TextureDim::D2,
				};
				let format = match self.first_arg(id).and_then(|arg| self.lang_key(arg)) {
					Some(LangKey::TypeFormatRgba8) => TexelFormat::Rgba8,
					Some(LangKey::TypeFormatRgba8Snorm) => TexelFormat::Rgba8Snorm,
					Some(LangKey::TypeFormatRgba16f) => TexelFormat::Rgba16f,
					Some(LangKey::TypeFormatRgba32f) => TexelFormat::Rgba32f,
					Some(LangKey::TypeFormatR32f) => TexelFormat::R32f,
					Some(LangKey::TypeFormatR32ui) => TexelFormat::R32ui,
					Some(LangKey::TypeFormatR32i) => TexelFormat::R32i,
					_ => return Role::Plain,
				};
				Role::StorageTexture(dim, format)
			}
			_ => Role::Plain,
		}
	}

	fn param(&mut self, param: Param) -> u32 {
		let next = self.params.len() as u32;
		*self.params.entry(param).or_insert(next)
	}

	/// The number of `id`, which depends on a value parameter.
	fn open(&mut self, id: hir::ExprId) -> u32 {
		let param = match self.get(id).kind {
			hir::ExprKind::GenericExpr { generic, idx } => Param::Value(generic, idx),
			_ => Param::Expr(id),
		};
		self.param(param)
	}

	fn eval(&self, id: hir::ExprId) -> Option<hir::Const> {
		let mut scratch = Summary::new();
		match Evaluator::new(self.krate(id.cid()), self.deps).eval(&mut scratch, id) {
			Status::Success(val) => Some(val),
			Status::Fail => None,
		}
	}

	fn len(&mut self, id: hir::ExprId) -> Len {
		let len = self.eval(id).and_then(|val| {
			let mut scratch = Summary::new();
			match val.get_u64(&mut scratch) {
				Status::Success(len) => Some(len),
				Status::Fail => None,
			}
		});
		match len {
			Some(len) => Len::Known(len),
			None => Len::Open(self.open(id)),
		}
	}

	fn space(&self, id: Option<hir::ExprId>) -> Option<u16> {
		let mut scratch = Summary::new();
		match self.eval(id?)?.get_u64(&mut scratch) {
			Status::Success(space) => u16::try_from(space).ok(),
			Status::Fail => None,
		}
	}

	fn arg(&mut self, arg: hir::AnyId) -> Arg {
		if arg.kind() == hir::id::NodeKind::Type {
			return Arg::Type(self.ty(hir::TypeId::from_any(arg)));
		}
		let id = hir::ExprId::from_any(arg);
		match self.eval(id) {
			Some(hir::Const::Unit) => Arg::Unit,
			Some(hir::Const::Bool(val)) => Arg::Bool(val),
			Some(hir::Const::Char(val)) => Arg::Char(val),
			Some(hir::Const::Str(val)) => Arg::Str(val),
			Some(hir::Const::F16(val)) => Arg::Bits(val.to_bits()),
			Some(hir::Const::F32(val)) => Arg::Bits(val.to_bits()),
			Some(hir::Const::F64(val)) => Arg::Bits(val.to_bits()),
			Some(hir::Const::F128(val)) => Arg::Bits(val.to_bits()),
			Some(val) if val.int_bits().is_some() => Arg::Bits(val.int_bits().unwrap()),
			_ => Arg::Open(self.open(id)),
		}
	}

	/// Whether the block of the parameter `ty` requires it to be `Copy`.
	fn requires_copy(&self, ty: hir::TypeId) -> bool {
		let param = self.get(ty).kind;
		let hir::TypeKind::GenericType { generic, .. } = param else {
			return false;
		};
		let owner = self.krate(generic.cid());
		let hir::ItemKind::GenericNS { reqs, .. } = owner.get(generic).kind else {
			return false;
		};
		let mut traits: Vec<hir::TypeId> = owner
			.extra_get(reqs)
			.filter_map(|id| match *self.get(id) {
				hir::Thing::Require { ty, trait_ty, .. } if self.get(ty).kind == param => Some(trait_ty),
				_ => None,
			})
			.collect();
		let mut next = 0;
		while let Some(&id) = traits.get(next) {
			let trait_ty = self.get(id);
			if trait_ty.path().is_some() && trait_ty.path() == self.copy_trait {
				return true;
			}
			if let hir::TypeKind::ItemTrait { reqs, .. } = trait_ty.kind {
				for id in self.krate(reqs.cid()).extra_get(reqs) {
					if !traits.contains(&id) {
						traits.push(id);
					}
				}
			}
			next += 1;
		}
		false
	}
}
