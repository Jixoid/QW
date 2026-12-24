// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::Span;
use qwc_string_interner::Sid;

use crate::{ExprId, ExprRng, Ident, ThingRng, TypeId, id::AnyRng};


#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BinaryOp {
	Add,
	Sub,
	Mul,
	Div,
	Rem,

	AddSat,
	SubSat,
	MulSat,

	Eq,
	Ne,
	Lt,
	Gt,
	LtEq,
	GtEq,

	And,
	Or,
	Xor,

	BitAnd,
	BitOr,
	BitXor,

	Shl,
	Shr,

	Range,
	RangeEq,

	Overlap,
	Intersect,

	Pipe,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnaryOp {
	Neg,
	Poz,

	Not,

	Ref {
		ism: bool,
		poly_mut: bool,
		view: Option<ThingRng>, /* ViewField */
	},
	Addr,
	Deref,

	Try,
	Unwrap,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum ExprKind {
	// Access
	Nick(Ident),
	Path(ExprRng),
	Member(ExprRng),

	/// A property access, `target.:name`.
	Prop {
		target: ExprId,
		name: Ident,
	},

	/// `_`, only in a pattern.
	Wildcard,
	/// `..`, only in a list of patterns or the fields of one.
	Rest,

	// Lit
	Unit,
	Bool(Span, bool),
	Number(Span),
	Float(Span),
	String(Span, Sid),
	Char(Span, Sid),

	// Intrinsic
	SelfB(),
	SelfS(),
	TypeExpr(TypeId),

	// Data
	Tuple(ExprRng),
	Array(ExprRng),
	Propagate(ExprRng, ExprId),

	// Block
	Block {
		label: Option<Span>,
		rng: ExprRng,
		expr: Option<ExprId>,
	},

	// Branch
	If {
		cond: ExprId,
		then: ExprId,
		elsb: Option<ExprId>,
	},
	Match {
		cond: ExprId,
		arms: ThingRng,
	},

	// Loop
	While {
		cond: ExprId,
		blok: ExprId,
		elsb: Option<ExprId>,
	},
	Loop {
		blok: ExprId,
		elsb: Option<ExprId>,
	},
	ForIn {
		/// A pattern.
		vars: ExprId,
		iter: ExprId,
		blok: ExprId,
		elsb: Option<ExprId>,
	},

	// Operator
	Unary {
		op: UnaryOp,
		val: ExprId,
	},
	Binary {
		op: BinaryOp,
		lhs: ExprId,
		rhs: ExprId,
	},

	Assign {
		lhs: ExprId,
		rhs: ExprId,
		op_span: Span,
	},
	AssignOp {
		op: BinaryOp,
		lhs: ExprId,
		rhs: ExprId,
		op_span: Span,
	},

	Exchange {
		lhs: ExprId,
		rhs: ExprId,
	},

	// Field Create
	FieldCreate {
		lhs: ExprId,
		fields: ThingRng,
		/// `..old` after the fields; `..` alone in a pattern.
		rest: Option<ExprId>,
		brace_span: Span,
	},

	// Call
	Call {
		callee: ExprId,
		args: ExprRng,
	},
	/// `name: value` among the arguments of a call.
	NamedArg {
		name: Ident,
		value: ExprId,
	},
	Index {
		callee: ExprId,
		args: ExprRng,
	},
	/// `|a, b: T| -> R { .. }`; the parameters are `Let`s without a value.
	Closure {
		params: ExprRng,
		ret: Option<TypeId>,
		body: ExprId,
		/// `move`: it holds what it uses itself, not references to it.
		by_move: bool,
	},

	// Variable
	Let {
		/// A pattern.
		item: ExprId,
		kind: Option<TypeId>,
		init: Option<ExprId>,
		ism: bool,
	},
	/// `let pattern = init` as a condition, or as a part of one behind `&&`.
	LetCond {
		patt: ExprId,
		init: ExprId,
	},
	/// `lhs else rhs`: what is present in `lhs`, or `rhs`.
	Else {
		lhs: ExprId,
		rhs: ExprId,
	},

	// Manage
	Return {
		label: Option<Span>,
		val: Option<ExprId>,
	},
	Break {
		label: Option<Span>,
		val: Option<ExprId>,
	},
	Continue {
		label: Option<Span>,
	},

	// Scope
	Unsafe(ExprId),
	Relaxed(ExprId),
	Volatile(ExprId),

	// Specialize
	Spec {
		callee: ExprId,
		args: AnyRng,
	},

	// Cast
	Cast {
		expr: ExprId,
		kind: TypeId,
	},
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct Expr {
	pub pos: Span,
	pub kind: ExprKind,
}

impl Expr {
	pub fn is_like_blok(&self) -> bool {
		matches!(
			self.kind,
			ExprKind::Block { .. }
				| ExprKind::If { .. }
				| ExprKind::Match { .. }
				| ExprKind::While { .. }
				| ExprKind::Loop { .. }
				| ExprKind::ForIn { .. }
				| ExprKind::Unsafe { .. }
				| ExprKind::Relaxed { .. }
				| ExprKind::Volatile { .. }
		)
	}
}
