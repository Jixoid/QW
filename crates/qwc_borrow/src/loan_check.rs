// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::collections::VecDeque;

use qwc_diagnostic::{
	Label, Message, Span, Summary,
	msg::{BORROW_CONFLICT, BORROW_OCCURS_HERE, CANNOT_USE_BORROWED, RETURN_REF_TO_LOCAL},
};
use qwc_hir as hir;
use qwc_mir::{
	BlockId, Body, BorrowKind, LocalId, Operand, Place, Projection, Rvalue, StatementKind,
	TerminatorKind,
};
use qwc_mir_gen::TypeInfo;
use qwc_string_interner::StrInterner;


/// Compact bitset backed by `Vec<u64>`.
#[derive(Clone, PartialEq, Eq, Default)]
struct BitSet {
	words: Vec<u64>,
}

impl BitSet {
	fn with_bits(n: usize) -> Self {
		Self {
			words: vec![0; n.div_ceil(64)],
		}
	}

	fn insert(&mut self, bit: usize) -> bool {
		let w = bit / 64;
		if w >= self.words.len() {
			self.words.resize(w + 1, 0);
		}
		let mask = 1u64 << (bit % 64);
		let prev = self.words[w];
		self.words[w] |= mask;
		prev != self.words[w]
	}

	fn remove(&mut self, bit: usize) {
		let w = bit / 64;
		if w < self.words.len() {
			self.words[w] &= !(1u64 << (bit % 64));
		}
	}

	fn contains(&self, bit: usize) -> bool {
		let w = bit / 64;
		w < self.words.len() && (self.words[w] & (1u64 << (bit % 64))) != 0
	}

	fn clear(&mut self) {
		self.words.fill(0);
	}

	fn union_with(&mut self, other: &Self) -> bool {
		if other.words.len() > self.words.len() {
			self.words.resize(other.words.len(), 0);
		}
		let mut changed = false;
		for (a, &b) in self.words.iter_mut().zip(other.words.iter()) {
			let prev = *a;
			*a |= b;
			if *a != prev {
				changed = true;
			}
		}
		changed
	}

	fn iter(&self) -> impl Iterator<Item = usize> + '_ {
		self.words.iter().enumerate().flat_map(|(wi, &word)| {
			let mut w = word;
			std::iter::from_fn(move || {
				if w == 0 {
					return None;
				}
				let tz = w.trailing_zeros() as usize;
				w &= w - 1;
				Some(wi * 64 + tz)
			})
		})
	}
}


#[derive(Debug, Clone)]
struct Loan {
	place: Place,
	kind: BorrowKind,
	span: Span,
	/// Statement location `(bb_idx, stmt_idx)` that created this loan.
	site: (usize, usize),
	/// True for implicit reborrows (`Rvalue::Reborrow`) of an existing `&uniq` reference.
	is_reborrow: bool,
}


pub fn check_borrows(
	hir_cre: &hir::Krate,
	deps: &hir::Deps,
	body: &Body,
	ty_info: &TypeInfo,
	sin: &StrInterner,
	sum: &mut Summary,
) {
	let n_blocks = body.blocks.len();
	let n_locals = body.locals.len();
	if n_blocks == 0 || n_locals == 0 {
		return;
	}

	// 1. Collect all loans created in the body.
	let mut loans: Vec<Loan> = Vec::new();
	let mut site_to_loan: Vec<Vec<Option<usize>>> = body
		.blocks
		.iter()
		.map(|bb| vec![None; bb.stmts.len()])
		.collect();

	for (bi, bb) in body.blocks.iter().enumerate() {
		for (si, stmt) in bb.stmts.iter().enumerate() {
			if let StatementKind::Assign { rvalue, .. } = &stmt.kind {
				let info = match rvalue {
					Rvalue::Ref { kind, place } => Some((*kind, place, false)),
					Rvalue::Reborrow { kind, place } => Some((*kind, place, true)),
					_ => None,
				};
				if let Some((kind, place, is_reborrow)) = info {
					let id = loans.len();
					loans.push(Loan {
						place: place.clone(),
						kind,
						span: stmt.span,
						site: (bi, si),
						is_reborrow,
					});
					site_to_loan[bi][si] = Some(id);
				}
			}
		}
	}

	if loans.is_empty() {
		return;
	}
	let n_loans = loans.len();

	// 2. Backward liveness analysis over `LocalId`s.
	let (live_in, live_out) = compute_liveness(body);

	// 3. Forward Polonius origin/loan dataflow analysis.
	//    `entry_loans[bb][local]` = set of loans that `local` may hold on entry to `bb`.
	let mut entry_loans: Vec<Option<Vec<BitSet>>> = vec![None; n_blocks];
	let mut entry_activated: Vec<Option<BitSet>> = vec![None; n_blocks];
	entry_loans[0] = Some(vec![BitSet::with_bits(n_loans); n_locals]);
	entry_activated[0] = Some(BitSet::with_bits(n_loans));

	let mut worklist = VecDeque::new();
	worklist.push_back(BlockId(0));

	while let Some(bb_id) = worklist.pop_front() {
		let bi = bb_id.0 as usize;
		let Some(mut cur_loans) = entry_loans[bi].clone() else {
			continue;
		};
		let mut cur_act = entry_activated[bi].clone().unwrap();

		let bb = &body.blocks[bi];
		for (si, stmt) in bb.stmts.iter().enumerate() {
			transfer_loans_stmt(
				&mut cur_loans,
				&mut cur_act,
				stmt,
				site_to_loan[bi][si],
				hir_cre,
				deps,
				body,
				ty_info,
			);
		}
		transfer_loans_term(
			&mut cur_loans,
			&mut cur_act,
			&bb.term.kind,
			hir_cre,
			deps,
			body,
			ty_info,
		);

		for succ in successors(&bb.term.kind) {
			let si = succ.0 as usize;
			let mut changed = false;
			match &mut entry_loans[si] {
				None => {
					entry_loans[si] = Some(cur_loans.clone());
					changed = true;
				}
				Some(existing) => {
					for (a, b) in existing.iter_mut().zip(cur_loans.iter()) {
						if a.union_with(b) {
							changed = true;
						}
					}
				}
			}
			match &mut entry_activated[si] {
				None => {
					entry_activated[si] = Some(cur_act.clone());
					changed = true;
				}
				Some(existing) => {
					if existing.union_with(&cur_act) {
						changed = true;
					}
				}
			}
			if changed {
				worklist.push_back(succ);
			}
		}
	}

	// 4. Check conflicts at every statement & terminator using exact per-point liveness!
	for bi in 0..n_blocks {
		let Some(mut cur_loans) = entry_loans[bi].clone() else {
			continue;
		};
		let mut cur_act = entry_activated[bi].clone().unwrap();

		let bb = &body.blocks[bi];
		// Precompute `live_after[si]` for each statement by walking backward from `live_out[bi]`.
		let mut live_after = vec![BitSet::with_bits(n_locals); bb.stmts.len()];
		let mut cur_live = live_out[bi].clone();
		add_term_uses(&mut cur_live, &bb.term.kind, body);
		for si in (0..bb.stmts.len()).rev() {
			live_after[si] = cur_live.clone();
			step_liveness_backward(&mut cur_live, &bb.stmts[si].kind);
		}
		let _ = &live_in;

		for (si, stmt) in bb.stmts.iter().enumerate() {
			let span = stmt.span;
			let active = active_loans(&cur_loans, &live_after[si], n_loans);

			match &stmt.kind {
				StatementKind::Assign { place, rvalue } => {
					// Check rvalue borrows & moves against currently active loans.
					match rvalue {
						Rvalue::Ref { kind, place: borrowed }
						| Rvalue::Reborrow {
							kind,
							place: borrowed,
						} => {
							check_new_borrow(
								&loans,
								&active,
								&cur_act,
								*kind,
								borrowed,
								span,
								(bi, si),
								body,
								sin,
								sum,
							);
						}
						_ => {
							for_each_rvalue_operand(rvalue, |op| {
								if let Operand::Move(mp) = op
									&& !has_deref(mp)
								{
									check_write_or_move(
										&loans,
										&active,
										mp,
										"move out of",
										span,
										body,
										sin,
										sum,
									);
								}
							});
						}
					}

					// Check assignment to LHS place against active loans.
					if !has_deref(place) {
						check_write_or_move(
							&loans,
							&active,
							place,
							"assign to",
							span,
							body,
							sin,
							sum,
						);
					}
				}
				StatementKind::StorageLive(_)
				| StatementKind::StorageDead(_)
				| StatementKind::Drop { .. }
				| StatementKind::Nop => {}
			}

			transfer_loans_stmt(
				&mut cur_loans,
				&mut cur_act,
				stmt,
				site_to_loan[bi][si],
				hir_cre,
				deps,
				body,
				ty_info,
			);
		}

		// Check terminator.
		let tspan = bb.term.span;
		let active_term = active_loans(&cur_loans, &live_out[bi], n_loans);
		match &bb.term.kind {
			TerminatorKind::Call { callee, args, .. } => {
				if let Operand::Move(mp) = callee
					&& !has_deref(mp)
				{
					check_write_or_move(
						&loans,
						&active_term,
						mp,
						"move out of",
						tspan,
						body,
						sin,
						sum,
					);
				}
				for arg in args {
					if let Operand::Move(mp) = arg
						&& !has_deref(mp)
					{
						check_write_or_move(
							&loans,
							&active_term,
							mp,
							"move out of",
							tspan,
							body,
							sin,
							sum,
						);
					}
				}
			}
			TerminatorKind::Return => {
				for &ret_loc in &body.return_locals {
					let idx = ret_loc.0 as usize;
					if idx >= n_locals {
						continue;
					}
					for lid in cur_loans[idx].iter() {
						let loan = &loans[lid];
						let borrows_stack_slot = !has_deref(&loan.place)
							&& !(loan.is_reborrow && loan.place.local.0 < body.param_count);
						if borrows_stack_slot {
							let target = &body.locals[loan.place.local.0 as usize];
							let lname = target.name.map(|s| sin.str(s)).unwrap_or("<temporary>");
							sum.add(
								Message::error(
									RETURN_REF_TO_LOCAL.args(&[lname]),
									Label::new_pos(tspan),
								) + Label::new(loan.span, BORROW_OCCURS_HERE),
							);
						}
					}
				}
			}
			TerminatorKind::Goto(_) | TerminatorKind::Switch { .. } | TerminatorKind::Unreachable => {}
		}
	}
}


fn compute_liveness(body: &Body) -> (Vec<BitSet>, Vec<BitSet>) {
	let n_blocks = body.blocks.len();
	let n_locals = body.locals.len();

	let mut live_in = vec![BitSet::with_bits(n_locals); n_blocks];
	let mut live_out = vec![BitSet::with_bits(n_locals); n_blocks];

	let mut changed = true;
	while changed {
		changed = false;
		for bi in (0..n_blocks).rev() {
			let bb = &body.blocks[bi];
			let mut out = BitSet::with_bits(n_locals);
			for succ in successors(&bb.term.kind) {
				out.union_with(&live_in[succ.0 as usize]);
			}

			let mut cur = out.clone();
			add_term_uses(&mut cur, &bb.term.kind, body);
			for stmt in bb.stmts.iter().rev() {
				step_liveness_backward(&mut cur, &stmt.kind);
			}

			if live_out[bi] != out {
				live_out[bi] = out;
				changed = true;
			}
			if live_in[bi] != cur {
				live_in[bi] = cur;
				changed = true;
			}
		}
	}

	(live_in, live_out)
}

fn add_place_uses(live: &mut BitSet, place: &Place) {
	live.insert(place.local.0 as usize);
	for proj in &place.proj {
		if let Projection::Index(idx) = proj {
			live.insert(idx.0 as usize);
		}
	}
}

fn add_operand_uses(live: &mut BitSet, op: &Operand) {
	if let Operand::Copy(p) | Operand::Move(p) = op {
		add_place_uses(live, p);
	}
}

fn add_term_uses(live: &mut BitSet, term: &TerminatorKind, body: &Body) {
	match term {
		TerminatorKind::Switch { discr, .. } => add_operand_uses(live, discr),
		TerminatorKind::Call {
			callee, args, dest, ..
		} => {
			if let Some(d) = dest {
				if d.is_local() {
					live.remove(d.local.0 as usize);
				} else {
					add_place_uses(live, d);
				}
			}
			add_operand_uses(live, callee);
			for a in args {
				add_operand_uses(live, a);
			}
		}
		TerminatorKind::Return => {
			for &r in &body.return_locals {
				live.insert(r.0 as usize);
			}
		}
		TerminatorKind::Goto(_) | TerminatorKind::Unreachable => {}
	}
}

fn step_liveness_backward(live: &mut BitSet, kind: &StatementKind) {
	match kind {
		StatementKind::Assign { place, rvalue } => {
			if place.is_local() {
				live.remove(place.local.0 as usize);
			} else {
				add_place_uses(live, place);
			}
			match rvalue {
				Rvalue::Ref { place: p, .. } | Rvalue::Reborrow { place: p, .. } => {
					add_place_uses(live, p);
				}
				_ => {
					for_each_rvalue_operand(rvalue, |op| add_operand_uses(live, op));
				}
			}
		}
		StatementKind::StorageLive(l) | StatementKind::StorageDead(l) => {
			live.remove(l.0 as usize);
		}
		StatementKind::Drop { place, .. } => {
			add_place_uses(live, place);
		}
		StatementKind::Nop => {}
	}
}

fn active_loans(cur_loans: &[BitSet], live_locals: &BitSet, n_loans: usize) -> BitSet {
	let mut active = BitSet::with_bits(n_loans);
	for loc in live_locals.iter() {
		if loc < cur_loans.len() {
			active.union_with(&cur_loans[loc]);
		}
	}
	active
}

#[allow(clippy::too_many_arguments)]
fn transfer_loans_stmt(
	cur_loans: &mut [BitSet],
	cur_act: &mut BitSet,
	stmt: &qwc_mir::Statement,
	created_loan: Option<usize>,
	hir_cre: &hir::Krate,
	deps: &hir::Deps,
	body: &Body,
	ty_info: &TypeInfo,
) {
	let n_locals = body.locals.len();
	match &stmt.kind {
		StatementKind::StorageLive(l) | StatementKind::StorageDead(l) => {
			let idx = l.0 as usize;
			if idx < n_locals {
				cur_loans[idx].clear();
			}
		}
		StatementKind::Assign { place, rvalue } => {
			let dst = place.local.0 as usize;
			if dst >= n_locals {
				return;
			}
			let dst_ty = body.locals[dst].ty;
			if !ty_info.may_contain_ref(hir_cre, deps, dst_ty) {
				if place.is_local() {
					cur_loans[dst].clear();
				}
				return;
			}
			let mut next = BitSet::with_bits(cur_loans[dst].words.len() * 64);
			if let Some(lid) = created_loan {
				next.insert(lid);
				// Reborrowing an existing `&uniq` reference also inherits its underlying loans.
				if let Rvalue::Reborrow { place: src_place, .. } = rvalue {
					let src = src_place.local.0 as usize;
					if src < n_locals {
						next.union_with(&cur_loans[src]);
					}
				}
				if matches!(
					rvalue,
					Rvalue::Ref {
						kind: BorrowKind::Shared | BorrowKind::Unique,
						..
					} | Rvalue::Reborrow {
						kind: BorrowKind::Shared | BorrowKind::Unique,
						..
					}
				) {
					cur_act.insert(lid);
				}
			} else {
				for_each_rvalue_operand(rvalue, |op| {
					if let Operand::Copy(p) | Operand::Move(p) = op {
						let src = p.local.0 as usize;
						if src < n_locals {
							next.union_with(&cur_loans[src]);
						}
					}
				});
			}
			if place.is_local() {
				cur_loans[dst] = next;
			} else {
				cur_loans[dst].union_with(&next);
			}
		}
		StatementKind::Drop { .. } | StatementKind::Nop => {}
	}
}

fn transfer_loans_term(
	cur_loans: &mut [BitSet],
	cur_act: &mut BitSet,
	term: &TerminatorKind,
	hir_cre: &hir::Krate,
	deps: &hir::Deps,
	body: &Body,
	ty_info: &TypeInfo,
) {
	if let TerminatorKind::Call { args, dest, .. } = term {
		let mut arg_loans = BitSet::default();
		for arg in args {
			if let Operand::Copy(p) | Operand::Move(p) = arg {
				let src = p.local.0 as usize;
				if src < cur_loans.len() {
					// Activate any two-phase loans passed into the call!
					cur_act.union_with(&cur_loans[src]);
					arg_loans.union_with(&cur_loans[src]);
				}
			}
		}
		if let Some(d) = dest {
			let dst = d.local.0 as usize;
			if dst < cur_loans.len() {
				let d_ty = body.locals[dst].ty;
				if ty_info.may_contain_ref(hir_cre, deps, d_ty) {
					if d.is_local() {
						cur_loans[dst] = arg_loans;
					} else {
						cur_loans[dst].union_with(&arg_loans);
					}
				} else if d.is_local() {
					cur_loans[dst].clear();
				}
			}
		}
	}
}

#[allow(clippy::too_many_arguments)]
fn check_new_borrow(
	loans: &[Loan],
	active: &BitSet,
	activated: &BitSet,
	new_kind: BorrowKind,
	new_place: &Place,
	span: Span,
	site: (usize, usize),
	body: &Body,
	sin: &StrInterner,
	sum: &mut Summary,
) {
	for lid in active.iter() {
		let existing = &loans[lid];
		if existing.site == site {
			continue;
		}
		if !places_conflict(&existing.place, new_place) {
			continue;
		}

		let conflicts = match (existing.kind, new_kind) {
			(BorrowKind::Shared, BorrowKind::Shared) => false,
			// Reserved (not yet activated) two-phase unique borrow allows shared borrows!
			(BorrowKind::UniqueTwoPhase, BorrowKind::Shared) => activated.contains(lid),
			_ => true,
		};

		if conflicts {
			let lname = local_name(body, new_place.local, sin);
			let new_str = if matches!(new_kind, BorrowKind::Shared) {
				"shared"
			} else {
				"unique"
			};
			let old_str = if matches!(existing.kind, BorrowKind::Shared) {
				"shared"
			} else {
				"unique"
			};
			sum.add(
				Message::error(
					BORROW_CONFLICT.args(&[lname, new_str, old_str]),
					Label::new_pos(span),
				) + Label::new(existing.span, BORROW_OCCURS_HERE),
			);
			return;
		}
	}
}

#[allow(clippy::too_many_arguments)]
fn check_write_or_move(
	loans: &[Loan],
	active: &BitSet,
	place: &Place,
	action: &str,
	span: Span,
	body: &Body,
	sin: &StrInterner,
	sum: &mut Summary,
) {
	for lid in active.iter() {
		let existing = &loans[lid];
		if places_conflict(&existing.place, place) {
			let lname = local_name(body, place.local, sin);
			sum.add(
				Message::error(
					CANNOT_USE_BORROWED.args(&[action, lname]),
					Label::new_pos(span),
				) + Label::new(existing.span, BORROW_OCCURS_HERE),
			);
			return;
		}
	}
}

fn places_conflict(a: &Place, b: &Place) -> bool {
	if a.local != b.local {
		return false;
	}
	for (pa, pb) in a.proj.iter().zip(b.proj.iter()) {
		match (pa, pb) {
			(Projection::Field(fa), Projection::Field(fb)) if fa != fb => return false,
			(Projection::VariantPayload(ca), Projection::VariantPayload(cb)) if ca != cb => {
				return false;
			}
			_ => {}
		}
	}
	true
}

fn has_deref(place: &Place) -> bool {
	place.proj.iter().any(|p| matches!(p, Projection::Deref))
}

fn local_name<'a>(body: &Body, local: LocalId, sin: &'a StrInterner) -> &'a str {
	body.locals
		.get(local.0 as usize)
		.and_then(|l| l.name)
		.map(|s| sin.str(s))
		.unwrap_or("<temporary>")
}

fn for_each_rvalue_operand(rv: &Rvalue, mut f: impl FnMut(&Operand)) {
	match rv {
		Rvalue::Use(op) | Rvalue::Unary(op) | Rvalue::Cast(op) => f(op),
		Rvalue::Binary(a, b) => {
			f(a);
			f(b);
		}
		Rvalue::Aggregate { operands, .. } | Rvalue::Op(operands) => {
			for op in operands {
				f(op);
			}
		}
		Rvalue::Ref { .. } | Rvalue::Reborrow { .. } => {}
	}
}

fn successors(term: &TerminatorKind) -> Vec<BlockId> {
	match *term {
		TerminatorKind::Goto(b) => vec![b],
		TerminatorKind::Switch {
			then_bb, else_bb, ..
		} => vec![then_bb, else_bb],
		TerminatorKind::Call {
			target: Some(b), ..
		} => vec![b],
		TerminatorKind::Call { target: None, .. }
		| TerminatorKind::Return
		| TerminatorKind::Unreachable => Vec::new(),
	}
}
