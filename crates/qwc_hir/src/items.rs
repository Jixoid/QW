// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use bitflags::bitflags;
use qwc_string_interner::Sid;

use qwc_serial::{Decoder, Encoder};
use qwc_serial_macro::{Decode, Encode};

use crate::{DefPathId, ExprId, ItemId, ItemRng, PathApi, ThingRng, TypeId};


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum SymVis {
	Internal,
	Export,
	Import,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum ItemVis {
	Private,
	Public(SymVis),
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum ItemKind {
	RootNS {
		rng: ItemRng,
	},
	NameSpace {
		rng: ItemRng,
	},
	GenericNS {
		rng: ItemRng,
		args: ThingRng,
		reqs: ThingRng,
	},

	Using {
		kind: TypeId,
	},

	Variable {
		kind: TypeId,
		/// `None` only for `![workgroup]` memory.
		expr: Option<ExprId>,
		ism: bool,
	},
	Function {
		kind: TypeId,
		expr: Option<ExprId>,
	},
	Task {
		kind: TypeId,
		expr: ExprId,
	},

	Impl {
		type_ty: TypeId,
		trait_ty: Option<TypeId>,
		methods: ItemRng,
		/// The associated types, in the order of the trait.
		types: ThingRng,
	},
}

bitflags! {
	#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
	pub struct ItemAttr: u16 {
		const C = 1 << 0;
		const Entry = 1 << 1;
		const ManglingBare = 1 << 2;
		const ManglingQW = 1 << 3;
		const ShaderVertex = 1 << 4;
		const ShaderFragment = 1 << 5;
		const ShaderCompute = 1 << 6;
		/// Generic over hidden parameters; only its instances are emitted.
		const Template = 1 << 7;
		/// A module variable shared by the invocations of a compute workgroup.
		const Workgroup = 1 << 8;
		/// x86_64 automatic SIMD multiversioning (`![simd_dispatch]`).
		const SimdDispatch = 1 << 9;
		/// What the method returns borrows nothing of `self` itself (`Lifetime::Held`).
		const ReturnsHeld = 1 << 10;
		/// A template uses it, so the instances in other crates need its symbol.
		const Reached = 1 << 11;
		/// Gives the value of a constant of a type, or of a field that is left out.
		const Constant = 1 << 12;
	}
}

impl ItemAttr {
	#[inline]
	pub fn is_bare_mangling(&self) -> bool {
		self.contains(ItemAttr::ManglingBare) || self.contains(ItemAttr::C) || self.is_shader()
	}

	#[inline]
	pub fn is_shader(&self) -> bool {
		self.intersects(ItemAttr::ShaderVertex | ItemAttr::ShaderFragment | ItemAttr::ShaderCompute)
	}
}

impl Encoder for ItemAttr {
	fn encode(&self, ctx: &mut qwc_serial::EncodeCtx) -> Result<(), qwc_serial::EncodeErr> {
		self.bits().encode(ctx)
	}
}

impl Decoder for ItemAttr {
	fn decode(ctx: &mut qwc_serial::DecodeCtx) -> Result<Self, qwc_serial::DecodeErr> {
		let bits = u16::decode(ctx)?;
		Ok(Self::from_bits_truncate(bits))
	}
}


/// What a `pub use` makes a module export under another name.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum ReExport {
	Type(TypeId),
	GenericType(ItemId, TypeId),
	Expr(ItemId, TypeId),
	GenericExpr(ItemId, ItemId, TypeId),
	/// The case of a type at an index, and the generic block of that type.
	Member(Option<ItemId>, TypeId, u32),
	NameSpace(ItemId),
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub struct Item {
	pub vis: ItemVis,
	pub name: Option<Sid>,
	pub kind: ItemKind,
	pub attr: ItemAttr,
	pub path: DefPathId,
}


impl PathApi for Item {
	fn path(&self) -> DefPathId {
		self.path
	}
}

impl Item {
	pub fn is_symbol(&self) -> bool {
		matches!(
			self.kind,
			ItemKind::Function { .. } | ItemKind::Variable { .. }
		)
	}

	pub fn symbol_kind(&self) -> Option<TypeId> {
		match self.kind {
			ItemKind::Function { kind, .. } | ItemKind::Variable { kind, .. } => Some(kind),
			_ => None,
		}
	}

	pub fn assignable(&self) -> Option<bool> {
		match self.kind {
			ItemKind::Function { .. } => Some(false),
			ItemKind::Variable { ism, .. } => Some(ism),

			_ => None,
		}
	}
}
