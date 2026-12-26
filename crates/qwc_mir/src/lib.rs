// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


mod dump;
mod types;

pub use dump::Dump;
pub use types::*;

use qwc_diagnostic::Span;
use qwc_hir as hir;
use qwc_string_interner::Sid;
use rustc_hash::FxHashMap;


/// Index of a local variable or compiler temporary in a [`Body`].
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LocalId(pub u32);

/// Index of a [`BasicBlock`] in a [`Body`].
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(pub u32);


#[derive(Debug, Clone)]
pub struct LocalDecl {
	pub name: Option<Sid>,
	pub ty: hir::TypeId,
	pub ism: bool,
	pub span: Span,
	pub is_param: bool,
	pub is_temp: bool,
	/// If `Some(item)`, this local aliases a module-level global variable (`ItemKind::Variable`).
	pub global: Option<hir::ItemId>,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Projection {
	Deref,
	Field(u32),
	Index(LocalId),
	/// An array element whose index is known, so that it is a place of its own.
	ConstIndex(u64),
	VariantPayload(u32),
}


#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Place {
	pub local: LocalId,
	pub proj: Vec<Projection>,
	pub volatile: bool,
}

impl Place {
	pub fn from_local(local: LocalId) -> Self {
		Self {
			local,
			proj: Vec::new(),
			volatile: false,
		}
	}

	pub fn is_local(&self) -> bool {
		self.proj.is_empty()
	}

	pub fn project(mut self, p: Projection) -> Self {
		self.proj.push(p);
		self
	}
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum BorrowKind {
	Shared,
	Unique,
	/// Reserved unique borrow (e.g. receiver of `vec.push(vec.len())`), activated at the call.
	UniqueTwoPhase,
}


#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operand {
	Copy(Place),
	Move(Place),
	/// Constant/global/fn-item/builtin leaf expression from HIR (`None` = unit).
	Const(Option<hir::ExprId>),
}


#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum AggregateKind {
	Struct,
	Tuple,
	Array,
	Variant(u32),
}


#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rvalue {
	Use(Operand),
	Ref {
		kind: BorrowKind,
		place: Place,
		view: hir::ViewMask,
	},
	/// Implicit reborrow of a `&uniq T` place (e.g. passing `&uniq T` to a call).
	Reborrow {
		kind: BorrowKind,
		place: Place,
		view: hir::ViewMask,
	},
	Aggregate {
		ty: hir::TypeId,
		kind: AggregateKind,
		operands: Vec<Operand>,
	},
	Unary {
		expr: hir::ExprId,
		op: Operand,
	},
	Binary {
		expr: hir::ExprId,
		lhs: Operand,
		rhs: Operand,
	},
	Cast {
		expr: hir::ExprId,
		op: Operand,
	},
	Op {
		expr: hir::ExprId,
		ops: Vec<Operand>,
	},
}


#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatementKind {
	Assign {
		place: Place,
		rvalue: Rvalue,
	},
	/// Stops the program unless `index` is inside `place`, an array or a slice.
	CheckIndex {
		place: Place,
		index: Operand,
	},
	StorageLive(LocalId),
	StorageDead(LocalId),
	Drop {
		place: Place,
		/// Whether this drop is conditional on a runtime drop flag (moved on some CFG paths).
		conditional: bool,
	},
	Nop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
	pub kind: StatementKind,
	pub span: Span,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum MergeInfo {
	Selection {
		merge_bb: BlockId,
	},
	Loop {
		merge_bb: BlockId,
		continue_bb: BlockId,
	},
}


#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminatorKind {
	Goto(BlockId),
	Switch {
		discr: Operand,
		then_bb: BlockId,
		else_bb: BlockId,
	},
	Call {
		callee: Operand,
		args: Vec<Operand>,
		dest: Option<Place>,
		target: Option<BlockId>,
		ret_lifetime: hir::Lifetime,
		call_expr: hir::ExprId,
	},
	Return(Option<Operand>),
	Trap,
	GpuDiscard,
	Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terminator {
	pub kind: TerminatorKind,
	pub span: Span,
}


#[derive(Debug, Clone)]
pub struct BasicBlock {
	pub stmts: Vec<Statement>,
	pub term: Terminator,
	pub merge: Option<MergeInfo>,
}


/// High-level place-based CFG for a single function or method body.
#[derive(Debug, Clone)]
pub struct Body {
	pub item: hir::ItemId,
	pub name: Option<Sid>,
	pub param_count: u32,
	pub locals: Vec<LocalDecl>,
	pub blocks: Vec<BasicBlock>,
	pub span: Span,
	/// True if this body is a `Drop::drop(self)` implementation.
	pub is_drop_fn: bool,
	/// True if this body is an inherent by-value `self` method on a `![linear]` type.
	pub discharges_linear_self: bool,
	/// Locals holding values returned from this function (for return-ref-to-local checks).
	pub return_locals: Vec<LocalId>,
	/// Declared lifetime of the function's return type (e.g. `@x`, `@(x, y)`, `.static`, or elided).
	pub ret_lifetime: hir::Lifetime,
}


#[derive(Debug, Default)]
pub struct Krate {
	pub bodies: Vec<Body>,
	pub item_to_body: FxHashMap<hir::ItemId, usize>,
	/// Maps a struct/variant `DefPathId` implementing `Drop` to its `Drop::drop(self)` `ItemId`.
	pub drop_fns: FxHashMap<hir::DefPathId, hir::ItemId>,
	/// The instances the templates of this crate use; other crates name them when they build theirs.
	pub reached: Vec<hir::ItemId>,
}

impl Krate {
	pub fn push_body(&mut self, body: Body) -> usize {
		let idx = self.bodies.len();
		self.item_to_body.insert(body.item, idx);
		self.bodies.push(body);
		idx
	}

	pub fn body_for(&self, item: hir::ItemId) -> Option<&Body> {
		self.item_to_body.get(&item).map(|&idx| &self.bodies[idx])
	}
}
