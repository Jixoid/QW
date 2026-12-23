// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::collections::{BTreeMap, VecDeque};
use qwc_diagnostic::{
	Label, Message, Span, Summary,
	msg::{
		CANNOT_MOVE_OUT_OF_DROP, CANNOT_MOVE_OUT_OF_GLOBAL, CANNOT_MOVE_OUT_OF_REF,
		CANNOT_MOVE_OUT_OF_UNKNOWN_INDEX, LINEAR_VALUE_NOT_CONSUMED, REPEATED_VALUE_IS_NOT_COPY,
		USE_OF_MOVED_VALUE, VALUE_MOVED_HERE,
	},
};
use qwc_hir::{self as hir, TypeAttr, TypeKind};
use qwc_mir::{
	BasicBlock, BlockId, Body, LocalId, Operand, Place, Projection, Rvalue, Statement, StatementKind,
	Terminator, TerminatorKind,
};
use qwc_mir_gen::{TypeInfo, krate_of, place_types, project};
use qwc_string_interner::StrInterner;
use rustc_hash::FxHashSet;


/// Whether a part of a local holds its value. A span tells where the value went; there is none if
/// it was never there.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum Status {
	Present,
	/// Gone on some of the paths that lead here.
	Maybe(Option<Span>),
	Gone(Option<Span>),
}

impl Status {
	fn join(self, other: Self) -> Self {
		let span = self.span().or(other.span());
		match (self, other) {
			(Status::Present, Status::Present) => Status::Present,
			(Status::Gone(_), Status::Gone(_)) => Status::Gone(span),
			_ => Status::Maybe(span),
		}
	}

	fn span(self) -> Option<Span> {
		match self {
			Status::Present => None,
			Status::Maybe(span) | Status::Gone(span) => span,
		}
	}
}


/// What is left of a local: the status of the whole, and of the parts that differ from it. A part
/// is named by its projections; none of them is a `Deref` or an `Index`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LocalState {
	whole: Status,
	parts: BTreeMap<Vec<Projection>, Status>,
}

impl LocalState {
	const NONE: Self = Self {
		whole: Status::Gone(None),
		parts: BTreeMap::new(),
	};
	const FULL: Self = Self {
		whole: Status::Present,
		parts: BTreeMap::new(),
	};

	/// The status of `path` as a whole, without the parts below it.
	fn at(&self, path: &[Projection]) -> Status {
		let mut found = self.whole;
		for len in 1..=path.len() {
			if let Status::Gone(_) = found {
				break;
			}
			if let Some(&part) = self.parts.get(&path[..len]) {
				found = part;
			}
		}
		found
	}

	fn below<'a>(&'a self, path: &'a [Projection]) -> impl Iterator<Item = Status> + 'a {
		let parts = self.parts.iter();
		parts
			.filter(|(p, _)| p.len() > path.len() && p.starts_with(path))
			.map(|(_, &s)| s)
	}

	/// The span of what is missing for `path` to be used, if anything is.
	fn missing(&self, path: &[Projection]) -> Option<Span> {
		self
			.at(path)
			.span()
			.or_else(|| self.below(path).find_map(Status::span))
	}

	fn take(&mut self, path: &[Projection], span: Span) {
		let gone = Status::Gone(Some(span));
		if path.is_empty() {
			*self = Self {
				whole: gone,
				..Self::FULL
			};
		} else if !matches!(self.at(path), Status::Gone(_)) {
			self.parts.retain(|p, _| !p.starts_with(path));
			self.parts.insert(path.to_vec(), gone);
		}
	}

	/// `path` has a value again. What is around it must have one for that.
	fn give(&mut self, path: &[Projection]) {
		if path.is_empty() {
			*self = Self::FULL;
		} else {
			self.parts.retain(|p, _| !p.starts_with(path));
		}
	}

	fn join(&mut self, other: &Self) -> bool {
		if self == other {
			return false;
		}
		let mut out = Self {
			whole: self.whole.join(other.whole),
			..Self::FULL
		};
		for path in self.parts.keys().chain(other.parts.keys()) {
			let status = self.at(path).join(other.at(path));
			if status != Status::Present {
				out.parts.insert(path.clone(), status);
			}
		}
		if let Status::Gone(_) = out.whole {
			out.parts.clear();
		}
		let changed = out != *self;
		*self = out;
		changed
	}
}


/// The part of a local that `place` names or is inside of, and whether it is that part itself.
fn owned_path(place: &Place) -> (&[Projection], bool) {
	let len = place
		.proj
		.iter()
		.position(|p| matches!(p, Projection::Deref | Projection::Index(_)))
		.unwrap_or(place.proj.len());
	(&place.proj[..len], len == place.proj.len())
}


/// Finds uses of moved values, and adds the drops of what is left when a value ends.
pub struct MoveCheck<'a> {
	hir_cre: &'a hir::Krate,
	deps: &'a hir::Deps,
	body: &'a Body,
	ty_info: &'a TypeInfo,
	sin: &'a StrInterner,
	sum: &'a mut Summary,
	/// The statements of the block at hand, with its drops.
	out: Vec<Statement>,
	/// What a linear value that would be dropped is reported at.
	blame: Span,
	reported: FxHashSet<(LocalId, Span)>,
}

impl<'a> MoveCheck<'a> {
	pub fn check_and_elaborate(
		hir_cre: &hir::Krate,
		deps: &hir::Deps,
		body: &mut Body,
		ty_info: &TypeInfo,
		sin: &StrInterner,
		sum: &mut Summary,
	) {
		if body.blocks.is_empty() || body.locals.is_empty() {
			return;
		}

		let entries = Self::entry_states(body);
		let mut this = MoveCheck {
			hir_cre,
			deps,
			body,
			ty_info,
			sin,
			sum,
			out: vec![],
			blame: Span::BUILTIN,
			reported: FxHashSet::default(),
		};
		let blocks: Vec<Option<Vec<Statement>>> = this
			.body
			.blocks
			.iter()
			.zip(entries)
			.map(|(bb, state)| Some(this.check_block(bb, state?)))
			.collect();

		for (bb, stmts) in body.blocks.iter_mut().zip(blocks) {
			if let Some(stmts) = stmts {
				bb.stmts = stmts;
			}
		}
	}

	/// The state of every local on entry to each block that can be reached.
	fn entry_states(body: &Body) -> Vec<Option<Vec<LocalState>>> {
		let entry = body.locals.iter().enumerate().map(|(idx, loc)| {
			if (idx as u32) < body.param_count || loc.global.is_some() {
				LocalState::FULL
			} else {
				LocalState::NONE
			}
		});
		let mut states = vec![None; body.blocks.len()];
		states[0] = Some(entry.collect::<Vec<_>>());

		let mut worklist = VecDeque::from([BlockId(0)]);
		while let Some(id) = worklist.pop_front() {
			let mut state = states[id.0 as usize].clone().unwrap();
			let bb = &body.blocks[id.0 as usize];
			for stmt in &bb.stmts {
				transfer_stmt(&mut state, stmt);
			}
			for op in term_operands(&bb.term) {
				transfer_operand(&mut state, op, bb.term.span);
			}
			if let TerminatorKind::Call { dest: Some(d), .. } = &bb.term.kind {
				transfer_assign(&mut state, d);
			}

			for succ in successors(&bb.term.kind) {
				let changed = match &mut states[succ.0 as usize] {
					None => {
						states[succ.0 as usize] = Some(state.clone());
						true
					}
					Some(known) => known
						.iter_mut()
						.zip(&state)
						.fold(false, |any, (a, b)| a.join(b) | any),
				};
				if changed && !worklist.contains(&succ) {
					worklist.push_back(succ);
				}
			}
		}
		states
	}

	fn check_block(&mut self, bb: &BasicBlock, mut state: Vec<LocalState>) -> Vec<Statement> {
		for stmt in &bb.stmts {
			match &stmt.kind {
				StatementKind::StorageDead(l) => self.end_local(&state, *l, stmt.span),
				StatementKind::Assign { place, rvalue } => {
					self.check_rvalue(&mut state, rvalue, stmt.span);
					self.check_assign(&state, place, stmt.span);
				}
				StatementKind::StorageLive(_)
				| StatementKind::CheckIndex { .. }
				| StatementKind::Drop { .. }
				| StatementKind::Nop => {}
			}
			transfer_stmt(&mut state, stmt);
			self.out.push(stmt.clone());
		}

		for op in term_operands(&bb.term) {
			self.check_operand(&mut state, op, bb.term.span);
		}
		if let TerminatorKind::Call { dest: Some(d), .. } = &bb.term.kind {
			self.check_assign(&state, d, bb.term.span);
		}
		std::mem::take(&mut self.out)
	}

	fn name(&self, local: LocalId) -> &'a str {
		let name = self.body.locals[local.0 as usize].name;
		name.map_or("<temporary>", |s| self.sin.str(s))
	}

	fn end_local(&mut self, state: &[LocalState], local: LocalId, span: Span) {
		let decl = &self.body.locals[local.0 as usize];
		let ty = decl.ty;
		self.blame = decl.span;
		let consumes_self = (self.body.is_drop_fn || self.body.discharges_linear_self) && local.0 == 0;
		let place = Place::from_local(local);
		if consumes_self {
			self.drop_parts(state, place, ty, false, span);
		} else {
			self.drop_rest(state, place, ty, false, span);
		}
	}

	/// Drops what is left of `place`, which is `maybe` there if a value around it is.
	fn drop_rest(
		&mut self,
		state: &[LocalState],
		place: Place,
		ty: hir::TypeId,
		maybe: bool,
		span: Span,
	) {
		let local = &state[place.local.0 as usize];
		let status = local.at(&place.proj);
		if let Status::Gone(_) = status {
			return;
		}

		let owner = krate_of(self.hir_cre, self.deps, ty.cid());
		let whole = local.below(&place.proj).next().is_none();
		if owner.get(ty).attr.contains(TypeAttr::Linear)
			|| (whole && self.ty_info.is_linear(self.hir_cre, self.deps, ty))
		{
			let msg = LINEAR_VALUE_NOT_CONSUMED.args(&[self.name(place.local)]);
			self
				.sum
				.add(Message::error(msg, Label::new_pos(self.blame)));
			return;
		}
		if !self.ty_info.needs_drop(self.hir_cre, self.deps, ty) {
			return;
		}

		let conditional = maybe || status != Status::Present;
		if whole {
			let kind = StatementKind::Drop { place, conditional };
			self.out.push(Statement { kind, span });
		} else {
			self.drop_parts(state, place, ty, conditional, span);
		}
	}

	/// Drops what is left of the parts of `place`, but not `place` itself.
	fn drop_parts(
		&mut self,
		state: &[LocalState],
		place: Place,
		ty: hir::TypeId,
		maybe: bool,
		span: Span,
	) {
		let consumed = place.is_local() && self.body.discharges_linear_self;
		for proj in self.parts_of(ty) {
			let Some(part_ty) = project(self.hir_cre, self.deps, ty, &proj) else {
				continue;
			};
			if consumed && self.ty_info.is_linear(self.hir_cre, self.deps, part_ty) {
				continue;
			}
			self.drop_rest(state, place.clone().project(proj), part_ty, maybe, span);
		}
	}

	fn parts_of(&self, ty: hir::TypeId) -> Vec<Projection> {
		let owner = krate_of(self.hir_cre, self.deps, ty.cid());
		match owner.get(ty).kind {
			TypeKind::Struct(fields) | TypeKind::ItemStruct { fields, .. } => {
				(0..fields.count()).map(Projection::Field).collect()
			}
			TypeKind::Tuple(elems) | TypeKind::ItemTuple { fields: elems, .. } => {
				(0..elems.count()).map(Projection::Field).collect()
			}
			TypeKind::ItemVariant { cases, .. } => {
				(0..cases.count()).map(Projection::VariantPayload).collect()
			}
			TypeKind::Array(_, len) => match krate_of(self.hir_cre, self.deps, len.cid()).get(len).kind {
				hir::ExprKind::Const(len) => (0..len.int_bits().unwrap_or(0) as u64)
					.map(Projection::ConstIndex)
					.collect(),
				_ => vec![],
			},
			_ => vec![],
		}
	}

	fn check_live(&mut self, state: &[LocalState], place: &Place, span: Span) {
		let (path, _) = owned_path(place);
		// Moving out of a global is an error of its own.
		if self.body.locals[place.local.0 as usize].global.is_none()
			&& let Some(moved_at) = state[place.local.0 as usize].missing(path)
		{
			self.report_moved(place, moved_at, span);
		}
	}

	fn report_moved(&mut self, place: &Place, moved_at: Span, span: Span) {
		// One move is reported once, at the first use after it.
		if !self.reported.insert((place.local, moved_at)) {
			return;
		}
		let msg = USE_OF_MOVED_VALUE.args(&[self.name(place.local)]);
		let mut msg = Message::error(msg, Label::new_pos(span));
		if !moved_at.is_builtin() {
			msg = msg + Label::new(moved_at, VALUE_MOVED_HERE);
		}
		self.sum.add(msg);
	}

	fn check_operand(&mut self, state: &mut [LocalState], op: &Operand, span: Span) {
		let (Operand::Copy(place) | Operand::Move(place)) = op else {
			return;
		};
		self.check_live(state, place, span);
		if let Operand::Move(place) = op {
			self.check_move_out(place, span);
		}
		transfer_operand(state, op, span);
	}

	/// Reports a move out of a place that must keep its value.
	fn check_move_out(&mut self, place: &Place, span: Span) {
		let name = self.name(place.local);
		let tys = place_types(self.hir_cre, self.deps, self.body, place);
		let last_deref = place.proj.iter().rposition(|p| *p == Projection::Deref);

		let msg = if let Some(at) = last_deref {
			// What a raw pointer points at is the business of who wrote the code.
			let through = tys
				.get(at)
				.map(|&ty| krate_of(self.hir_cre, self.deps, ty.cid()).get(ty).kind);
			if !matches!(through, Some(TypeKind::Ref { .. })) {
				return;
			}
			CANNOT_MOVE_OUT_OF_REF.args(&[name])
		} else if self.body.locals[place.local.0 as usize].global.is_some() {
			CANNOT_MOVE_OUT_OF_GLOBAL.args(&[name])
		} else if place.proj.iter().any(|p| matches!(p, Projection::Index(_))) {
			CANNOT_MOVE_OUT_OF_UNKNOWN_INDEX.args(&[name])
		} else {
			let own_self = self.body.is_drop_fn && place.local.0 == 0;
			let inside = &tys[..tys.len().min(place.proj.len())];
			let from_drop = inside
				.iter()
				.skip(own_self as usize)
				.any(|&ty| self.ty_info.has_direct_drop(self.hir_cre, self.deps, ty));
			if !from_drop {
				return;
			}
			CANNOT_MOVE_OUT_OF_DROP.args(&[name])
		};
		self.sum.add(Message::error(msg, Label::new_pos(span)));
	}

	fn check_rvalue(&mut self, state: &mut [LocalState], rv: &Rvalue, span: Span) {
		if let Rvalue::Ref { place, .. } | Rvalue::Reborrow { place, .. } = rv {
			self.check_live(state, place, span);
		}
		for op in operands(rv) {
			self.check_operand(state, op, span);
		}

		if let Rvalue::Op { expr, ops } = rv
			&& let hir::ExprKind::Repeat { items, count } = self.hir_cre.get(*expr).kind
			&& self.hir_cre.get(count).kind != hir::ExprKind::Const(hir::Const::U64(1))
		{
			for (op, item) in ops.iter().zip(self.hir_cre.extra_get(items)) {
				if matches!(op, Operand::Move(_)) {
					self.sum.add(Message::error(
						REPEATED_VALUE_IS_NOT_COPY,
						Label::new_pos(self.hir_cre.get(item).pos),
					));
				}
			}
		}
	}

	/// The value a place gets replaces the one it holds, which is dropped first.
	fn check_assign(&mut self, state: &[LocalState], place: &Place, span: Span) {
		self.blame = span;
		let tys = place_types(self.hir_cre, self.deps, self.body, place);
		let Some(&ty) = tys.get(place.proj.len()) else {
			return;
		};

		let (path, exact) = owned_path(place);
		if !exact {
			self.check_live(state, place, span);
			// A raw pointer or a volatile place says nothing of what is there.
			let last_deref = place.proj.iter().rposition(|p| *p == Projection::Deref);
			let raw = last_deref.is_some_and(|at| {
				let through = krate_of(self.hir_cre, self.deps, tys[at].cid()).get(tys[at]);
				matches!(through.kind, TypeKind::Ptr { .. })
			});
			if !raw && !place.volatile && self.ty_info.needs_drop(self.hir_cre, self.deps, ty) {
				let kind = StatementKind::Drop {
					place: place.clone(),
					conditional: false,
				};
				self.out.push(Statement { kind, span });
			}
			return;
		}

		if let Some((_, around)) = path.split_last()
			&& let Some(moved_at) = state[place.local.0 as usize].at(around).span()
		{
			self.report_moved(place, moved_at, span);
			return;
		}
		self.drop_rest(state, place.clone(), ty, false, span);
	}
}


fn successors(term: &TerminatorKind) -> Vec<BlockId> {
	match *term {
		TerminatorKind::Goto(b) => vec![b],
		TerminatorKind::Switch {
			then_bb, else_bb, ..
		} => vec![then_bb, else_bb],
		TerminatorKind::Call { target, .. } => target.into_iter().collect(),
		TerminatorKind::Return(_)
		| TerminatorKind::Trap
		| TerminatorKind::GpuDiscard
		| TerminatorKind::Unreachable => vec![],
	}
}

/// The operands a terminator reads while the locals still live.
fn term_operands(term: &Terminator) -> Vec<&Operand> {
	match &term.kind {
		TerminatorKind::Switch { discr, .. } => vec![discr],
		TerminatorKind::Call { callee, args, .. } => std::iter::once(callee).chain(args).collect(),
		_ => vec![],
	}
}

fn operands(rv: &Rvalue) -> Vec<&Operand> {
	match rv {
		Rvalue::Use(op) | Rvalue::Unary { op, .. } | Rvalue::Cast { op, .. } => vec![op],
		Rvalue::Binary { lhs, rhs, .. } => vec![lhs, rhs],
		Rvalue::Aggregate { operands, .. } | Rvalue::Op { ops: operands, .. } => {
			operands.iter().collect()
		}
		Rvalue::Ref { .. } | Rvalue::Reborrow { .. } => vec![],
	}
}

fn transfer_operand(state: &mut [LocalState], op: &Operand, span: Span) {
	if let Operand::Move(place) = op
		&& let (path, true) = owned_path(place)
	{
		state[place.local.0 as usize].take(path, span);
	}
}

fn transfer_assign(state: &mut [LocalState], place: &Place) {
	let (path, true) = owned_path(place) else {
		return;
	};
	state[place.local.0 as usize].give(path);
}

fn transfer_stmt(state: &mut [LocalState], stmt: &Statement) {
	match &stmt.kind {
		StatementKind::StorageLive(l) | StatementKind::StorageDead(l) => {
			state[l.0 as usize] = LocalState::NONE;
		}
		StatementKind::Assign { place, rvalue } => {
			for op in operands(rvalue) {
				transfer_operand(state, op, stmt.span);
			}
			transfer_assign(state, place);
		}
		StatementKind::CheckIndex { .. } | StatementKind::Drop { .. } | StatementKind::Nop => {}
	}
}
