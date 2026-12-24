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
	msg::{
		ASSOCIATED_TYPE_BORROWS_FROM_SELF, BORROW_CONFLICT, BORROW_OCCURS_HERE,
		BORROWED_VALUE_DOES_NOT_LIVE_LONG_ENOUGH, CANNOT_MUTATE_BEHIND_SHARED_REF, CANNOT_USE_BORROWED,
		RETURN_LIFETIME_MISMATCH, RETURN_REF_TO_LOCAL,
	},
};
use qwc_hir::{self as hir, TypeKind};
use qwc_mir::{
	BlockId, Body, BorrowKind, LocalId, Operand, Place, Projection, Rvalue, StatementKind,
	TerminatorKind,
};
use qwc_mir_gen::{TypeInfo, krate_of, place_types};
use qwc_string_interner::StrInterner;
use rustc_hash::FxHashSet;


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
	/// True if the borrowed value ends with the function's frame.
	on_stack: bool,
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

	// 1. Collect all loans created in the body (expanding partial views into per-field loans).
	let on_stack =
		|place: &Place| !has_deref(place) && body.locals[place.local.0 as usize].global.is_none();
	let mut loans: Vec<Loan> = Vec::new();
	let mut site_to_loans: Vec<Vec<Option<(usize, usize)>>> = body
		.blocks
		.iter()
		.map(|bb| vec![None; bb.stmts.len()])
		.collect();

	for (bi, bb) in body.blocks.iter().enumerate() {
		for (si, stmt) in bb.stmts.iter().enumerate() {
			if let StatementKind::Assign { rvalue, .. } = &stmt.kind {
				let info = match rvalue {
					Rvalue::Ref { kind, place, view } => Some((*kind, place, *view, false)),
					Rvalue::Reborrow { kind, place, view } => Some((*kind, place, *view, true)),
					_ => None,
				};
				if let Some((kind, place, view, is_reborrow)) = info {
					let start = loans.len();
					if view.is_partial() {
						let base = if is_reborrow {
							place.clone().project(Projection::Deref)
						} else {
							place.clone()
						};
						for fidx in 0u32..64 {
							let bit = 1u64 << fidx;
							if (view.read & bit) != 0 {
								loans.push(Loan {
									on_stack: on_stack(&base),
									place: base.clone().project(Projection::Field(fidx)),
									kind: BorrowKind::Shared,
									span: stmt.span,
									site: (bi, si),
									is_reborrow,
								});
							}
							if (view.uniq & bit) != 0 {
								let fk = if kind == BorrowKind::UniqueTwoPhase {
									BorrowKind::UniqueTwoPhase
								} else {
									BorrowKind::Unique
								};
								loans.push(Loan {
									on_stack: on_stack(&base),
									place: base.clone().project(Projection::Field(fidx)),
									kind: fk,
									span: stmt.span,
									site: (bi, si),
									is_reborrow,
								});
							}
						}
					} else {
						// A reborrow is of what the reference points at.
						let place = if is_reborrow {
							place.clone().project(Projection::Deref)
						} else {
							place.clone()
						};
						loans.push(Loan {
							on_stack: on_stack(&place),
							place,
							kind,
							span: stmt.span,
							site: (bi, si),
							is_reborrow,
						});
					}
					let end = loans.len();
					if start < end {
						site_to_loans[bi][si] = Some((start, end));
					}
				}
			}
		}
	}

	let n_loans = loans.len();

	// 2. Backward liveness analysis over `LocalId`s.
	let (live_in, live_out) = compute_liveness(body);

	// 3. Forward Polonius origin/loan + parameter-origin dataflow analysis.
	//    `entry_loans[bb][local]` = set of loans that `local` may hold on entry to `bb`.
	//    `entry_params[bb][local]` = bitmask of function parameters whose reference `local` may hold.
	let mut entry_loans: Vec<Option<Vec<BitSet>>> = vec![None; n_blocks];
	let mut entry_activated: Vec<Option<BitSet>> = vec![None; n_blocks];
	let mut entry_params: Vec<Option<Vec<u64>>> = vec![None; n_blocks];
	entry_loans[0] = Some(vec![BitSet::with_bits(n_loans); n_locals]);
	entry_activated[0] = Some(BitSet::with_bits(n_loans));
	let mut init_params = vec![0u64; n_locals];
	for (pi, slot) in init_params
		.iter_mut()
		.enumerate()
		.take((body.param_count as usize).min(64))
	{
		*slot = 1u64 << pi;
	}
	entry_params[0] = Some(init_params);

	let mut worklist = VecDeque::new();
	worklist.push_back(BlockId(0));

	while let Some(bb_id) = worklist.pop_front() {
		let bi = bb_id.0 as usize;
		let Some(mut cur_loans) = entry_loans[bi].clone() else {
			continue;
		};
		let mut cur_act = entry_activated[bi].clone().unwrap();
		let mut cur_params = entry_params[bi].clone().unwrap();

		let bb = &body.blocks[bi];
		for (si, stmt) in bb.stmts.iter().enumerate() {
			transfer_loans_stmt(
				&mut cur_loans,
				&mut cur_act,
				&mut cur_params,
				stmt,
				site_to_loans[bi][si],
				&loans,
				hir_cre,
				deps,
				body,
				ty_info,
			);
		}
		transfer_loans_term(
			&mut cur_loans,
			&mut cur_act,
			&mut cur_params,
			&bb.term.kind,
			&loans,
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
			match &mut entry_params[si] {
				None => {
					entry_params[si] = Some(cur_params.clone());
					changed = true;
				}
				Some(existing) => {
					for (a, &b) in existing.iter_mut().zip(cur_params.iter()) {
						let prev = *a;
						*a |= b;
						if *a != prev {
							changed = true;
						}
					}
				}
			}
			if changed {
				worklist.push_back(succ);
			}
		}
	}

	let mut reported = BitSet::with_bits(n_loans);
	let mut outlived = vec![];
	let mut returned = vec![];
	let mut clashed = FxHashSet::default();

	// 4. Check conflicts at every statement & terminator using exact per-point liveness!
	for bi in 0..n_blocks {
		let Some(mut cur_loans) = entry_loans[bi].clone() else {
			continue;
		};
		let mut cur_act = entry_activated[bi].clone().unwrap();
		let mut cur_params = entry_params[bi].clone().unwrap();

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
					// Check rvalue borrows, reads, & moves against currently active loans.
					match rvalue {
						Rvalue::Ref {
							kind,
							place: borrowed,
							..
						}
						| Rvalue::Reborrow {
							kind,
							place: borrowed,
							..
						} => {
							if !matches!(kind, BorrowKind::Shared)
								&& place_is_behind_shared_ref(hir_cre, deps, body, borrowed)
							{
								let lname = local_name(body, borrowed.local, sin);
								sum.add(Message::error(
									CANNOT_MUTATE_BEHIND_SHARED_REF.args(&["borrow as unique", lname]),
									Label::new_pos(span),
								));
							}
							if let Some((lstart, lend)) = site_to_loans[bi][si] {
								for lid in lstart..lend {
									check_new_borrow(
										&loans,
										&active,
										&cur_act,
										loans[lid].kind,
										&loans[lid].place,
										span,
										(bi, si),
										body,
										sin,
										sum,
									);
								}
							}
						}
						_ => {
							for_each_rvalue_operand(rvalue, |op| match op {
								Operand::Move(mp) if !has_deref(mp) => {
									check_write_or_move(
										&loans,
										&active,
										mp,
										"move out of",
										span,
										hir_cre,
										deps,
										body,
										sin,
										sum,
									);
								}
								Operand::Copy(cp) => {
									check_read(
										&loans,
										&active,
										&cur_act,
										cp,
										span,
										body,
										sin,
										&mut clashed,
										sum,
									);
								}
								_ => {}
							});
						}
					}

					// Check assignment to LHS place: shared-ref freezing, out-param escape, and active loans.
					if has_deref(place) {
						if place_is_behind_shared_ref(hir_cre, deps, body, place) {
							let lname = local_name(body, place.local, sin);
							sum.add(Message::error(
								CANNOT_MUTATE_BEHIND_SHARED_REF.args(&["assign to", lname]),
								Label::new_pos(span),
							));
						}
						let writes_through_param = (place.local.0 < body.param_count
							|| cur_params[place.local.0 as usize] != 0)
							&& !place_derefs_raw_ptr(hir_cre, deps, body, place);
						if writes_through_param {
							let rhs_loans =
								collect_rvalue_loans(rvalue, site_to_loans[bi][si], &cur_loans, n_locals);
							for lid in rhs_loans.iter() {
								let loan = &loans[lid];
								let borrows_stack_slot =
									loan.on_stack && !(loan.is_reborrow && loan.place.local.0 < body.param_count);
								if borrows_stack_slot {
									let lname = local_name(body, loan.place.local, sin);
									sum.add(
										Message::error(
											BORROWED_VALUE_DOES_NOT_LIVE_LONG_ENOUGH.args(&[lname]),
											Label::new_pos(span),
										) + Label::new(loan.span, BORROW_OCCURS_HERE),
									);
									break;
								}
							}
						}
					}
					check_write_or_move(
						&loans,
						&active,
						place,
						"assign to",
						span,
						hir_cre,
						deps,
						body,
						sin,
						sum,
					);
				}
				StatementKind::StorageDead(dead_local) => {
					// Check that no live local after this point still holds a loan of `dead_local`. One that is
					// returned is checked there.
					let mut live = live_after[si].clone();
					for ret in &body.return_locals {
						live.remove(ret.0 as usize);
					}
					for lid in active_loans(&cur_loans, &live, n_loans).iter() {
						let loan = &loans[lid];
						if loan.place.local == *dead_local && !has_deref(&loan.place) && !loan.is_reborrow {
							outlived.push(lid);
							break;
						}
					}
				}
				StatementKind::StorageLive(_)
				| StatementKind::CheckIndex { .. }
				| StatementKind::Drop { .. }
				| StatementKind::Nop => {}
			}

			transfer_loans_stmt(
				&mut cur_loans,
				&mut cur_act,
				&mut cur_params,
				stmt,
				site_to_loans[bi][si],
				&loans,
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
			TerminatorKind::Switch { discr, .. } => {
				if let Operand::Copy(cp) = discr {
					check_read(
						&loans,
						&active_term,
						&cur_act,
						cp,
						tspan,
						body,
						sin,
						&mut clashed,
						sum,
					);
				}
			}
			TerminatorKind::Call { callee, args, .. } => {
				// Collect loans active AT the call (live after call + all call arguments)
				// so activating a reserved two-phase borrow detects conflicts with sibling args.
				let mut active_at_call = active_term.clone();
				for arg in args {
					if let Operand::Copy(p) | Operand::Move(p) = arg {
						let src = p.local.0 as usize;
						if src < n_locals {
							active_at_call.union_with(&cur_loans[src]);
						}
					}
				}
				for arg in args {
					if let Operand::Copy(p) | Operand::Move(p) = arg {
						let src = p.local.0 as usize;
						if src < n_locals {
							for lid in cur_loans[src].iter() {
								if loans[lid].kind == BorrowKind::UniqueTwoPhase && !cur_act.contains(lid) {
									let activating = &loans[lid];
									for other_lid in active_at_call.iter() {
										if other_lid == lid {
											continue;
										}
										let existing = &loans[other_lid];
										if places_conflict(&existing.place, &activating.place) {
											let lname = local_name(body, activating.place.local, sin);
											let old_str = if matches!(existing.kind, BorrowKind::Shared) {
												"shared"
											} else {
												"unique"
											};
											sum.add(
												Message::error(
													BORROW_CONFLICT.args(&[lname, "unique", old_str]),
													Label::new_pos(tspan),
												) + Label::new(existing.span, BORROW_OCCURS_HERE),
											);
											break;
										}
									}
								}
							}
						}
					}
				}
				match callee {
					Operand::Move(mp) if !has_deref(mp) => {
						check_write_or_move(
							&loans,
							&active_term,
							mp,
							"move out of",
							tspan,
							hir_cre,
							deps,
							body,
							sin,
							sum,
						);
					}
					Operand::Copy(cp) => {
						check_read(
							&loans,
							&active_term,
							&cur_act,
							cp,
							tspan,
							body,
							sin,
							&mut clashed,
							sum,
						);
					}
					_ => {}
				}
				for arg in args {
					match arg {
						Operand::Move(mp) if !has_deref(mp) => {
							check_write_or_move(
								&loans,
								&active_term,
								mp,
								"move out of",
								tspan,
								hir_cre,
								deps,
								body,
								sin,
								sum,
							);
						}
						Operand::Copy(cp) => {
							check_read(
								&loans,
								&active_term,
								&cur_act,
								cp,
								tspan,
								body,
								sin,
								&mut clashed,
								sum,
							);
						}
						_ => {}
					}
				}
			}
			TerminatorKind::Return(_) => {
				for &ret_loc in &body.return_locals {
					let idx = ret_loc.0 as usize;
					if idx >= n_locals {
						continue;
					}
					let ret_span = body.locals[idx].span;
					for lid in cur_loans[idx].iter() {
						let loan = &loans[lid];
						let borrows_stack_slot =
							loan.on_stack && !(loan.is_reborrow && loan.place.local.0 < body.param_count);
						if borrows_stack_slot {
							returned.push((lid, ret_span));
						}
					}
					// Verify declared return lifetime (`&@x T`, `&@(x, y) T`, `&.static T`).
					match body.ret_lifetime {
						hir::Lifetime::ParamSet(allowed) => {
							let actual = cur_params[idx];
							if (actual & !allowed) != 0 {
								let expected = format_param_mask(body, allowed, sin);
								sum.add(Message::error(
									RETURN_LIFETIME_MISMATCH.args(&[&expected]),
									Label::new_pos(ret_span),
								));
							}
						}
						hir::Lifetime::Static => {
							if cur_params[idx] != 0 {
								sum.add(Message::error(
									RETURN_LIFETIME_MISMATCH.args(&[".static"]),
									Label::new_pos(ret_span),
								));
							}
						}
						hir::Lifetime::Held => {
							let of_self = cur_loans[idx].iter().find(|&lid| {
								let place = &loans[lid].place;
								place.local.0 == 0 && !outlives_borrow(hir_cre, deps, body, place)
							});
							if let Some(lid) = of_self {
								sum.add(
									Message::error(ASSOCIATED_TYPE_BORROWS_FROM_SELF, Label::new_pos(ret_span))
										+ Label::new(loans[lid].span, BORROW_OCCURS_HERE),
								);
							}
						}
						hir::Lifetime::Elided | hir::Lifetime::Region(_) => {}
					}
				}
			}
			TerminatorKind::Goto(_)
			| TerminatorKind::Trap
			| TerminatorKind::GpuDiscard
			| TerminatorKind::Unreachable => {}
		}
	}

	for (lid, span) in returned {
		if reported.insert(lid) {
			let lname = local_name(body, loans[lid].place.local, sin);
			let msg = Message::error(RETURN_REF_TO_LOCAL.args(&[lname]), Label::new_pos(span));
			sum.add(msg + Label::new(loans[lid].span, BORROW_OCCURS_HERE));
		}
	}
	for lid in outlived {
		if reported.insert(lid) {
			let lname = local_name(body, loans[lid].place.local, sin);
			let msg = BORROWED_VALUE_DOES_NOT_LIVE_LONG_ENOUGH.args(&[lname]);
			let msg = Message::error(msg, Label::new_pos(loans[lid].span));
			sum.add(msg + Label::new(loans[lid].span, BORROW_OCCURS_HERE));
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
		TerminatorKind::Return(val) => {
			if let Some(op) = val {
				add_operand_uses(live, op);
			}
			for &r in &body.return_locals {
				live.insert(r.0 as usize);
			}
		}
		TerminatorKind::Goto(_)
		| TerminatorKind::Trap
		| TerminatorKind::GpuDiscard
		| TerminatorKind::Unreachable => {}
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
		StatementKind::CheckIndex { place, index } => {
			add_place_uses(live, place);
			add_operand_uses(live, index);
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
	cur_params: &mut [u64],
	stmt: &qwc_mir::Statement,
	created_loans: Option<(usize, usize)>,
	loans: &[Loan],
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
				cur_params[idx] = 0;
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
					cur_params[dst] = 0;
				}
				return;
			}
			// A number written through a reference takes no loans along.
			let tys = place_types(hir_cre, deps, body, place);
			if tys.len() > place.proj.len() && !ty_info.may_contain_ref(hir_cre, deps, tys[tys.len() - 1])
			{
				return;
			}
			let mut next = BitSet::with_bits(cur_loans[dst].words.len() * 64);
			let mut next_params = 0u64;
			if let Some((lstart, lend)) = created_loans {
				for (lid, loan) in loans.iter().enumerate().take(lend).skip(lstart) {
					next.insert(lid);
					// Made again, as in a loop, it has not been used yet.
					if loan.kind == BorrowKind::UniqueTwoPhase {
						cur_act.remove(lid);
					} else {
						cur_act.insert(lid);
					}
				}
				match rvalue {
					Rvalue::Ref {
						place: src_place, ..
					} => {
						let src = src_place.local.0 as usize;
						// What the borrowed value, or a reference on the way to it, borrows stays borrowed.
						if src < n_locals {
							if !place_derefs_raw_ptr(hir_cre, deps, body, src_place) {
								next.union_with(&cur_loans[src]);
							}
							if has_deref(src_place) {
								next_params |= cur_params[src];
							}
						}
					}
					Rvalue::Reborrow {
						place: src_place, ..
					} => {
						let src = src_place.local.0 as usize;
						if src < n_locals {
							next.union_with(&cur_loans[src]);
							next_params |= cur_params[src];
						}
					}
					_ => {}
				}
			} else {
				for_each_rvalue_operand(rvalue, |op| {
					if let Operand::Copy(p) | Operand::Move(p) = op {
						let src = p.local.0 as usize;
						if src < n_locals {
							next.union_with(&cur_loans[src]);
							next_params |= cur_params[src];
						}
					}
				});
			}
			if place.is_local() {
				// What `*dst` named is out of reach; those loans can no longer be broken through it.
				let gone: Vec<usize> = (0..loans.len())
					.filter(|&lid| loans[lid].place.local == place.local && has_deref(&loans[lid].place))
					.collect();
				for lid in gone {
					next.remove(lid);
					cur_loans.iter_mut().for_each(|held| held.remove(lid));
				}
				cur_loans[dst] = next;
				cur_params[dst] = next_params;
			} else {
				// Writing a reference through `*dst = rhs` also propagates `next` loans
				// into any outer local whose `&uniq` loan is held by `dst`.
				if has_deref(place) {
					let dst_targets: Vec<usize> = cur_loans[dst]
						.iter()
						.filter_map(|lid| {
							let loan = &loans[lid];
							if loan.kind != BorrowKind::Shared && !has_deref(&loan.place) {
								let t = loan.place.local.0 as usize;
								if t < n_locals && ty_info.may_contain_ref(hir_cre, deps, body.locals[t].ty) {
									return Some(t);
								}
							}
							None
						})
						.collect();
					for t in dst_targets {
						cur_loans[t].union_with(&next);
						cur_params[t] |= next_params;
					}
				}
				cur_loans[dst].union_with(&next);
				cur_params[dst] |= next_params;
			}
		}
		StatementKind::CheckIndex { .. } | StatementKind::Drop { .. } | StatementKind::Nop => {}
	}
}

#[allow(clippy::too_many_arguments)]
fn transfer_loans_term(
	cur_loans: &mut [BitSet],
	cur_act: &mut BitSet,
	cur_params: &mut [u64],
	term: &TerminatorKind,
	loans: &[Loan],
	hir_cre: &hir::Krate,
	deps: &hir::Deps,
	body: &Body,
	ty_info: &TypeInfo,
) {
	if let TerminatorKind::Call {
		args,
		dest,
		ret_lifetime,
		..
	} = term
	{
		let mut all_arg_loans = BitSet::default();
		let mut arg_loans = BitSet::default();
		let mut arg_params = 0u64;
		for (i, arg) in args.iter().enumerate() {
			if let Operand::Copy(p) | Operand::Move(p) = arg {
				let src = p.local.0 as usize;
				if src < cur_loans.len() {
					// Activate any two-phase loans passed into the call!
					cur_act.union_with(&cur_loans[src]);
					all_arg_loans.union_with(&cur_loans[src]);
					let included = match *ret_lifetime {
						hir::Lifetime::ParamSet(mask) => i < 64 && (mask & (1u64 << i)) != 0,
						hir::Lifetime::Static => false,
						hir::Lifetime::Elided | hir::Lifetime::Region(_) | hir::Lifetime::Held => true,
					};
					if included {
						let mut held = cur_loans[src].clone();
						if *ret_lifetime == hir::Lifetime::Held && body.locals[src].is_temp {
							for lid in loans_made_for(body, p.local, loans) {
								held.remove(lid);
							}
						}
						arg_loans.union_with(&held);
						arg_params |= cur_params[src];
					}
				}
			}
		}
		// If a call receives a `&uniq` borrow of a local `P` whose type may hold references
		// (e.g. `p: &i32`), the callee could store any other passed-in reference into `*P`.
		let mut_targets: Vec<(usize, usize)> = all_arg_loans
			.iter()
			.filter_map(|lid| {
				let loan = &loans[lid];
				if loan.kind != BorrowKind::Shared && !has_deref(&loan.place) {
					let t = loan.place.local.0 as usize;
					if t < cur_loans.len() && ty_info.may_contain_ref(hir_cre, deps, body.locals[t].ty) {
						return Some((lid, t));
					}
				}
				None
			})
			.collect();
		for (mut_lid, target) in mut_targets {
			for other_lid in all_arg_loans.iter() {
				if other_lid != mut_lid {
					cur_loans[target].insert(other_lid);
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
						cur_params[dst] = arg_params;
					} else {
						cur_loans[dst].union_with(&arg_loans);
						cur_params[dst] |= arg_params;
					}
				} else if d.is_local() {
					cur_loans[dst].clear();
					cur_params[dst] = 0;
				}
			}
		}
	}
}

fn format_param_mask(body: &Body, mask: u64, sin: &StrInterner) -> String {
	let mut names = Vec::new();
	for (i, loc) in body
		.locals
		.iter()
		.enumerate()
		.take((body.param_count as usize).min(64))
	{
		if (mask & (1u64 << i)) != 0 {
			let n = loc.name.map(|s| sin.str(s)).unwrap_or("self");
			names.push(n);
		}
	}
	if names.len() == 1 {
		format!("@{}", names[0])
	} else {
		format!("@({})", names.join(", "))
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
			// Reserved (not yet activated) two-phase unique borrow behaves like a shared borrow.
			(BorrowKind::UniqueTwoPhase, BorrowKind::Shared) => activated.contains(lid),
			(BorrowKind::Shared, BorrowKind::UniqueTwoPhase) => false,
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
fn check_read(
	loans: &[Loan],
	active: &BitSet,
	activated: &BitSet,
	place: &Place,
	span: Span,
	body: &Body,
	sin: &StrInterner,
	clashed: &mut FxHashSet<usize>,
	sum: &mut Summary,
) {
	for lid in active.iter() {
		let existing = &loans[lid];
		let is_active_unique = match existing.kind {
			BorrowKind::Unique => true,
			BorrowKind::UniqueTwoPhase => activated.contains(lid),
			BorrowKind::Shared => false,
		};
		// The tests and the bindings of a `match` read one value; the first says it.
		if is_active_unique && places_conflict(&existing.place, place) {
			if !clashed.insert(lid) {
				return;
			}
			let lname = local_name(body, place.local, sin);
			sum.add(
				Message::error(
					CANNOT_USE_BORROWED.args(&["use", lname]),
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
	hir_cre: &hir::Krate,
	deps: &hir::Deps,
	body: &Body,
	sin: &StrInterner,
	sum: &mut Summary,
) {
	let is_raw_deref = has_deref(place) && place_derefs_raw_ptr(hir_cre, deps, body, place);
	for lid in active.iter() {
		let existing = &loans[lid];
		if is_raw_deref && !has_deref(&existing.place) {
			continue;
		}
		// Assigning to a reference leaves alone what it points at.
		let points_at = action == "assign to"
			&& existing.place.proj.len() > place.proj.len()
			&& existing.place.proj[place.proj.len()..].contains(&Projection::Deref);
		if !points_at && places_conflict(&existing.place, place) {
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

fn collect_rvalue_loans(
	rv: &Rvalue,
	created_loans: Option<(usize, usize)>,
	cur_loans: &[BitSet],
	n_locals: usize,
) -> BitSet {
	let mut out = BitSet::default();
	if let Some((lstart, lend)) = created_loans {
		for lid in lstart..lend {
			out.insert(lid);
		}
		if let Rvalue::Reborrow { place, .. } | Rvalue::Ref { place, .. } = rv
			&& (matches!(rv, Rvalue::Reborrow { .. }) || has_deref(place))
		{
			let src = place.local.0 as usize;
			if src < n_locals {
				out.union_with(&cur_loans[src]);
			}
		}
	} else {
		for_each_rvalue_operand(rv, |op| {
			if let Operand::Copy(p) | Operand::Move(p) = op {
				let src = p.local.0 as usize;
				if src < n_locals {
					out.union_with(&cur_loans[src]);
				}
			}
		});
	}
	out
}

/// Returns true if accessing `place` traverses a shared `&T` dereference (making any inner
/// `&uniq` reference frozen / non-mutable).
fn place_is_behind_shared_ref(
	hir_cre: &hir::Krate,
	deps: &hir::Deps,
	body: &Body,
	place: &Place,
) -> bool {
	let mut behind_shared = false;
	let tys = place_types(hir_cre, deps, body, place);
	for (pi, (proj, ty)) in place.proj.iter().zip(tys).enumerate() {
		if *proj != Projection::Deref {
			continue;
		}
		match krate_of(hir_cre, deps, ty.cid()).get(ty).kind {
			TypeKind::Ref { view, .. } if view.is_partial() => {
				let next_field_uniq = matches!(
					place.proj.get(pi + 1),
					Some(Projection::Field(idx)) if view.is_field_uniq(*idx)
				);
				behind_shared |= !next_field_uniq;
			}
			TypeKind::Ref { ism, .. } => behind_shared |= !ism,
			TypeKind::Ptr { .. } => behind_shared = false,
			_ => {}
		}
	}
	behind_shared
}

/// The loans of the borrow the temporary `local` was made for.
fn loans_made_for(body: &Body, local: LocalId, loans: &[Loan]) -> Vec<usize> {
	let made_here = |loan: &Loan| {
		let (bi, si) = loan.site;
		matches!(
			&body.blocks[bi].stmts[si].kind,
			StatementKind::Assign { place, .. } if place.is_local() && place.local == local
		)
	};
	let made = |(lid, loan): (usize, &Loan)| made_here(loan).then_some(lid);
	loans.iter().enumerate().filter_map(made).collect()
}

/// Whether a borrow of `place`, reached through a borrowed `self`, can live longer than that one:
/// it goes on through a shared reference or a raw pointer.
fn outlives_borrow(hir_cre: &hir::Krate, deps: &hir::Deps, body: &Body, place: &Place) -> bool {
	let tys = place_types(hir_cre, deps, body, place);
	let kind = |ty: hir::TypeId| krate_of(hir_cre, deps, ty.cid()).get(ty).kind;
	if place.proj.first() != Some(&Projection::Deref) {
		return true;
	}
	let mut steps = place.proj.iter().zip(tys).skip(1);
	steps.any(|(proj, ty)| {
		*proj == Projection::Deref
			&& matches!(
				kind(ty),
				TypeKind::Ref { ism: false, .. } | TypeKind::Ptr { .. }
			)
	})
}

/// Returns true if `place` dereferences a raw pointer (`^T` or `^mut T`).
fn place_derefs_raw_ptr(
	hir_cre: &hir::Krate,
	deps: &hir::Deps,
	body: &Body,
	place: &Place,
) -> bool {
	let tys = place_types(hir_cre, deps, body, place);
	place.proj.iter().zip(tys).any(|(proj, ty)| {
		let kind = krate_of(hir_cre, deps, ty.cid()).get(ty).kind;
		*proj == Projection::Deref && matches!(kind, TypeKind::Ptr { .. })
	})
}

fn places_conflict(a: &Place, b: &Place) -> bool {
	if a.local != b.local {
		return false;
	}
	for (pa, pb) in a.proj.iter().zip(b.proj.iter()) {
		match (pa, pb) {
			(Projection::Field(fa), Projection::Field(fb)) if fa != fb => return false,
			(Projection::ConstIndex(a), Projection::ConstIndex(b)) if a != b => return false,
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
	body
		.locals
		.get(local.0 as usize)
		.and_then(|l| l.name)
		.map(|s| sin.str(s))
		.unwrap_or("<temporary>")
}

fn for_each_rvalue_operand(rv: &Rvalue, mut f: impl FnMut(&Operand)) {
	match rv {
		Rvalue::Use(op) | Rvalue::Unary { op, .. } | Rvalue::Cast { op, .. } => f(op),
		Rvalue::Binary { lhs, rhs, .. } => {
			f(lhs);
			f(rhs);
		}
		Rvalue::Aggregate { operands, .. } | Rvalue::Op { ops: operands, .. } => {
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
		| TerminatorKind::Return(_)
		| TerminatorKind::Trap
		| TerminatorKind::GpuDiscard
		| TerminatorKind::Unreachable => Vec::new(),
	}
}
