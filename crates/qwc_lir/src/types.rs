// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::num::NonZeroU32;

use crate::{Layout, TypeId, TypeRng};


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum TypeKind {
	// ZST
	Unit,

	// Primitive
	Int(NonZeroU32, bool),
	Float(FloatKind),
	Bool,

	// Pointer
	Ptr {
		space: u16,
		pointee: Option<TypeId>,
		/// How the pointee is laid out, in memory shared with the host; natural elsewhere. Always
		/// `ExplicitLayout::canonical`.
		rule: crate::StructRule,
	},

	// Combinated
	Struct(TypeRng, crate::StructRule),

	// Sequential
	Array(TypeId, u64),
	Slice(TypeId),
	/// An array whose length is known only at run time; only behind a pointer, as the target of a
	/// buffer.
	RuntimeArray(TypeId),

	// Vector
	Vector(TypeId, u32),
	Matrix {
		col: TypeId,
		cols: u32,
	},

	// Callable
	Fun {
		args: TypeRng,
		ret: TypeId,
	},

	// Resource
	/// A texture or storage image; held in descriptor variables and passed as a value.
	Image(ImageDesc),
	Sampler,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct ImageDesc {
	pub dim: ImageDim,
	/// The scalar a texel reads as.
	pub texel: TypeId,
	/// The texel format of a storage image; `None` for a sampled one.
	pub format: Option<ImageFormat>,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum ImageDim {
	D2,
	D3,
	Cube,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum ImageFormat {
	Rgba8,
	Rgba8Snorm,
	Rgba16f,
	Rgba32f,
	R32f,
	R32ui,
	R32i,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct Type {
	pub kind: TypeKind,
	pub layout: Layout,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum FloatKind {
	BF16,
	F16,
	F32,
	F64,
	F128,
}
