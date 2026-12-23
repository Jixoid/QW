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
		CANNOT_MOVE_OUT_OF_DROP, CANNOT_MOVE_OUT_OF_REF, LINEAR_VALUE_NOT_CONSUMED,
		REPEATED_VALUE_IS_NOT_COPY, USE_OF_MOVED_VALUE, VALUE_MOVED_HERE,
	},
};
use qwc_hir::{self as hir, TypeKind};
use qwc_mir::{
	BlockId, Body, Operand, Place, Projection, Rvalue, Statement, StatementKind, TerminatorKind,
};
use qwc_mir_gen::{TypeInfo, krate_of};
use qwc_string_interner::StrInterner;


#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum MoveState {
	Uninit,
	Init,
	/// Specific direct fields (bit `i` = field `i`) have been moved (or maybe-moved).
	PartialMoved(u64, Span),
	Moved(Span),
	MaybeMoved(Span),
}

impl MoveState {
	fn join(self, other: Self) -> Self {
		use MoveState::*;
		match (self, other) {
			(Uninit, x) | (x, Uninit) => x,
			(Init, Init) => Init,
			(Moved(s), Moved(_)) => Moved(s),
			(Init, Moved(s)) | (Moved(s), Init) => MaybeMoved(s),
			(MaybeMoved(s), _) | (_, MaybeMoved(s)) => MaybeMoved(s),
			(PartialMoved(m1, s), PartialMoved(m2, _)) => PartialMoved(m1 | m2, s),
			(PartialMoved(m, s), Init) | (Init, PartialMoved(m, s)) => PartialMoved(m, s),
			(PartialMoved(_, s), Moved(_)) | (Moved(s), PartialMoved(_, _)) => MaybeMoved(s),
		}
	}

	fn moved_span_for(self, place: &Place) -> Option<Span> {
		match self {
			MoveState::Moved(s) | MoveState::MaybeMoved(s) => Some(s),
			MoveState::PartialMoved(mask, s) => match place.proj.first() {
				Some(Projection::Field(f)) if *f < 64 => {
					if (mask & (1u64 << f)) != 0 {
						Some(s)
					} else {
						None
					}
				}
				_ => Some(s),
			},
			_ => None,
		}
	}

	fn apply_move(self, place: &Place, span: Span) -> Self {
		match place.proj.first() {
			Some(Projection::Field(f)) if *f < 64 => match self {
				MoveState::PartialMoved(mask, prev) => MoveState::PartialMoved(mask | (1u64 << f), prev),
				MoveState::Moved(s) => MoveState::Moved(s),
				MoveState::MaybeMoved(s) => MoveState::MaybeMoved(s),
				_ => MoveState::PartialMoved(1u64 << f, span),
			},
			_ => MoveState::Moved(span),
		}
	}

	fn is_live_or_maybe(self) -> bool {
		matches!(
			self,
			MoveState::Init | MoveState::MaybeMoved(_) | MoveState::PartialMoved(..)
		)
	}
}


pub fn check_and_elaborate_body(
	hir_cre: &hir::Krate,
	deps: &hir::Deps,
	body: &mut Body,
	ty_info: &TypeInfo,
	sin: &StrInterner,
	sum: &mut Summary,
) {
	let n_blocks = body.blocks.len();
	let n_locals = body.locals.len();
	if n_blocks == 0 || n_locals == 0 {
		return;
	}

	// 1. Forward dataflow fixed-point over reachable blocks.
	let mut entry_states: Vec<Option<Vec<MoveState>>> = vec![None; n_blocks];
	let mut init_entry = vec![MoveState::Uninit; n_locals];
	for state in init_entry.iter_mut().take(body.param_count as usize) {
		*state = MoveState::Init;
	}
	entry_states[0] = Some(init_entry);

	let mut worklist = VecDeque::new();
	worklist.push_back(BlockId(0));

	while let Some(bb_id) = worklist.pop_front() {
		let Some(mut state) = entry_states[bb_id.0 as usize].clone() else {
			continue;
		};

		let bb = &body.blocks[bb_id.0 as usize];
		for stmt in &bb.stmts {
			transfer_stmt(&mut state, stmt, body);
		}
		transfer_term(&mut state, &bb.term.kind, bb.term.span, body);

		for succ in successors(&bb.term.kind) {
			let idx = succ.0 as usize;
			let changed = match &mut entry_states[idx] {
				None => {
					entry_states[idx] = Some(state.clone());
					true
				}
				Some(existing) => {
					let mut any = false;
					for (a, &b) in existing.iter_mut().zip(state.iter()) {
						let joined = a.join(b);
						if joined != *a {
							*a = joined;
							any = true;
						}
					}
					any
				}
			};
			if changed {
				worklist.push_back(succ);
			}
		}
	}

	// 2. Diagnostic check + Drop elaboration pass.
	for bb_idx in 0..n_blocks {
		let Some(mut state) = entry_states[bb_idx].clone() else {
			continue;
		};

		let old_stmts = std::mem::take(&mut body.blocks[bb_idx].stmts);
		let mut new_stmts = Vec::with_capacity(old_stmts.len());

		for stmt in old_stmts {
			let span = stmt.span;
			match &stmt.kind {
				StatementKind::StorageLive(l) => {
					state[l.0 as usize] = MoveState::Uninit;
					new_stmts.push(stmt);
				}

				StatementKind::StorageDead(l) => {
					let loc = &body.locals[l.0 as usize];
					let st = state[l.0 as usize];
					let is_drop_self = (body.is_drop_fn || body.discharges_linear_self) && l.0 == 0;

					if !is_drop_self && st.is_live_or_maybe() {
						if ty_info.is_linear(hir_cre, deps, loc.ty) {
							let lname = loc
								.name
								.map(|s| sin.str(s))
								.unwrap_or("<temporary>");
							sum.add(Message::error(
								LINEAR_VALUE_NOT_CONSUMED.args(&[lname]),
								Label::new_pos(loc.span),
							));
						} else if ty_info.needs_drop(hir_cre, deps, loc.ty) {
							new_stmts.push(Statement {
								kind: StatementKind::Drop {
									place: Place::from_local(*l),
									conditional: matches!(st, MoveState::MaybeMoved(_)),
								},
								span,
							});
						}
					}

					state[l.0 as usize] = MoveState::Uninit;
					new_stmts.push(stmt);
				}

				StatementKind::Assign { place, rvalue } => {
					check_rvalue(
						&mut state, rvalue, span, hir_cre, deps, body, ty_info, sin, sum,
					);
					check_assign_lhs(
						&mut state, place, span, hir_cre, deps, body, ty_info, sin, sum, &mut new_stmts,
					);
					new_stmts.push(stmt);
				}

				StatementKind::Drop { .. } | StatementKind::Nop => {
					new_stmts.push(stmt);
				}
			}
		}

		// Check terminator operands.
		let term = &body.blocks[bb_idx].term;
		let tspan = term.span;
		match &term.kind {
			TerminatorKind::Switch { discr, .. } => {
				check_operand(
					&mut state, discr, tspan, hir_cre, deps, body, ty_info, sin, sum,
				);
			}
			TerminatorKind::Call {
				callee, args, dest, ..
			} => {
				check_operand(
					&mut state, callee, tspan, hir_cre, deps, body, ty_info, sin, sum,
				);
				for arg in args {
					check_operand(
						&mut state, arg, tspan, hir_cre, deps, body, ty_info, sin, sum,
					);
				}
				if let Some(d) = dest {
					check_assign_lhs(
						&mut state, d, tspan, hir_cre, deps, body, ty_info, sin, sum, &mut new_stmts,
					);
				}
			}
			TerminatorKind::Goto(_)
			| TerminatorKind::Return(_)
			| TerminatorKind::Trap
			| TerminatorKind::GpuDiscard
			| TerminatorKind::Unreachable => {}
		}

		body.blocks[bb_idx].stmts = new_stmts;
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

fn has_deref(place: &Place) -> bool {
	place.proj.iter().any(|p| matches!(p, Projection::Deref))
}

fn transfer_operand(state: &mut [MoveState], op: &Operand, span: Span, body: &Body) {
	if let Operand::Move(place) = op
		&& !has_deref(place)
		&& (place.local.0 as usize) < body.locals.len()
	{
		let idx = place.local.0 as usize;
		state[idx] = state[idx].apply_move(place, span);
	}
}

fn transfer_rvalue(state: &mut [MoveState], rv: &Rvalue, span: Span, body: &Body) {
	match rv {
		Rvalue::Use(op) | Rvalue::Unary { op, .. } | Rvalue::Cast { op, .. } => {
			transfer_operand(state, op, span, body);
		}
		Rvalue::Binary { lhs, rhs, .. } => {
			transfer_operand(state, lhs, span, body);
			transfer_operand(state, rhs, span, body);
		}
		Rvalue::Aggregate { operands, .. } | Rvalue::Op { ops: operands, .. } => {
			for op in operands {
				transfer_operand(state, op, span, body);
			}
		}
		Rvalue::Ref { .. } | Rvalue::Reborrow { .. } => {}
	}
}

fn transfer_stmt(state: &mut [MoveState], stmt: &Statement, body: &Body) {
	match &stmt.kind {
		StatementKind::StorageLive(l) | StatementKind::StorageDead(l) => {
			state[l.0 as usize] = MoveState::Uninit;
		}
		StatementKind::Assign { place, rvalue } => {
			transfer_rvalue(state, rvalue, stmt.span, body);
			if place.is_local() {
				state[place.local.0 as usize] = MoveState::Init;
			}
		}
		StatementKind::Drop { .. } | StatementKind::Nop => {}
	}
}

fn transfer_term(state: &mut [MoveState], term: &TerminatorKind, span: Span, body: &Body) {
	match term {
		TerminatorKind::Switch { discr, .. } => transfer_operand(state, discr, span, body),
		TerminatorKind::Call {
			callee, args, dest, ..
		} => {
			transfer_operand(state, callee, span, body);
			for arg in args {
				transfer_operand(state, arg, span, body);
			}
			if let Some(d) = dest
				&& d.is_local()
			{
				state[d.local.0 as usize] = MoveState::Init;
			}
		}
		TerminatorKind::Goto(_)
		| TerminatorKind::Return(_)
		| TerminatorKind::Trap
		| TerminatorKind::GpuDiscard
		| TerminatorKind::Unreachable => {}
	}
}

fn check_place_live(
	state: &[MoveState],
	place: &Place,
	span: Span,
	body: &Body,
	sin: &StrInterner,
	sum: &mut Summary,
) {
	let idx = place.local.0 as usize;
	if idx >= body.locals.len() {
		return;
	}
	if let Some(moved_at) = state[idx].moved_span_for(place) {
		let loc = &body.locals[idx];
		let lname = loc.name.map(|s| sin.str(s)).unwrap_or("<temporary>");
		let mut msg = Message::error(USE_OF_MOVED_VALUE.args(&[lname]), Label::new_pos(span));
		if !moved_at.is_builtin() {
			msg = msg + Label::new(moved_at, VALUE_MOVED_HERE);
		}
		sum.add(msg);
	}
}

fn place_derefs_safe_ref(
	hir_cre: &hir::Krate,
	deps: &hir::Deps,
	body: &Body,
	place: &Place,
) -> bool {
	let Some(loc) = body.locals.get(place.local.0 as usize) else {
		return false;
	};
	let mut cur_ty = loc.ty;
	let mut behind_ref = false;
	for proj in &place.proj {
		let owner = krate_of(hir_cre, deps, cur_ty.cid());
		match (proj, owner.get(cur_ty).kind) {
			(Projection::Deref, TypeKind::Ref { kind, .. }) => {
				behind_ref = true;
				cur_ty = kind;
			}
			(Projection::Deref, TypeKind::Ptr { kind, .. }) => {
				// Raw pointer deref is unsafe; allow moving out of raw pointers.
				behind_ref = false;
				cur_ty = kind;
			}
			(Projection::Field(idx), TypeKind::Struct(fields) | TypeKind::ItemStruct { fields, .. }) => {
				let Some(fid) = owner.extra_get(fields).nth(*idx as usize) else {
					break;
				};
				let hir::Thing::NamedType(_, fty) = *krate_of(hir_cre, deps, fid.cid()).get(fid) else {
					break;
				};
				cur_ty = fty;
			}
			(Projection::Field(idx), TypeKind::Tuple(elems) | TypeKind::ItemTuple { fields: elems, .. }) => {
				let Some(ety) = owner.extra_get(elems).nth(*idx as usize) else {
					break;
				};
				cur_ty = ety;
			}
			(Projection::Index(_), TypeKind::Array(elem, _) | TypeKind::Slice(elem)) => {
				cur_ty = elem;
			}
			(Projection::VariantPayload(case), TypeKind::ItemVariant { cases, .. }) => {
				let Some(cid) = owner.extra_get(cases).nth(*case as usize) else {
					break;
				};
				let hir::Thing::NamedType(_, cty) = *krate_of(hir_cre, deps, cid.cid()).get(cid) else {
					break;
				};
				cur_ty = cty;
			}
			_ => break,
		}
	}
	behind_ref
}

fn place_moves_out_of_drop(
	hir_cre: &hir::Krate,
	deps: &hir::Deps,
	body: &Body,
	ty_info: &TypeInfo,
	place: &Place,
) -> bool {
	if place.proj.is_empty() || (body.is_drop_fn && place.local.0 == 0) {
		return false;
	}
	let Some(loc) = body.locals.get(place.local.0 as usize) else {
		return false;
	};
	let mut cur_ty = loc.ty;
	for proj in &place.proj {
		if ty_info.has_direct_drop(hir_cre, deps, cur_ty) {
			return true;
		}
		let owner = krate_of(hir_cre, deps, cur_ty.cid());
		match (proj, owner.get(cur_ty).kind) {
			(Projection::Field(idx), TypeKind::Struct(fields) | TypeKind::ItemStruct { fields, .. }) => {
				let Some(fid) = owner.extra_get(fields).nth(*idx as usize) else {
					break;
				};
				let hir::Thing::NamedType(_, fty) = *krate_of(hir_cre, deps, fid.cid()).get(fid) else {
					break;
				};
				cur_ty = fty;
			}
			(Projection::Field(idx), TypeKind::Tuple(elems) | TypeKind::ItemTuple { fields: elems, .. }) => {
				let Some(ety) = owner.extra_get(elems).nth(*idx as usize) else {
					break;
				};
				cur_ty = ety;
			}
			(Projection::Index(_), TypeKind::Array(elem, _) | TypeKind::Slice(elem)) => {
				cur_ty = elem;
			}
			_ => break,
		}
	}
	false
}

#[allow(clippy::too_many_arguments)]
fn check_operand(
	state: &mut [MoveState],
	op: &Operand,
	span: Span,
	hir_cre: &hir::Krate,
	deps: &hir::Deps,
	body: &Body,
	ty_info: &TypeInfo,
	sin: &StrInterner,
	sum: &mut Summary,
) {
	match op {
		Operand::Copy(place) => {
			check_place_live(state, place, span, body, sin, sum);
		}
		Operand::Move(place) => {
			check_place_live(state, place, span, body, sin, sum);
			if has_deref(place) {
				if place_derefs_safe_ref(hir_cre, deps, body, place) {
					let lname = body
						.locals
						.get(place.local.0 as usize)
						.and_then(|l| l.name)
						.map(|s| sin.str(s))
						.unwrap_or("<temporary>");
					sum.add(Message::error(
						CANNOT_MOVE_OUT_OF_REF.args(&[lname]),
						Label::new_pos(span),
					));
				}
			} else if (place.local.0 as usize) < body.locals.len() {
				if place_moves_out_of_drop(hir_cre, deps, body, ty_info, place) {
					let lname = body.locals[place.local.0 as usize]
						.name
						.map(|s| sin.str(s))
						.unwrap_or("<temporary>");
					sum.add(Message::error(
						CANNOT_MOVE_OUT_OF_DROP.args(&[lname]),
						Label::new_pos(span),
					));
				}
				let idx = place.local.0 as usize;
				state[idx] = state[idx].apply_move(place, span);
			}
		}
		Operand::Const(_) => {}
	}
}

#[allow(clippy::too_many_arguments)]
fn check_rvalue(
	state: &mut [MoveState],
	rv: &Rvalue,
	span: Span,
	hir_cre: &hir::Krate,
	deps: &hir::Deps,
	body: &Body,
	ty_info: &TypeInfo,
	sin: &StrInterner,
	sum: &mut Summary,
) {
	match rv {
		Rvalue::Use(op) | Rvalue::Unary { op, .. } | Rvalue::Cast { op, .. } => {
			check_operand(state, op, span, hir_cre, deps, body, ty_info, sin, sum);
		}
		Rvalue::Binary { lhs, rhs, .. } => {
			check_operand(state, lhs, span, hir_cre, deps, body, ty_info, sin, sum);
			check_operand(state, rhs, span, hir_cre, deps, body, ty_info, sin, sum);
		}
		Rvalue::Aggregate { operands, .. } | Rvalue::Op { ops: operands, .. } => {
			for op in operands {
				check_operand(state, op, span, hir_cre, deps, body, ty_info, sin, sum);
			}
			if let Rvalue::Op { expr, ops } = rv
				&& let hir::ExprKind::Repeat { items, count } = hir_cre.get(*expr).kind
				&& hir_cre.get(count).kind != hir::ExprKind::Const(hir::Const::U64(1))
			{
				for (op, item) in ops.iter().zip(hir_cre.extra_get(items)) {
					if matches!(op, Operand::Move(_)) {
						sum.add(Message::error(
							REPEATED_VALUE_IS_NOT_COPY,
							Label::new_pos(hir_cre.get(item).pos),
						));
					}
				}
			}
		}
		Rvalue::Ref { place, .. } | Rvalue::Reborrow { place, .. } => {
			check_place_live(state, place, span, body, sin, sum);
		}
	}
}

#[allow(clippy::too_many_arguments)]
fn check_assign_lhs(
	state: &mut [MoveState],
	place: &Place,
	span: Span,
	hir_cre: &hir::Krate,
	deps: &hir::Deps,
	body: &Body,
	ty_info: &TypeInfo,
	sin: &StrInterner,
	sum: &mut Summary,
	out_stmts: &mut Vec<Statement>,
) {
	let idx = place.local.0 as usize;
	if idx >= body.locals.len() {
		return;
	}
	if place.is_local() {
		let loc = &body.locals[idx];
		let st = state[idx];
		// Overwriting an initialized local drops or rejects an unconsumed linear value.
		if st.is_live_or_maybe() {
			if ty_info.is_linear(hir_cre, deps, loc.ty) {
				let lname = loc.name.map(|s| sin.str(s)).unwrap_or("<temporary>");
				sum.add(Message::error(
					LINEAR_VALUE_NOT_CONSUMED.args(&[lname]),
					Label::new_pos(span),
				));
			} else if ty_info.needs_drop(hir_cre, deps, loc.ty) {
				out_stmts.push(Statement {
					kind: StatementKind::Drop {
						place: Place::from_local(place.local),
						conditional: matches!(st, MoveState::MaybeMoved(_)),
					},
					span,
				});
			}
		}
		state[idx] = MoveState::Init;
	} else {
		check_place_live(state, place, span, body, sin, sum);
	}
}
