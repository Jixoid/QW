// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::Span;
use qwc_ops::IntConditionOp;

use crate::{
	BasicBlock, BinaryOp, BlockId, Body, Const, Constant, LocalDecl, LocalId, MergeInfo, Operand,
	Place, Rvalue, Statement, StatementKind, Terminator, TerminatorKind, Types,
};


impl Body {
	/// Rewrites the jumps that leave more than one loop. A shader may only leave the innermost one,
	/// so such a jump notes where it goes and each loop on the way passes it on.
	pub fn split_far_jumps(&mut self) {
		let jumps = std::mem::take(&mut self.far_jumps);
		if jumps.is_empty() {
			return;
		}
		let span = self.span;
		let under_way = self.new_int(span);
		let start = &mut self.blocks[0].stmts;
		start.insert(0, note(under_way, 0, span));

		let mut targets: Vec<BlockId> = vec![];
		// The jumps, as numbers, that each exit passes on, where to, and whether that is the target.
		let mut passing: Vec<(BlockId, u32, BlockId, bool)> = vec![];
		for jump in jumps {
			let index = targets.iter().position(|&to| to == jump.to);
			let index = index.unwrap_or_else(|| {
				targets.push(jump.to);
				targets.len() - 1
			});
			let number = index as u32 + 1;
			let from = &mut self.blocks[jump.from.0 as usize];
			from.stmts.push(note(under_way, number, from.term.span));
			from.term.kind = TerminatorKind::Goto(jump.through[0]);
			for (at, &exit) in jump.through.iter().enumerate() {
				let pass = match jump.through.get(at + 1) {
					Some(&next) => (exit, number, next, false),
					None => (exit, number, jump.to, true),
				};
				if !passing.contains(&pass) {
					passing.push(pass);
				}
			}
		}

		let mut exits: Vec<BlockId> = passing.iter().map(|it| it.0).collect();
		exits.sort();
		exits.dedup();
		for exit in exits {
			let rest = std::mem::replace(&mut self.blocks[exit.0 as usize], BasicBlock::new(span));
			let mut at = exit;
			for &(_, number, next, last) in passing.iter().filter(|it| it.0 == exit) {
				let is_it = self.new_temp(Types::BOOL, span);
				let (then_bb, else_bb) = (self.new_block(span), self.new_block(span));
				let compare = Rvalue::Binary {
					op: BinaryOp::IntCompare(IntConditionOp::Eq),
					lhs: Operand::Copy(Place::from_local(under_way)),
					rhs: int(number),
				};
				self.blocks[at.0 as usize] = BasicBlock {
					stmts: vec![assign(is_it, compare, span)],
					term: Terminator {
						kind: TerminatorKind::Switch {
							discr: Operand::Copy(Place::from_local(is_it)),
							then_bb,
							else_bb,
						},
						span,
					},
					merge: Some(MergeInfo::Selection { merge_bb: else_bb }),
				};
				let pass = &mut self.blocks[then_bb.0 as usize];
				if last {
					pass.stmts.push(note(under_way, 0, span));
				}
				pass.term.kind = TerminatorKind::Goto(next);
				at = else_bb;
			}
			self.blocks[at.0 as usize] = rest;
		}
	}

	fn new_block(&mut self, span: Span) -> BlockId {
		self.blocks.push(BasicBlock::new(span));
		BlockId(self.blocks.len() as u32 - 1)
	}

	fn new_temp(&mut self, ty: crate::TypeId, span: Span) -> LocalId {
		self.locals.push(LocalDecl {
			name: None,
			ty,
			ism: true,
			span,
			is_temp: true,
			global: None,
		});
		LocalId(self.locals.len() as u32 - 1)
	}

	fn new_int(&mut self, span: Span) -> LocalId {
		self.new_temp(Types::I32, span)
	}
}

fn int(val: u32) -> Operand {
	Operand::Const(Constant {
		ty: Types::I32,
		val: Const::Int {
			bits: 32,
			val: val.into(),
		},
	})
}

fn assign(local: LocalId, rvalue: Rvalue, span: Span) -> Statement {
	Statement {
		kind: StatementKind::Assign {
			place: Place::from_local(local),
			rvalue,
		},
		span,
	}
}

fn note(local: LocalId, number: u32, span: Span) -> Statement {
	assign(local, Rvalue::Use(int(number)), span)
}
