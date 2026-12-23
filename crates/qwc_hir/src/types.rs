// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use bitflags::bitflags;
use qwc_serial::{Decoder, Encoder};
use qwc_serial_macro::{Decode, Encode};

use crate::{DefPathId, ExprId, ItemId, Layout, ThingRng, TypeId, TypeRng};
use qwc_string_interner::Sid;


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum Lifetime {
	/// No explicit lifetime written (elided).
	Elided,
	/// `&.static T`.
	Static,
	/// Named region (`&.a T`).
	Region(Sid),
	/// Parameter-bound lifetime (`&@x T` or `&@(x, y) T`); bit `i` = parameter `i`.
	ParamSet(u64),
	/// What the arguments hold, without a borrow of the arguments themselves: an associated type
	/// is the same for every borrow of `self`.
	Held,
}


/// Field-level partial borrow view (`&{data, uniq stat} T`).
/// `ViewMask::NONE` (`read == 0 && uniq == 0`) denotes a full (non-partial) reference.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Default, Encode, Decode)]
pub struct ViewMask {
	/// Bit `i` = field `i` is borrowed as shared (`&`).
	pub read: u64,
	/// Bit `i` = field `i` is borrowed as unique (`&uniq`).
	pub uniq: u64,
}

impl ViewMask {
	pub const NONE: Self = Self { read: 0, uniq: 0 };

	pub const fn is_partial(self) -> bool {
		(self.read | self.uniq) != 0
	}

	pub const fn all(self) -> u64 {
		self.read | self.uniq
	}

	pub const fn has_field(self, idx: u32) -> bool {
		idx < 64 && (self.all() & (1u64 << idx)) != 0
	}

	pub const fn is_field_uniq(self, idx: u32) -> bool {
		idx < 64 && (self.uniq & (1u64 << idx)) != 0
	}

	/// Returns true if a reference `(src_ism, src)` can coerce to `(dst_ism, dst)`.
	pub const fn can_coerce(src_ism: bool, src: Self, dst_ism: bool, dst: Self) -> bool {
		if !dst.is_partial() {
			return !src.is_partial() && (src_ism == dst_ism || (src_ism && !dst_ism));
		}
		if !src.is_partial() {
			return src_ism || dst.uniq == 0;
		}
		(dst.uniq & !src.uniq) == 0 && (dst.all() & !src.all()) == 0
	}
}


#[derive(Debug, Copy, Clone, PartialEq, Encode, Decode)]
pub enum TypeKind {
	// Generic
	GenericType {
		generic: ItemId,
		idx: u32,
	},
	GenericRaw {
		generic: ItemId,
		kind: TypeId,
	},
	GenericSelfType,
	AssociatedType {
		trait_ty: TypeId,
		idx: u32,
	},

	// Basic
	Error,
	Unit,
	Never,

	// Primitive
	Int(u16, bool),
	ArchInt(bool),
	Float(u16),
	InferInt(u32),
	InferFloat(u32),
	Bool,
	Char,

	Str,

	// Meta
	Meta(TypeId),

	// Reference
	Ref {
		kind: TypeId,
		ism: bool,
		poly_mut: bool,
		addrspace: Option<ExprId>,
		lifetime: Lifetime,
		view: ViewMask,
	},
	Ptr {
		kind: TypeId,
		ism: bool,
		addrspace: Option<ExprId>,
	},

	// VScale
	Vector(TypeId, ExprId),
	VScale(TypeId),

	// Sequential
	Array(TypeId, ExprId),
	Slice(TypeId),

	// Combinated
	Struct(ThingRng /* NamedType => name: type */),
	Tuple(TypeRng),

	ItemStruct {
		fields: ThingRng, /* NamedType => name: type */
		path: DefPathId,
	},
	ItemTuple {
		fields: TypeRng,
		path: DefPathId,
	},

	Range(TypeId),

	// Trait
	ItemTrait {
		methods: ThingRng, /* NamedType => fun name: type */
		types: ThingRng,   /* Name | NamedType => using (= type)?; */
		reqs: TypeRng,
		/// A generic over `Self` and the parameters of the trait, with the methods that have a
		/// default body; an impl without one of them gets an instance.
		defaults: Option<ItemId>,
		path: DefPathId,
	},
	/// Dynamic trait object (`dyn Trait`, used behind `&dyn Trait` / `&uniq dyn Trait`).
	/// The list has the associated types it fixes, `dyn Next(&self) -> i32`.
	DynTrait(TypeId, ThingRng /* NamedType */),

	TraitFrom {
		trait_ty: TypeId,
		hidden: TypeId,
	},

	// Enum
	ItemEnum {
		repr: TypeId,
		values: ThingRng, /* NamedConst => name = const */
		path: DefPathId,
	},
	ItemFlag {
		repr: TypeId,
		values: ThingRng, /* NamedConst => name = const */
		path: DefPathId,
	},

	// Variant
	/// A sum type; each case carries one payload, `()` when it has none.
	ItemVariant {
		cases: ThingRng, /* NamedType => name(payload) */
		path: DefPathId,
	},

	// Callable
	Fun {
		self_kind: Option<TypeId>,
		args: ThingRng, /* NamedType => name: type */
		ret: TypeId,
		/// The last `named` parameters are given by name.
		named: u16,
	},
}


/// A method that can be called through `&dyn Trait`.
#[derive(Debug, Copy, Clone)]
pub struct DynMethod {
	/// The trait that declares it: the one after `dyn` or one that it requires.
	pub trait_ty: TypeId,
	pub name: Sid,
	pub fun: TypeId,
}

impl DynMethod {
	/// The methods of `dyn trait_ty` in the order of its method table: its own, then those of
	/// each trait it requires.
	pub fn all<'a>(
		krate: &dyn Fn(crate::CID) -> &'a crate::Krate,
		trait_ty: TypeId,
	) -> Vec<DynMethod> {
		let owner = krate(trait_ty.cid());
		let TypeKind::ItemTrait { methods, reqs, .. } = owner.get(trait_ty).kind else {
			return vec![];
		};
		let mut all: Vec<_> = krate(methods.cid())
			.extra_get(methods)
			.filter_map(|id| match *krate(id.cid()).get(id) {
				crate::Thing::NamedType(name, fun) => Some(DynMethod {
					trait_ty,
					name,
					fun,
				}),
				_ => None,
			})
			.collect();
		for req in krate(reqs.cid()).extra_get(reqs) {
			all.extend(Self::all(krate, req));
		}
		all
	}
}

impl TypeKind {
	pub fn path(&self) -> Option<DefPathId> {
		match *self {
			TypeKind::ItemStruct { path, .. }
			| TypeKind::ItemTuple { path, .. }
			| TypeKind::ItemTrait { path, .. }
			| TypeKind::ItemEnum { path, .. }
			| TypeKind::ItemFlag { path, .. }
			| TypeKind::ItemVariant { path, .. } => Some(path),
			_ => None,
		}
	}

	pub fn with_path(self, new: DefPathId) -> Option<Self> {
		Some(match self {
			TypeKind::ItemStruct { fields, .. } => TypeKind::ItemStruct { fields, path: new },
			TypeKind::ItemTuple { fields, .. } => TypeKind::ItemTuple { fields, path: new },
			TypeKind::ItemTrait {
				methods,
				types,
				reqs,
				defaults,
				..
			} => TypeKind::ItemTrait {
				methods,
				types,
				reqs,
				defaults,
				path: new,
			},
			TypeKind::ItemEnum { repr, values, .. } => TypeKind::ItemEnum {
				repr,
				values,
				path: new,
			},
			TypeKind::ItemVariant { cases, .. } => TypeKind::ItemVariant { cases, path: new },
			TypeKind::ItemFlag { repr, values, .. } => TypeKind::ItemFlag {
				repr,
				values,
				path: new,
			},
			_ => return None,
		})
	}
}

bitflags! {
	#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
	pub struct TypeAttr: u16 {
		const C = 1;
		/// `![layout: scalar]`
		const LayoutScalar = 1 << 1;
		/// `![layout: std430]`
		const LayoutStd430 = 1 << 2;
		/// `![layout: std140]`
		const LayoutStd140 = 1 << 3;
		/// `![matrix: row_major]`
		const RowMajor = 1 << 4;
		/// `![linear]`
		const Linear = 1 << 5;
	}
}

impl Encoder for TypeAttr {
	fn encode(&self, ctx: &mut qwc_serial::EncodeCtx) -> Result<(), qwc_serial::EncodeErr> {
		self.bits().encode(ctx)
	}
}

impl Decoder for TypeAttr {
	fn decode(ctx: &mut qwc_serial::DecodeCtx) -> Result<Self, qwc_serial::DecodeErr> {
		let bits = u16::decode(ctx)?;
		Ok(Self::from_bits_truncate(bits))
	}
}


#[derive(Debug, Copy, Clone, PartialEq, Encode, Decode)]
pub struct Type {
	pub kind: TypeKind,
	pub layout: Layout,
	pub attr: TypeAttr,
}

impl Type {
	pub fn path(&self) -> Option<DefPathId> {
		self.kind.path()
	}
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct PrimTypes {
	pub ty_type: TypeId,
	pub ty_generic_self_type: TypeId,
	pub ty_error: TypeId,
	pub ty_unit: TypeId,
	pub ty_never: TypeId,
	pub ty_bool: TypeId,
	pub ty_char: TypeId,
	pub ty_str: TypeId,

	pub ty_isize: TypeId,
	pub ty_usize: TypeId,

	pub ty_i8: TypeId,
	pub ty_i16: TypeId,
	pub ty_i32: TypeId,
	pub ty_i64: TypeId,
	pub ty_i128: TypeId,

	pub ty_u8: TypeId,
	pub ty_u16: TypeId,
	pub ty_u32: TypeId,
	pub ty_u64: TypeId,
	pub ty_u128: TypeId,

	pub ty_f16: TypeId,
	pub ty_f32: TypeId,
	pub ty_f64: TypeId,
	pub ty_f128: TypeId,
}
