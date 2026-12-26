// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_target::GpuAddrSpace;

use std::num::{NonZeroU32, NonZeroU64};
use rustc_hash::FxHashMap;

use crate::{FloatKind, Krate, Type, TypeId, TypeKind, TypeRng};


pub struct LayoutInfo {
	pub fun: u16,
	pub ptr: FxHashMap<u16, Layout>,
	pub int: FxHashMap<u16, Layout>,

	pub float: FxHashMap<FloatKind, Layout>,

	pub nint: Option<u16>,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum Layout {
	SST { align: NonZeroU32, size: NonZeroU64 },
	ZST,
	DST { align: NonZeroU32 },
	DSAT,
}


impl Layout {
	// new_*
	pub const fn new_sst(size: u64, align: u32) -> Self {
		assert!(align.is_power_of_two());

		let size = NonZeroU64::new(size).unwrap();
		let align = NonZeroU32::new(align).unwrap();

		Layout::SST { align, size }
	}

	pub const fn new_zst() -> Self {
		Layout::ZST
	}

	pub const fn new_dst(align: u32) -> Self {
		assert!(align.is_power_of_two());

		let align = NonZeroU32::new(align).unwrap();

		Layout::DST { align }
	}

	pub const fn new_dsat() -> Self {
		Layout::DSAT
	}


	// is_*
	pub const fn is_sst(&self) -> bool {
		matches!(self, Layout::SST { .. })
	}

	pub const fn is_zst(&self) -> bool {
		matches!(self, Layout::ZST)
	}

	pub const fn is_dst(&self) -> bool {
		matches!(self, Layout::DST { .. })
	}

	pub const fn is_dsat(&self) -> bool {
		matches!(self, Layout::DSAT)
	}


	// get
	pub const fn size(&self) -> Option<u64> {
		match self {
			Layout::SST { size, .. } => Some(size.get()),
			_ => None,
		}
	}


	pub const fn align(&self) -> Option<u32> {
		match self {
			Layout::SST { align, .. } => Some(align.get()),
			Layout::DST { align } => Some(align.get()),
			_ => None,
		}
	}


	pub const fn aligned_size(&self) -> Option<u64> {
		if let Some(size) = self.size()
			&& let Some(align) = self.align()
		{
			let align = align as u64;

			return Some((size + align - 1) & !(align - 1));
		}

		None
	}


	pub const fn align_to(&self, offset: u64) -> Option<u64> {
		if let Some(align) = self.align() {
			let align = align as u64;
			debug_assert!(align.is_power_of_two());

			return Some((offset + align - 1) & !(align - 1));
		}

		None
	}
}


/// The rule a struct's members are laid out by in memory a shader shares with the host.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum LayoutRule {
	/// No rule of its own: the one of the struct it is in.
	Natural,
	Scalar,
	Std430,
	Std140,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct StructRule {
	pub rule: LayoutRule,
	pub row_major: bool,
}

impl StructRule {
	pub const NATURAL: Self = Self {
		rule: LayoutRule::Natural,
		row_major: false,
	};

	/// The rule for the members of a struct with the rule `own`, in memory laid out by `self`.
	fn within(self, own: Self) -> Self {
		let rule = match own.rule {
			LayoutRule::Natural => self.rule,
			rule => rule,
		};
		let row_major = self.row_major || own.row_major;
		Self { rule, row_major }
	}
}


/// Offsets and strides under an explicit layout rule (`Offset`, `ArrayStride`, `MatrixStride`).
pub struct ExplicitLayout<'a> {
	pub cre: &'a Krate,
}

impl ExplicitLayout<'_> {
	/// The rule of a value of type `ty` that is the whole content of memory in `space`; natural if
	/// that memory is not shared with the host.
	pub fn root(&self, space: u16, ty: TypeId) -> StructRule {
		use GpuAddrSpace as S;

		let rule = match S::from_u16(space) {
			Some(S::Uniform) => LayoutRule::Std140,
			Some(S::StorageBuffer | S::PushConstant | S::PhysicalStorageBuffer) => LayoutRule::Std430,
			_ => return StructRule::NATURAL,
		};
		let row_major = false;
		self.canonical(ty, StructRule { rule, row_major })
	}

	/// The rule of a part of type `ty` of a `parent` that lies in memory laid out by `rule`.
	pub fn part(&self, rule: StructRule, parent: TypeId, ty: TypeId) -> StructRule {
		if rule == StructRule::NATURAL {
			return rule;
		}
		match self.cre.get(parent).kind {
			TypeKind::Struct(_, own) => self.canonical(ty, rule.within(own)),
			_ => self.canonical(ty, rule),
		}
	}

	/// The first of the rules that lay `ty` out as `rule` does, so that equal layouts have one name.
	/// Scalar comes first, as it promises the least alignment.
	pub fn canonical(&self, ty: TypeId, rule: StructRule) -> StructRule {
		for row_major in [false, true] {
			for it in [LayoutRule::Scalar, LayoutRule::Std430, LayoutRule::Std140] {
				let it = StructRule {
					rule: it,
					row_major,
				};
				if it == rule || self.same(ty, it, rule) {
					return it;
				}
			}
		}
		rule
	}

	/// Whether every part of `ty` has the same place under `a` and `b`.
	fn same(&self, ty: TypeId, a: StructRule, b: StructRule) -> bool {
		match self.cre.get(ty).kind {
			TypeKind::Matrix { .. } => {
				let stride = |it: StructRule| self.matrix_stride(ty, it);
				a.row_major == b.row_major && stride(a) == stride(b)
			}
			TypeKind::Array(elem, _) | TypeKind::RuntimeArray(elem) => {
				let stride = |it: StructRule| self.array_stride(elem, it);
				stride(a) == stride(b) && self.same(elem, a, b)
			}
			TypeKind::Struct(fields, own) => {
				let (a, b) = (a.within(own), b.within(own));
				a == b
					|| (self.offsets(fields, a) == self.offsets(fields, b)
						&& (self.cre.extra_get(fields)).all(|field| self.same(field, a, b)))
			}
			_ => true,
		}
	}

	fn scalar(&self, ty: TypeId) -> u64 {
		match self.cre.get(ty).kind {
			TypeKind::Bool => 4,
			_ => (self.cre.get(ty) as &Type).layout.size().unwrap_or(4),
		}
	}

	/// The alignment and size of `ty` inside a struct laid out by `it`.
	pub fn align_size(&self, ty: TypeId, it: StructRule) -> (u64, u64) {
		match self.cre.get(ty).kind {
			TypeKind::Vector(elem, n) => {
				let s = self.scalar(elem);
				let align = match (it.rule, n) {
					(LayoutRule::Scalar, _) => s,
					(_, 2) => 2 * s,
					_ => 4 * s,
				};
				(align, s * n as u64)
			}
			TypeKind::Matrix { cols, .. } => {
				let (stride, align) = self.matrix_stride_align(ty, it);
				let count = if it.row_major {
					self.matrix_rows(ty)
				} else {
					cols as u64
				};
				(align, stride * count)
			}
			TypeKind::Array(elem, n) => {
				let (stride, align) = self.elem_stride_align(elem, it);
				(align, stride * n)
			}
			TypeKind::Struct(fields, own) => {
				let it = it.within(own);
				let mut align = 1u64;
				let mut end = 0u64;
				for f in self.cre.extra_get(fields) {
					let (a, s) = self.align_size(f, it);
					align = align.max(a);
					end = end.next_multiple_of(a) + s;
				}
				if it.rule == LayoutRule::Std140 {
					align = align.max(16);
				}
				(align, end.next_multiple_of(align))
			}
			_ => {
				let s = self.scalar(ty);
				(s, s)
			}
		}
	}

	/// The offset of each field of the struct `ty`, in memory laid out by `rule`.
	pub fn offsets_in(&self, ty: TypeId, rule: StructRule) -> Vec<u64> {
		let TypeKind::Struct(fields, own) = self.cre.get(ty).kind else {
			unreachable!()
		};
		self.offsets(fields, rule.within(own))
	}

	fn offsets(&self, fields: TypeRng, it: StructRule) -> Vec<u64> {
		let mut off = 0u64;
		self
			.cre
			.extra_get(fields)
			.map(|f| {
				let (a, s) = self.align_size(f, it);
				let at = off.next_multiple_of(a);
				off = at + s;
				at
			})
			.collect()
	}

	fn elem_stride_align(&self, elem: TypeId, it: StructRule) -> (u64, u64) {
		let (mut align, size) = self.align_size(elem, it);
		if it.rule == LayoutRule::Std140 {
			align = align.max(16);
		}
		(size.next_multiple_of(align), align)
	}

	/// The `ArrayStride` of an array of `elem`.
	pub fn array_stride(&self, elem: TypeId, it: StructRule) -> u64 {
		self.elem_stride_align(elem, it).0
	}

	fn matrix_rows(&self, ty: TypeId) -> u64 {
		let TypeKind::Matrix { col, .. } = self.cre.get(ty).kind else {
			unreachable!()
		};
		let TypeKind::Vector(_, rows) = self.cre.get(col).kind else {
			unreachable!()
		};
		rows as u64
	}

	fn matrix_stride_align(&self, ty: TypeId, it: StructRule) -> (u64, u64) {
		let TypeKind::Matrix { col, cols } = self.cre.get(ty).kind else {
			unreachable!()
		};
		let TypeKind::Vector(elem, rows) = self.cre.get(col).kind else {
			unreachable!()
		};
		// A row-major matrix is laid out as its rows: vectors of `cols` components
		let n = if it.row_major { cols } else { rows };
		let s = self.scalar(elem);
		let mut align = match (it.rule, n) {
			(LayoutRule::Scalar, _) => s,
			(_, 2) => 2 * s,
			_ => 4 * s,
		};
		if it.rule == LayoutRule::Std140 {
			align = align.max(16);
		}
		((s * n as u64).next_multiple_of(align), align)
	}

	/// The `MatrixStride` of the matrix `ty`.
	pub fn matrix_stride(&self, ty: TypeId, it: StructRule) -> u64 {
		self.matrix_stride_align(ty, it).0
	}
}
