// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::fmt::Write;

use qwc_string_interner::{Sid, StrInterner};
use rustc_hash::{FxHashMap, FxHashSet};


/// A type in [`Types`]. Equal types have the same id, whichever crate wrote them.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TypeId(u32);

impl TypeId {
	pub fn index(self) -> usize {
		self.0 as usize
	}
}

/// Field-level partial borrow view (`&{data, uniq stat} T`).
/// `ViewMask::NONE` (`read == 0 && uniq == 0`) denotes a full (non-partial) reference.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Default)]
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
}


#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TypeKind {
	/// Stands where a compile error was reported.
	Error,
	/// A type parameter or an associated type; only in the bodies of templates.
	Param {
		id: u32,
		copy: bool,
	},

	Unit,
	Never,
	Bool,
	Char,
	Str,
	Int {
		bits: u16,
		signed: bool,
	},
	/// `isize` or `usize`.
	Size {
		signed: bool,
	},
	Float(u16),

	Ref {
		to: TypeId,
		uniq: bool,
		/// Unique or shared as the caller has it.
		poly: bool,
		space: Option<u16>,
		view: ViewMask,
	},
	Ptr {
		to: TypeId,
		uniq: bool,
		space: Option<u16>,
	},

	Array(TypeId, Len),
	Slice(TypeId),
	/// `[T * N]`
	Vector(TypeId, Len),
	/// `[T *]`
	Scalable(TypeId),
	Tuple(Box<[TypeId]>),

	Struct(Struct),
	Enum {
		repr: TypeId,
		values: Box<[u128]>,
	},
	Flags {
		repr: TypeId,
	},
	/// The payload of each case, `()` for a case without one.
	Variant(Box<[TypeId]>),

	Fun {
		args: Box<[TypeId]>,
		ret: TypeId,
	},
	/// `dyn Trait`
	Dyn(TypeId),
	Trait {
		/// How many methods can be called through `&dyn`.
		slots: u32,
	},
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum Len {
	Known(u64),
	/// Depends on a value parameter; only in the bodies of templates.
	Open(u32),
}

impl Len {
	pub fn known(self) -> Option<u64> {
		match self {
			Len::Known(len) => Some(len),
			Len::Open(_) => None,
		}
	}
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Struct {
	pub fields: Box<[TypeId]>,
	pub role: Role,
	pub repr: Repr,
	/// Copied whenever its fields are, as closures and tuples; others need an impl of `Copy`.
	pub copy_by_fields: bool,
}

/// What the compiler knows a struct as.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum Role {
	Plain,
	/// `vecN`
	Vector(u32),
	/// `matN`, by columns
	Matrix(u32),
	NonZero(TypeId),
	NonNull,
	UnsafeCell,
	/// The mask of a SIMD vector type.
	SimdMask(TypeId),
	Texture(TextureDim),
	Sampler,
	StorageTexture(TextureDim, TexelFormat),
}

impl Role {
	/// Bound to a descriptor and taken by value.
	pub fn is_resource(self) -> bool {
		matches!(
			self,
			Role::Texture(_) | Role::Sampler | Role::StorageTexture(..)
		)
	}
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum TextureDim {
	D2,
	D3,
	Cube,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum TexelFormat {
	Rgba8,
	Rgba8Snorm,
	Rgba16f,
	Rgba32f,
	R32f,
	R32ui,
	R32i,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Default)]
pub struct Repr {
	/// `![repr: C]`
	pub c: bool,
	pub layout: LayoutRule,
	pub row_major: bool,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Default)]
pub enum LayoutRule {
	#[default]
	Natural,
	Scalar,
	Std430,
	Std140,
}


#[derive(Debug, Clone)]
pub struct Type {
	pub kind: TypeKind,
	pub name: Option<Sid>,
	/// `![linear]`
	pub linear: bool,
}


/// Every type of a crate, each once.
///
/// Structs, enums, flags, variants and traits are what their declaration and its arguments say;
/// [`Types::declare`] gives each a new id, and the caller keeps one per declaration. All others are
/// equal when their parts are.
#[derive(Debug)]
pub struct Types {
	list: Vec<Type>,
	by_kind: FxHashMap<TypeKind, TypeId>,
	copies: FxHashSet<TypeId>,
	drops: FxHashSet<TypeId>,
}

impl Default for Types {
	fn default() -> Self {
		let mut it = Self {
			list: vec![],
			by_kind: FxHashMap::default(),
			copies: FxHashSet::default(),
			drops: FxHashSet::default(),
		};
		let i32 = TypeKind::Int {
			bits: 32,
			signed: true,
		};
		for (id, kind) in [
			(Self::UNIT, TypeKind::Unit),
			(Self::BOOL, TypeKind::Bool),
			(Self::I32, i32),
			(Self::USIZE, TypeKind::Size { signed: false }),
		] {
			let made = it.of(kind);
			debug_assert_eq!(made, id);
		}
		it
	}
}

impl Types {
	pub const UNIT: TypeId = TypeId(0);
	pub const BOOL: TypeId = TypeId(1);
	pub const I32: TypeId = TypeId(2);
	pub const USIZE: TypeId = TypeId(3);

	pub fn get(&self, id: TypeId) -> &Type {
		&self.list[id.0 as usize]
	}

	pub fn kind(&self, id: TypeId) -> &TypeKind {
		&self.get(id).kind
	}

	/// The type with these parts.
	pub fn of(&mut self, kind: TypeKind) -> TypeId {
		debug_assert!(!Self::is_nominal(&kind));
		if let Some(&id) = self.by_kind.get(&kind) {
			return id;
		}
		let id = self.push(Type {
			kind: kind.clone(),
			name: None,
			linear: false,
		});
		self.by_kind.insert(kind, id);
		id
	}

	/// A new declared type; its parts, which may name it, follow with [`Types::define`].
	pub fn declare(&mut self) -> TypeId {
		self.push(Type {
			kind: TypeKind::Error,
			name: None,
			linear: false,
		})
	}

	pub fn define(&mut self, id: TypeId, ty: Type) {
		debug_assert!(Self::is_nominal(&ty.kind));
		self.list[id.0 as usize] = ty;
	}

	fn push(&mut self, ty: Type) -> TypeId {
		self.list.push(ty);
		TypeId(self.list.len() as u32 - 1)
	}

	fn is_nominal(kind: &TypeKind) -> bool {
		use TypeKind::*;
		matches!(
			kind,
			Struct(_) | Enum { .. } | Flags { .. } | Variant(_) | Trait { .. }
		)
	}

	pub fn add_copy(&mut self, id: TypeId) {
		self.copies.insert(id);
	}

	pub fn add_drop(&mut self, id: TypeId) {
		self.drops.insert(id);
	}

	/// The types a value of type `id` holds inside itself.
	pub fn parts(&self, id: TypeId) -> &[TypeId] {
		match self.kind(id) {
			TypeKind::Array(elem, _) => std::slice::from_ref(elem),
			TypeKind::Tuple(parts) | TypeKind::Variant(parts) => parts,
			TypeKind::Struct(it) => &it.fields,
			_ => &[],
		}
	}

	/// Whether `of` finds `id` or a part of it, at any depth, to be so. `of` returns `None` to
	/// look at the parts.
	fn any(&self, id: TypeId, of: &dyn Fn(TypeId) -> Option<bool>) -> bool {
		let mut seen = FxHashSet::default();
		let mut work = vec![id];
		while let Some(id) = work.pop() {
			if !seen.insert(id) {
				continue;
			}
			match of(id) {
				Some(true) => return true,
				Some(false) => {}
				None => work.extend(self.parts(id)),
			}
		}
		false
	}

	pub fn is_copy(&self, id: TypeId) -> bool {
		!self.any(id, &|id| {
			let ty = self.get(id);
			if ty.linear {
				return Some(true);
			}
			match &ty.kind {
				TypeKind::Param { copy, .. } => Some(!copy),
				TypeKind::Ref { uniq, .. } => Some(*uniq),
				TypeKind::Str | TypeKind::Slice(_) | TypeKind::Trait { .. } | TypeKind::Dyn(_) => {
					Some(true)
				}
				TypeKind::Array(..) | TypeKind::Tuple(_) => None,
				TypeKind::Struct(it) if it.copy_by_fields => None,
				TypeKind::Struct(_) | TypeKind::Variant(_) => {
					Some(!self.copies.contains(&id) || self.drops.contains(&id))
				}
				_ => Some(false),
			}
		})
	}

	/// Whether `id` or a part of it is `![linear]`. A type with a `Drop` answers for its parts.
	pub fn is_linear(&self, id: TypeId) -> bool {
		self.any(id, &|id| {
			if self.get(id).linear {
				return Some(true);
			}
			self.drops.contains(&id).then_some(false)
		})
	}

	/// Whether `id` itself, not only a part of it, implements `Drop`.
	pub fn has_direct_drop(&self, id: TypeId) -> bool {
		self.drops.contains(&id)
	}

	/// Whether the end of a value of type `id` runs a `Drop::drop`.
	pub fn needs_drop(&self, id: TypeId) -> bool {
		self.any(id, &|id| {
			if self.drops.contains(&id) {
				return Some(true);
			}
			match *self.kind(id) {
				TypeKind::Param { copy, .. } => Some(!copy),
				_ => None,
			}
		})
	}

	pub fn may_contain_ref(&self, id: TypeId) -> bool {
		self.any(id, &|id| match *self.kind(id) {
			TypeKind::Ref { .. } => Some(true),
			TypeKind::Slice(elem) => Some(self.may_contain_ref(elem)),
			_ => None,
		})
	}

	pub fn is_matrix(&self, id: TypeId) -> bool {
		matches!(self.kind(id), TypeKind::Struct(it) if matches!(it.role, Role::Matrix(_)))
	}

	/// Whether a part of `id` may change behind a shared reference.
	pub fn has_unsafe_cell(&self, id: TypeId) -> bool {
		self.any(id, &|id| match self.kind(id) {
			TypeKind::Struct(it) if it.role == Role::UnsafeCell => Some(true),
			_ => None,
		})
	}

	/// Whether no value of type `id` can exist.
	pub fn is_uninhabited(&self, id: TypeId) -> bool {
		match self.kind(id) {
			TypeKind::Never => true,
			TypeKind::Enum { values, .. } => values.is_empty(),
			TypeKind::Variant(cases) => cases.iter().all(|&case| self.is_uninhabited(case)),
			TypeKind::Array(_, Len::Known(0)) => false,
			_ => (self.parts(id).iter()).any(|&part| self.is_uninhabited(part)),
		}
	}

	pub fn contains_unsafe_cell(&self, id: TypeId) -> bool {
		self.any(id, &|id| match self.kind(id) {
			TypeKind::Struct(it) if it.role == Role::UnsafeCell => Some(true),
			_ => None,
		})
	}

	/// The type as the source would write it, for dumps.
	pub fn show(&self, sin: &StrInterner, id: TypeId) -> String {
		let mut out = String::new();
		self.write(sin, id, &mut out);
		out
	}

	fn write(&self, sin: &StrInterner, id: TypeId, out: &mut String) {
		let list = |out: &mut String, items: &[TypeId]| {
			for (idx, &item) in items.iter().enumerate() {
				if idx > 0 {
					out.push_str(", ");
				}
				self.write(sin, item, out);
			}
		};
		let len = |len: Len| match len {
			Len::Known(len) => len.to_string(),
			Len::Open(id) => format!("?{id}"),
		};
		let at = |space: Option<u16>| space.map(|at| format!(":{at}")).unwrap_or_default();
		let ty = self.get(id);
		let _ = match &ty.kind {
			TypeKind::Error => write!(out, "<error>"),
			TypeKind::Param { id, .. } => write!(out, "?{id}"),
			TypeKind::Unit => write!(out, "()"),
			TypeKind::Never => write!(out, "!"),
			TypeKind::Bool => write!(out, "bool"),
			TypeKind::Char => write!(out, "char"),
			TypeKind::Str => write!(out, "str"),
			TypeKind::Int { bits, signed } => write!(out, "{}{bits}", if *signed { 'i' } else { 'u' }),
			TypeKind::Size { signed } => write!(out, "{}size", if *signed { 'i' } else { 'u' }),
			TypeKind::Float(bits) => write!(out, "f{bits}"),
			TypeKind::Ref {
				to, uniq, space, ..
			} => {
				let _ = write!(out, "&{} ", at(*space));
				if *uniq {
					out.push_str("uniq ");
				}
				self.write(sin, *to, out);
				Ok(())
			}
			TypeKind::Ptr { to, uniq, space } => {
				let _ = write!(out, "^{} ", at(*space));
				if *uniq {
					out.push_str("uniq ");
				}
				self.write(sin, *to, out);
				Ok(())
			}
			TypeKind::Array(elem, count) => {
				out.push('[');
				self.write(sin, *elem, out);
				write!(out, "; {}]", len(*count))
			}
			TypeKind::Slice(elem) => {
				out.push('[');
				self.write(sin, *elem, out);
				write!(out, "]")
			}
			TypeKind::Vector(elem, count) => {
				out.push('[');
				self.write(sin, *elem, out);
				write!(out, " * {}]", len(*count))
			}
			TypeKind::Scalable(elem) => {
				out.push('[');
				self.write(sin, *elem, out);
				write!(out, " *]")
			}
			TypeKind::Tuple(parts) => {
				out.push('(');
				list(out, parts);
				write!(out, ")")
			}
			TypeKind::Fun { args, ret } => {
				out.push_str("fun(");
				list(out, args);
				out.push_str(") -> ");
				self.write(sin, *ret, out);
				Ok(())
			}
			TypeKind::Dyn(of) => {
				out.push_str("dyn ");
				self.write(sin, *of, out);
				Ok(())
			}
			_ => match ty.name {
				Some(name) => write!(out, "{}'{}", sin.str(name), id.0),
				None => write!(out, "type'{}", id.0),
			},
		};
	}
}
