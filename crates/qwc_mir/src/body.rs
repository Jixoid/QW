// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::Span;
use qwc_ops::*;
use qwc_string_interner::Sid;

use crate::{SymId, TypeId, TypeKind, Types, ViewMask};


/// Index of a local variable or compiler temporary in a [`Body`].
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LocalId(pub u32);

/// Index of a [`BasicBlock`] in a [`Body`].
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(pub u32);


#[derive(Debug, Clone)]
pub struct LocalDecl {
	pub name: Option<Sid>,
	pub ty: TypeId,
	pub ism: bool,
	pub span: Span,
	pub is_temp: bool,
	/// The local is another name for a module variable.
	pub global: Option<Global>,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Global {
	Sym(SymId),
	/// Named in a template, which makes no symbols.
	Open,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Projection {
	Deref,
	Field(u32),
	/// An element whose index is in a temporary that nothing changes.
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

	pub fn has_deref(&self) -> bool {
		self.proj.contains(&Projection::Deref)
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

/// What the references in the result of a function are from.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum Lifetime {
	/// Nothing says it, so any of the parameters.
	Elided,
	Static,
	/// The parameters whose bits are set.
	Params(u64),
	/// What the arguments hold, without a borrow of the arguments themselves.
	Held,
}


#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
	Copy(Place),
	Move(Place),
	Const(Constant),
}

impl Operand {
	pub const UNIT: Self = Self::Const(Constant {
		ty: Types::UNIT,
		val: Const::Unit,
	});

	pub fn place(&self) -> Option<&Place> {
		match self {
			Operand::Copy(place) | Operand::Move(place) => Some(place),
			Operand::Const(_) => None,
		}
	}
}

#[derive(Debug, Clone, PartialEq)]
pub struct Constant {
	pub ty: TypeId,
	pub val: Const,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Const {
	Unit,
	Bool(bool),
	/// The low `bits` bits of `val`.
	Int {
		bits: u16,
		val: u128,
	},
	/// The bits of a float of the width its type says.
	Float(u128),
	Str(Sid),
	Fun(SymId),
	SizeOf(TypeId),
	AlignOf(TypeId),
	/// The parts of a value; only in the values of module variables.
	Aggregate(AggregateKind, Vec<Constant>),
	/// These elements, again and again until the type is full; only there, too.
	Repeat(Vec<Constant>),
	/// Known only once the parameters of a template are; only in the bodies of templates.
	Open,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum AggregateKind {
	/// A struct or a tuple.
	Struct,
	Array,
	/// A case with its payload.
	Variant(u32),
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum UnaryOp {
	IntNeg,
	IntAbs,
	SwapBytes,
	/// The bits of an integer, or a `bool`.
	Not,
	Float(FloatUnaryOp),
	/// The address of the first element a slice or `str` reference is to.
	SliceData,
	SliceLen,
	/// Whether a variant is this case.
	IsCase(u32),
	/// The value, which may differ between the invocations of a draw or dispatch.
	NonUniform,
}

/// The operands have the same type but for shifts. An integer type says whether it is signed.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum BinaryOp {
	Int(IntArithmeticOp, IntArithmeticFlg),
	/// Of integers or of `bool`.
	Logic(IntLogicOp),
	/// Of integers or of `bool`.
	IntCompare(IntConditionOp),
	IntMin,
	IntMax,
	Float(FloatArithmeticOp),
	FloatCompare(FloatConditionOp),
	/// A slice reference from an address and a length.
	Slice,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum CastOp {
	Int,
	Float,
	IntToFloat,
	FloatToInt,
	/// The same value as another type that has the same form.
	Same,
	/// An address from an integer, or of what a reference is to.
	ToPtr,
	/// A slice reference from a reference to an array.
	ToSlice,
	/// `&dyn` with this method table.
	ToDyn(SymId),
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Op {
	/// The first argument is the number of the call.
	Syscall,
	Math(MathOp),
	Fence(AtomicOrdering),
	/// With the vector type it works on.
	Simd(SimdOp, TypeId),
	Subgroup(SubgroupOp),
	Texture(TexOp),
	Barrier(Barrier),
	/// A built-in input of the shader stage.
	Builtin(Builtin),
	/// Ends the writes of a fragment, not the function.
	Discard,
}


/// How a value is made. Its type is that of the place it is assigned to.
#[derive(Debug, Clone, PartialEq)]
pub enum Rvalue {
	Use(Operand),
	Ref {
		kind: BorrowKind,
		place: Place,
		view: ViewMask,
	},
	/// Implicit reborrow of a `&uniq T` place (e.g. passing `&uniq T` to a call).
	Reborrow {
		kind: BorrowKind,
		place: Place,
		view: ViewMask,
	},
	Aggregate {
		kind: AggregateKind,
		operands: Vec<Operand>,
	},
	/// An array or a vector filled with these, repeated as often as they fit.
	Repeat {
		items: Vec<(Operand, Span)>,
	},
	Unary {
		op: UnaryOp,
		val: Operand,
	},
	Binary {
		op: BinaryOp,
		lhs: Operand,
		rhs: Operand,
	},
	Cast {
		op: CastOp,
		val: Operand,
	},
	Atomic {
		op: AtomicOp,
		order: AtomicOrdering,
		/// The order of a `CompareExchange` that writes nothing.
		fail_order: AtomicOrdering,
		place: Place,
		args: Vec<Operand>,
	},
	Op {
		op: Op,
		args: Vec<Operand>,
	},
}

impl Rvalue {
	pub fn for_each_operand<'a>(&'a self, mut f: impl FnMut(&'a Operand)) {
		match self {
			Rvalue::Use(op) | Rvalue::Unary { val: op, .. } | Rvalue::Cast { val: op, .. } => f(op),
			Rvalue::Binary { lhs, rhs, .. } => {
				f(lhs);
				f(rhs);
			}
			Rvalue::Aggregate { operands: ops, .. }
			| Rvalue::Op { args: ops, .. }
			| Rvalue::Atomic { args: ops, .. } => ops.iter().for_each(f),
			Rvalue::Repeat { items } => items.iter().for_each(|(op, _)| f(op)),
			Rvalue::Ref { .. } | Rvalue::Reborrow { .. } => {}
		}
	}

	/// The place whose address is taken or used, rather than its value.
	pub fn addressed(&self) -> Option<&Place> {
		match self {
			Rvalue::Ref { place, .. } | Rvalue::Atomic { place, .. } => Some(place),
			_ => None,
		}
	}
}


#[derive(Debug, Clone, PartialEq)]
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

#[derive(Debug, Clone, PartialEq)]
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


#[derive(Debug, Clone, PartialEq)]
pub enum Callee {
	/// A function, or a pointer to one.
	Fun(Operand),
	/// The method in this slot of the table of the first argument, a `&dyn`, and its type.
	Method { slot: u32, sig: TypeId },
}

#[derive(Debug, Clone, PartialEq)]
pub enum TerminatorKind {
	Goto(BlockId),
	Switch {
		discr: Operand,
		then_bb: BlockId,
		else_bb: BlockId,
	},
	Call {
		callee: Callee,
		args: Vec<Operand>,
		dest: Option<Place>,
		target: Option<BlockId>,
		ret_lifetime: Lifetime,
	},
	Return(Option<Operand>),
	Trap,
	Unreachable,
}

impl TerminatorKind {
	pub fn successors(&self) -> Vec<BlockId> {
		match *self {
			TerminatorKind::Goto(bb) => vec![bb],
			TerminatorKind::Switch {
				then_bb, else_bb, ..
			} => vec![then_bb, else_bb],
			TerminatorKind::Call { target, .. } => target.into_iter().collect(),
			TerminatorKind::Return(_)
			| TerminatorKind::Trap
			| TerminatorKind::Unreachable => vec![],
		}
	}

	pub fn for_each_operand<'a>(&'a self, mut f: impl FnMut(&'a Operand)) {
		match self {
			TerminatorKind::Switch { discr, .. } => f(discr),
			TerminatorKind::Call { callee, args, .. } => {
				if let Callee::Fun(callee) = callee {
					f(callee);
				}
				args.iter().for_each(f);
			}
			TerminatorKind::Return(Some(val)) => f(val),
			_ => {}
		}
	}
}

#[derive(Debug, Clone, PartialEq)]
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

impl BasicBlock {
	pub fn new(span: Span) -> Self {
		Self {
			stmts: vec![],
			term: Terminator {
				kind: TerminatorKind::Unreachable,
				span,
			},
			merge: None,
		}
	}
}

/// A `break` or `continue` that leaves loops inside the one it names.
#[derive(Debug, Clone)]
pub struct FarJump {
	/// The block that ends with it.
	pub from: BlockId,
	pub to: BlockId,
	/// The exits of the loops it leaves on the way, the innermost first.
	pub through: Vec<BlockId>,
}


/// High-level place-based CFG for a single function or method body.
#[derive(Debug, Clone)]
pub struct Body {
	/// None for a template, which is only checked.
	pub sym: Option<SymId>,
	pub name: Option<Sid>,
	/// Another crate holds the source, which was checked there.
	pub foreign: bool,
	/// Made from a template.
	pub instance: bool,
	pub param_count: u32,
	pub locals: Vec<LocalDecl>,
	pub blocks: Vec<BasicBlock>,
	pub far_jumps: Vec<FarJump>,
	pub span: Span,
	/// True if this body is a `Drop::drop(self)` implementation.
	pub is_drop_fn: bool,
	/// True if this body is an inherent by-value `self` method on a `![linear]` type.
	pub discharges_linear_self: bool,
	/// Locals holding values returned from this function (for return-ref-to-local checks).
	pub return_locals: Vec<LocalId>,
	/// Declared lifetime of the function's return type (e.g. `@x`, `@(x, y)`, `.static`, or elided).
	pub ret_lifetime: Lifetime,
}

impl Body {
	pub fn local(&self, id: LocalId) -> &LocalDecl {
		&self.locals[id.0 as usize]
	}

	pub fn block(&self, id: BlockId) -> &BasicBlock {
		&self.blocks[id.0 as usize]
	}

	/// The type of `place`'s local, then the type after each of its projections.
	pub fn place_tys(&self, types: &Types, place: &Place) -> Vec<TypeId> {
		let mut tys = vec![self.local(place.local).ty];
		for proj in &place.proj {
			let Some(next) = types.project(tys[tys.len() - 1], *proj) else {
				break;
			};
			tys.push(next);
		}
		tys
	}

	pub fn place_ty(&self, types: &Types, place: &Place) -> TypeId {
		(place.proj.iter()).fold(self.local(place.local).ty, |ty, proj| {
			(types.project(ty, *proj)).unwrap_or_else(|| {
				panic!("no {proj:?} in {:?}", types.kind(ty));
			})
		})
	}

	pub fn operand_ty(&self, types: &Types, op: &Operand) -> TypeId {
		match op {
			Operand::Copy(place) | Operand::Move(place) => self.place_ty(types, place),
			Operand::Const(val) => val.ty,
		}
	}
}

impl Types {
	/// The type of the part `proj` of a value of type `ty`.
	pub fn project(&self, ty: TypeId, proj: Projection) -> Option<TypeId> {
		let part = |parts: &[TypeId], idx: u32| parts.get(idx as usize).copied();
		match (proj, self.kind(ty)) {
			(Projection::Deref, TypeKind::Ref { to, .. } | TypeKind::Ptr { to, .. }) => Some(*to),
			(Projection::Field(idx), TypeKind::Struct(it)) => part(&it.fields, idx),
			(Projection::Field(idx), TypeKind::Tuple(parts)) => part(parts, idx),
			(
				Projection::Index(_) | Projection::ConstIndex(_),
				TypeKind::Array(elem, _) | TypeKind::Slice(elem),
			) => Some(*elem),
			(Projection::VariantPayload(case), TypeKind::Variant(cases)) => part(cases, case),
			_ => None,
		}
	}
}
