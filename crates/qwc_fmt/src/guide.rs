// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use rustc_hash::{FxHashMap, FxHashSet};
use qwc_ast::{self as ast, BinaryOp, ExprKind, FieldKind, ItemKind, TypeKind, UnaryOp};
use qwc_diagnostic::Span;
use qwc_lexer::WK;

use crate::source::Source;


/// What a sign is when it alone does not tell.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
	/// Between two values.
	Infix,
	/// Belongs to what follows.
	Prefix,
	/// Belongs to what is before.
	Postfix,
	/// Belongs to both sides.
	Joint,
	/// The `|` after the parameters of a closure.
	ClosureEnd,
}

/// How the things in braces follow each other.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Brace {
	/// Statements.
	Code,
	/// The body of a function.
	Body,
	/// Items, or the members of a type.
	Items,
	/// The cases of a type.
	Cases,
	/// A list with commas.
	List,
}

/// Words that break over lines together.
pub(crate) struct Stretch {
	/// The last word.
	pub(crate) end: usize,
	pub(crate) kind: StretchKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StretchKind {
	/// Values with signs between them, or the calls of a chain.
	Chain,
	/// The same before the block of an `if` or a loop, which then starts on a line of its own.
	Head,
	/// An `if` with all its blocks.
	If,
	/// The requirements of a `generic`.
	Reqs,
}


/// What the syntax tree knows about the words of a text.
#[derive(Default)]
pub(crate) struct Guide {
	pub(crate) roles: FxHashMap<usize, Role>,
	pub(crate) braces: FxHashMap<usize, Brace>,
	/// The first words of statements.
	pub(crate) statements: FxHashSet<usize>,
	/// Where a chain can break, before the word.
	pub(crate) breaks: FxHashSet<usize>,
	/// Words with a space before them whatever is there.
	pub(crate) apart: FxHashSet<usize>,
	/// By their first word, the longest first.
	pub(crate) spans: FxHashMap<usize, Vec<Stretch>>,
	/// The blocks of an `if`, which open together.
	pub(crate) if_blocks: FxHashSet<usize>,
	/// The commas between generic arguments, which are no brackets to the lexer.
	pub(crate) angled: FxHashSet<usize>,
	/// What the text lacks, by its place: a space where words like `>>=` are the end of generic
	/// arguments and a `=`, and the `,` after a block in a `match`.
	pub(crate) added: std::collections::BTreeMap<usize, char>,
	/// The first word of the one item after `generic<..>`.
	pub(crate) after_generic: FxHashSet<usize>,
}

impl Guide {
	pub(crate) fn new(src: &Source, cre: &ast::Krate) -> Self {
		let mut walk = Walk {
			src,
			cre,
			heads: FxHashSet::default(),
			inner: FxHashSet::default(),
			this: Self::default(),
		};
		for expr in cre.exprs() {
			walk.inner_of(expr);
		}
		for item in cre.items() {
			walk.item(item);
		}
		for field in cre.fields() {
			if let FieldKind::Fun {
				blok: Some(blok), ..
			} = field.kind
			{
				walk.body(blok);
			}
		}
		for ty in cre.types() {
			walk.ty(ty);
		}
		for expr in cre.exprs() {
			walk.expr(expr);
		}

		let mut this = walk.this;
		for spans in this.spans.values_mut() {
			spans.sort_by_key(|span| (std::cmp::Reverse(span.end), span.kind != StretchKind::If));
		}
		this.angled(src);
		this
	}

	fn angled(&mut self, src: &Source) {
		let mut depths = vec![0usize];
		for at in 0..src.len() {
			let kind = src.kind(at);
			let infix = self.role(at) == Some(Role::Infix);
			let depth = depths.last_mut().unwrap();
			match kind {
				WK::Lt if !infix => *depth += 1,
				WK::Gt if !infix => *depth = depth.saturating_sub(1),
				WK::Gt2 if !infix => *depth = depth.saturating_sub(2),
				WK::GtEq | WK::Gt2Eq if *depth > 0 && !infix => {
					let len = src.str(at).len() - 1;
					*depth = depth.saturating_sub(len);
					self.added.insert(src.tokens[at].rng.start + len, ' ');
				}
				WK::Comma if *depth > 0 => _ = self.angled.insert(at),
				_ if Source::opens(kind) => depths.push(0),
				_ if Source::closes(kind) && depths.len() > 1 => _ = depths.pop(),
				_ => {}
			}
		}
	}

	pub(crate) fn role(&self, at: usize) -> Option<Role> {
		self.roles.get(&at).copied()
	}
}


struct Walk<'a> {
	src: &'a Source<'a>,
	cre: &'a ast::Krate,
	/// Where the expressions before a block start.
	heads: FxHashSet<(usize, usize)>,
	/// The expressions that are a part of a longer chain, by their place.
	inner: FxHashSet<(usize, usize, bool)>,
	this: Guide,
}

impl Walk<'_> {
	fn key(pos: Span) -> (usize, usize) {
		(pos.range().start, pos.range().end)
	}

	fn start(&self, pos: Span) -> Option<usize> {
		self.src.at(pos.range().start)
	}

	/// The words of an expression, with the parentheses its place leaves out. None if the place
	/// is too long to be known.
	fn words(&self, pos: Span) -> Option<(usize, usize)> {
		let rng = pos.range();
		if rng.len() >= u16::MAX as usize {
			return None;
		}
		let (mut start, end) = (self.src.at(rng.start)?, self.src.last_by(rng.end)?);
		let mut at = start;
		while at <= end {
			match self.src.pair[at] {
				Some(open) if open < start => start = open,
				Some(close) if close > end => return None,
				_ => {}
			}
			at += 1;
		}
		Some((start, end))
	}

	fn role(&mut self, at: Option<usize>, role: Role) {
		if let Some(at) = at {
			self.this.roles.insert(at, role);
		}
	}

	fn brace(&mut self, at: Option<usize>, brace: Brace) {
		if let Some(at) = at {
			self.this.braces.insert(at, brace);
		}
	}

	fn span(&mut self, (start, end): (usize, usize), kind: StretchKind) {
		let spans = self.this.spans.entry(start).or_default();
		spans.push(Stretch { end, kind });
	}

	fn item(&mut self, item: &ast::Item) {
		match item.kind {
			ItemKind::Fun {
				blok: Some(blok), ..
			}
			| ItemKind::Task {
				blok: Some(blok), ..
			} => self.body(blok),
			ItemKind::Generic { reqs, ctn, .. } => {
				self.reqs(reqs);
				let first = self.cre.extra_get(ctn).next();
				let Some(mut at) = first.and_then(|id| self.start(self.cre.get(id).pos)) else {
					return;
				};
				let is_vis = |kind| matches!(kind, WK::Pub | WK::Priv | WK::Prot | WK::Crate | WK::Super);
				while at > 0 && is_vis(self.src.kind(at - 1)) {
					at -= 1;
				}
				while let Some(open) = self.src.attr_before(at) {
					at = open;
				}
				self.this.after_generic.insert(at);
			}
			ItemKind::Fun { blok: None, .. }
			| ItemKind::Task { blok: None, .. }
			| ItemKind::Let { .. }
			| ItemKind::Using(_)
			| ItemKind::ItemTy(_)
			| ItemKind::Krate(_)
			| ItemKind::Module(_)
			| ItemKind::ModuleUnloaded
			| ItemKind::ModuleFile(..)
			| ItemKind::Impl { .. }
			| ItemKind::Import(_) => {}
		}
	}

	/// The requirements up to the `{`, each on a line if they do not fit.
	fn reqs(&mut self, reqs: ast::ThingRng) {
		let first = self.cre.extra_get(reqs).next();
		let Some(start) = first.and_then(|id| self.start(self.cre.get(id).pos)) else {
			return;
		};
		let mut at = start;
		while at < self.src.len() && !self.src.is(at, WK::BraceL) {
			let starts = at == start || self.src.before(at, WK::Comma);
			if starts {
				self.this.breaks.insert(at);
			}
			// An item without braces.
			if self.src.is(at, WK::Semicolon) || starts && !self.src.is(at, WK::Word) {
				return;
			}
			at = self.src.pair[at].unwrap_or(at) + 1;
		}
		self.span((start - 1, at - 1), StretchKind::Reqs);
	}

	fn body(&mut self, blok: ast::ExprId) {
		// The value of a constant has none.
		let at = self.block_brace(blok);
		if at.is_some() {
			self.brace(at, Brace::Body);
		}
	}

	/// The `{` of a block, after its label.
	fn block_brace(&self, blok: ast::ExprId) -> Option<usize> {
		self.brace_at(self.cre.get(blok).pos)
	}

	fn brace_at(&self, blok: Span) -> Option<usize> {
		let start = self.start(blok)?;
		(self.src.is(start, WK::BraceL) || self.src.is(start, WK::Backtick))
			.then(|| self.src.find(start, WK::BraceL))?
	}

	fn ty(&mut self, ty: &ast::Type) {
		match ty.kind {
			TypeKind::Enum { .. } | TypeKind::Flags { .. } | TypeKind::Variant { .. } => {
				let at = self
					.start(ty.pos)
					.and_then(|at| self.src.find(at, WK::BraceL));
				self.brace(at, Brace::Cases);
			}
			TypeKind::Ref {
				kind, addrspace, ..
			}
			| TypeKind::Ptr {
				kind, addrspace, ..
			} => {
				if let Some((_, colon)) = addrspace {
					let at = self.start(colon);
					self.role(at, Role::Joint);
				}
				let Some(at) = self.start(self.cre.get(kind).pos) else {
					return;
				};
				let last = at.checked_sub(1).map(|last| self.src.kind(last));
				if !matches!(last, Some(WK::Amp | WK::Amp2 | WK::Caret | WK::Caret2)) {
					self.this.apart.insert(at);
				}
			}
			TypeKind::Result { sub, err } => {
				if let Some(at) = self.start(self.cre.get(err).pos) {
					// `<T !!>` has the sign and the type in one word.
					let sign = if self.src.is(at, WK::Bang2) {
						at
					} else {
						at.saturating_sub(1)
					};
					self.role(Some(sign), Role::Infix);
				}
				let sub = self.start(self.cre.get(sub).pos);
				if sub.is_some_and(|at| self.src.is(at, WK::Bang2)) {
					self.role(sub, Role::Infix);
				}
			}
			TypeKind::Nick(_)
			| TypeKind::Path(_)
			| TypeKind::Vector(..)
			| TypeKind::VScale(_)
			| TypeKind::Array(..)
			| TypeKind::Slice(_)
			| TypeKind::Type
			| TypeKind::SelfT
			| TypeKind::Unit
			| TypeKind::Never
			| TypeKind::Range(_)
			| TypeKind::Option(_)
			| TypeKind::Struct { .. }
			| TypeKind::Tuple { .. }
			| TypeKind::TupleAnon(_)
			| TypeKind::Dyn(_)
			| TypeKind::Trait { .. }
			| TypeKind::Fun { .. }
			| TypeKind::Task { .. }
			| TypeKind::Init { .. }
			| TypeKind::Fini { .. }
			| TypeKind::Spec { .. }
			| TypeKind::Sam { .. } => {}
		}
	}

	/// Notes the parts of `expr` that break with it, and those a block follows.
	fn inner_of(&mut self, expr: &ast::Expr) {
		match expr.kind {
			ExprKind::Binary { op, lhs, .. } => {
				let lhs = self.cre.get(lhs);
				if let ExprKind::Binary { op: sub, .. } = lhs.kind
					&& Self::level(sub) == Self::level(op)
					&& !self.in_parens(lhs.pos)
				{
					self
						.inner
						.insert((lhs.pos.range().start, lhs.pos.range().end, true));
				}
			}
			ExprKind::Member(rng) => {
				if let Some(first) = self.cre.extra_get(rng).next() {
					self.link(first);
				}
			}
			ExprKind::Call { callee: sub, .. }
			| ExprKind::Index { callee: sub, .. }
			| ExprKind::Spec { callee: sub, .. }
			| ExprKind::Prop { target: sub, .. } => self.link(sub),
			ExprKind::Unary { op, val } if Self::is_postfix(op) => self.link(val),
			ExprKind::If { cond, .. }
			| ExprKind::Match { cond, .. }
			| ExprKind::While { cond, .. }
			| ExprKind::ForIn { iter: cond, .. } => {
				let key = Self::key(self.cre.get(cond).pos);
				self.heads.insert(key);
			}
			_ => {}
		}
	}

	fn link(&mut self, sub: ast::ExprId) {
		let pos = self.cre.get(sub).pos;
		if !self.in_parens(pos) {
			self
				.inner
				.insert((pos.range().start, pos.range().end, false));
		}
	}

	/// Whether a `)` that opens before `pos` follows it.
	fn in_parens(&self, pos: Span) -> bool {
		let (Some(start), Some(end)) = (self.start(pos), self.src.last_by(pos.range().end)) else {
			return true;
		};
		self.src.is(end + 1, WK::ParenR)
			&& self.src.pair[end + 1].is_some_and(|open| open < start)
			&& self.src.before(start, WK::ParenL)
	}

	fn is_postfix(op: UnaryOp) -> bool {
		match op {
			UnaryOp::Neg | UnaryOp::Poz | UnaryOp::Not => false,
			UnaryOp::Ref { .. } | UnaryOp::Addr | UnaryOp::Deref | UnaryOp::Try | UnaryOp::Unwrap => true,
		}
	}

	/// Signs of one level stand in one chain; none for those without spaces.
	fn level(op: BinaryOp) -> Option<u8> {
		Some(match op {
			BinaryOp::Or => 0,
			BinaryOp::Xor => 1,
			BinaryOp::And => 2,
			BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Overlap | BinaryOp::Intersect => 3,
			BinaryOp::Lt | BinaryOp::Gt | BinaryOp::LtEq | BinaryOp::GtEq => 4,
			BinaryOp::BitOr => 5,
			BinaryOp::BitXor => 6,
			BinaryOp::BitAnd => 7,
			BinaryOp::Shl | BinaryOp::Shr => 8,
			BinaryOp::Add | BinaryOp::Sub | BinaryOp::AddSat | BinaryOp::SubSat => 9,
			BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem | BinaryOp::MulSat => 10,
			BinaryOp::Pipe => 11,
			BinaryOp::Range | BinaryOp::RangeEq => return None,
		})
	}

	/// The sign between two values, from the start of the second.
	fn sign(&self, rhs: ast::ExprId) -> Option<usize> {
		let mut at = self.start(self.cre.get(rhs).pos)?.checked_sub(1)?;
		while self.src.is(at, WK::ParenL) {
			at = at.checked_sub(1)?;
		}
		Some(at)
	}

	fn chain(&mut self, expr: &ast::Expr) {
		let is_head = self.heads.contains(&Self::key(expr.pos));
		if let Some(words) = self.words(expr.pos) {
			let kind = if is_head {
				StretchKind::Head
			} else {
				StretchKind::Chain
			};
			self.span(words, kind);
		}
	}

	fn expr(&mut self, expr: &ast::Expr) {
		let rng = expr.pos.range();
		match expr.kind {
			ExprKind::Binary { op, rhs, .. } => {
				let Some(sign) = self.sign(rhs) else {
					return;
				};
				if Self::level(op).is_none() {
					return self.role(Some(sign), Role::Joint);
				}
				self.role(Some(sign), Role::Infix);
				self.this.breaks.insert(sign);
				if !self.inner.contains(&(rng.start, rng.end, true)) {
					self.chain(expr);
				}
			}
			ExprKind::Unary { op, .. } => {
				let last = self.src.last_by(rng.end);
				match op {
					UnaryOp::Neg | UnaryOp::Poz | UnaryOp::Not => {
						let at = self.start(expr.pos);
						self.role(at, Role::Prefix);
					}
					UnaryOp::Try | UnaryOp::Unwrap | UnaryOp::Deref => self.role(last, Role::Postfix),
					UnaryOp::Ref { view: None, .. } => self.role(last, Role::Postfix),
					UnaryOp::Ref { view: Some(_), .. } | UnaryOp::Addr => {}
				}
				if Self::is_postfix(op) {
					self.calls(expr);
				}
			}
			ExprKind::Member(_)
			| ExprKind::Call { .. }
			| ExprKind::Index { .. }
			| ExprKind::Prop { .. }
			| ExprKind::Spec { .. } => self.calls(expr),

			ExprKind::Block {
				rng, expr: last, ..
			} => {
				let Some(at) = self.brace_at(expr.pos) else {
					return;
				};
				self.this.braces.entry(at).or_insert(Brace::Code);
				for id in self.cre.extra_get(rng).chain(last) {
					let Some(mut start) = self.start(self.cre.get(id).pos) else {
						continue;
					};
					while self.src.before(start, WK::ParenL) {
						start -= 1;
					}
					self.this.statements.insert(start);
				}
			}
			ExprKind::If { then, elsb, .. } => {
				let blocks = [Some(then), elsb].into_iter().flatten();
				for id in blocks.filter(|&id| matches!(self.cre.get(id).kind, ExprKind::Block { .. })) {
					self.this.if_blocks.extend(self.block_brace(id));
				}
				if let Some(words) = self.words(expr.pos)
					&& self.src.is(words.0, WK::If)
					&& !self.src.before(words.0, WK::Else)
				{
					self.span(words, StretchKind::If);
				}
			}
			ExprKind::Match { cond, arms } => {
				let end = self.src.last_by(self.cre.get(cond).pos.range().end);
				let at = end.and_then(|end| self.src.find(end + 1, WK::BraceL));
				self.brace(at, Brace::List);
				for arm in self.cre.extra_get(arms) {
					let end = self.cre.get(arm).pos.range().end;
					let next = self.src.last_by(end).map(|last| last + 1);
					if next.is_some_and(|at| !self.src.is(at, WK::Comma) && !self.src.is(at, WK::BraceR)) {
						self.this.added.insert(end, ',');
					}
				}
			}
			ExprKind::FieldCreate { brace_span, .. } => {
				let at = self.start(brace_span);
				self.brace(at, Brace::List);
			}
			ExprKind::Closure { by_move, .. } => {
				let Some(open) = self.start(expr.pos).map(|at| at + by_move as usize) else {
					return;
				};
				if self.src.is(open, WK::Pipe2) {
					return self.role(Some(open), Role::ClosureEnd);
				}
				self.role(Some(open), Role::Prefix);
				let end = self.src.find(open + 1, WK::Pipe);
				self.role(end, Role::ClosureEnd);
			}

			ExprKind::Nick(_)
			| ExprKind::Path(_)
			| ExprKind::Wildcard
			| ExprKind::Rest
			| ExprKind::Unit
			| ExprKind::Bool(..)
			| ExprKind::Number(_)
			| ExprKind::Float(_)
			| ExprKind::String(..)
			| ExprKind::Char(..)
			| ExprKind::SelfB()
			| ExprKind::SelfS()
			| ExprKind::TypeExpr(_)
			| ExprKind::Tuple(_)
			| ExprKind::Array(_)
			| ExprKind::Propagate(..)
			| ExprKind::While { .. }
			| ExprKind::Loop { .. }
			| ExprKind::ForIn { .. }
			| ExprKind::Assign { .. }
			| ExprKind::AssignOp { .. }
			| ExprKind::Exchange { .. }
			| ExprKind::NamedArg { .. }
			| ExprKind::Let { .. }
			| ExprKind::LetCond { .. }
			| ExprKind::Else { .. }
			| ExprKind::Return { .. }
			| ExprKind::Break { .. }
			| ExprKind::Continue { .. }
			| ExprKind::Unsafe(_)
			| ExprKind::Relaxed(_)
			| ExprKind::Volatile(_)
			| ExprKind::Cast { .. } => {}
		}
	}

	/// A chain with two or more method calls breaks before each of them.
	fn calls(&mut self, expr: &ast::Expr) {
		let rng = expr.pos.range();
		if self.inner.contains(&(rng.start, rng.end, false)) {
			return;
		}

		let mut dots = vec![];
		let mut called = false;
		let mut now = expr;
		loop {
			let sub = match now.kind {
				ExprKind::Member(rng) => {
					let parts: Vec<_> = self.cre.extra_get(rng).collect();
					if called && let Some(at) = self.start(self.cre.get(parts[1]).pos) {
						dots.push(at - 1);
					}
					parts[0]
				}
				ExprKind::Call { callee, .. } => callee,
				ExprKind::Index { callee, .. } | ExprKind::Spec { callee, .. } => callee,
				ExprKind::Prop { target, .. } => target,
				ExprKind::Unary { op, val } if Self::is_postfix(op) => val,
				_ => break,
			};
			called = matches!(now.kind, ExprKind::Call { .. });
			now = self.cre.get(sub);
			if self.in_parens(now.pos) {
				break;
			}
		}
		if dots.len() > 1 {
			self.this.breaks.extend(dots);
			self.chain(expr);
		}
	}
}
