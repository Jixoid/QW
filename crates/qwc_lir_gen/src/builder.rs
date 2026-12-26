// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir::{self as lir, PushOkApi, TypeId, Value};
use qwc_target::DialectOption;

use crate::Ctx;


#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockHandle(pub usize);


#[derive(Debug, Clone)]
pub enum RawTerminator {
	Jump(BlockHandle),
	Branch {
		cond: lir::Value,
		then_bb: BlockHandle,
		else_bb: BlockHandle,
	},
	Return(Option<lir::Value>),
	Unreachable,
	Trap,
}


#[derive(Debug, Clone, Copy)]
pub enum RawMerge {
	Selection {
		merge_bb: BlockHandle,
	},
	Loop {
		merge_bb: BlockHandle,
		continue_bb: BlockHandle,
	},
}


#[derive(Debug, Clone)]
pub struct BasicBlockData {
	pub insts: Vec<lir::Inst>,
	pub pre_insts: Vec<lir::Inst>,
	pub term: Option<RawTerminator>,
	pub merge: Option<RawMerge>,
}


pub struct FunBuilder {
	pub dialect: DialectOption,
	pub blocks: Vec<BasicBlockData>,
	pub current_bb: BlockHandle,
	/// What each SSA value is made by.
	defs: Vec<lir::Expr>,
}


impl FunBuilder {
	pub fn new(ctx: &Ctx) -> Self {
		let entry = BasicBlockData {
			insts: vec![],
			pre_insts: vec![],
			term: None,
			merge: None,
		};
		Self {
			dialect: ctx.dialect,
			blocks: vec![entry],
			current_bb: BlockHandle(0),
			defs: vec![],
		}
	}

	pub fn create_block(&mut self) -> BlockHandle {
		let idx = self.blocks.len();
		self.blocks.push(BasicBlockData {
			insts: vec![],
			pre_insts: vec![],
			term: None,
			merge: None,
		});
		BlockHandle(idx)
	}

	pub fn set_merge(&mut self, merge: RawMerge) {
		let block = &mut self.blocks[self.current_bb.0];
		debug_assert!(block.merge.is_none(), "block already heads a construct");
		block.merge = Some(merge);
	}

	pub fn switch_to(&mut self, bb: BlockHandle) {
		self.current_bb = bb;
	}


	pub fn emit(&mut self, expr: lir::Expr) -> Option<lir::SSA> {
		if self.is_current_terminated() {
			panic!("already finished");
			//return None;
		}

		let ret = expr.have_result().then(|| self.define(expr));

		self.blocks[self.current_bb.0].insts.push(lir::Inst {
			kind: expr,
			dest: ret,
		});
		ret
	}


	fn define(&mut self, expr: lir::Expr) -> lir::SSA {
		self.defs.push(expr);
		lir::SSA::new(self.defs.len() as u32 - 1)
	}

	pub fn def(&self, ssa: lir::SSA) -> &lir::Expr {
		&self.defs[ssa.get() as usize]
	}

	pub fn is_current_terminated(&self) -> bool {
		self.blocks[self.current_bb.0].term.is_some()
	}

	pub fn terminate(&mut self, term: RawTerminator) {
		if !self.is_current_terminated() {
			self.blocks[self.current_bb.0].term = Some(term);
		} else {
			panic!("already terminated")
		}
	}


	pub fn finish(self, cre: &mut lir::Krate) -> (lir::BlokId, lir::BlokRng) {
		let count = self.blocks.len();
		let mut order = crate::body::reverse_post_order(count, |at| match self.blocks[at].term {
			Some(RawTerminator::Jump(to)) => vec![to.0],
			Some(RawTerminator::Branch {
				then_bb, else_bb, ..
			}) => vec![else_bb.0, then_bb.0],
			_ => vec![],
		});

		let mut block_ids: Vec<lir::BlokId> = Vec::with_capacity(count);
		for _ in 0..count {
			let id = lir::Block {
				insts: lir::Rng::empty(),
				term: lir::Terminator::Unreachable,
				merge: None,
			}
			.push(cre);
			block_ids.push(id);
		}

		for (i, block_data) in self.blocks.into_iter().enumerate() {
			let mut inst_ids = Vec::with_capacity(block_data.pre_insts.len() + block_data.insts.len());
			for inst in block_data.pre_insts.into_iter().chain(block_data.insts) {
				inst_ids.push(inst.push(cre));
			}
			let insts = if inst_ids.is_empty() {
				lir::Rng::empty()
			} else {
				cre.extra(&inst_ids)
			};

			let term = match block_data.term {
				Some(RawTerminator::Jump(target)) => lir::Terminator::Jump(block_ids[target.0]),
				Some(RawTerminator::Branch {
					cond,
					then_bb,
					else_bb,
				}) => lir::Terminator::Branch {
					cond,
					then_bb: block_ids[then_bb.0],
					else_bb: block_ids[else_bb.0],
				},
				Some(RawTerminator::Return(val)) => lir::Terminator::Return(val),
				Some(RawTerminator::Unreachable) => lir::Terminator::Unreachable,
				Some(RawTerminator::Trap) => lir::Terminator::Trap,
				None => panic!("a block without an end"),
			};

			let merge = block_data.merge.map(|merge| match merge {
				RawMerge::Selection { merge_bb } => lir::Merge::Selection {
					merge_bb: block_ids[merge_bb.0],
				},
				RawMerge::Loop {
					merge_bb,
					continue_bb,
				} => lir::Merge::Loop {
					merge_bb: block_ids[merge_bb.0],
					continue_bb: block_ids[continue_bb.0],
				},
			});

			*cre.get_mut(block_ids[i]) = lir::Block { insts, term, merge };
		}

		let mut placed = vec![false; count];
		for &at in &order {
			placed[at] = true;
		}
		order.extend((0..count).filter(|&at| !placed[at]));
		let in_order: Vec<_> = order.into_iter().map(|at| block_ids[at]).collect();
		let blocks = cre.extra(&in_order);

		let entry = block_ids[0];
		(entry, blocks)
	}
}

impl FunBuilder {
	pub fn build_alloca(&mut self, kind: TypeId) -> Value {
		if self.dialect.contains(DialectOption::DENY_STACK) {
			panic!("dialect setted: DENY_STACK")
		}

		let dest = self.define(lir::Expr::StackAlloca { kind });
		self.blocks[0].pre_insts.push(lir::Inst {
			kind: lir::Expr::StackAlloca { kind },
			dest: Some(dest),
		});
		dest.into()
	}

	pub fn build_store(&mut self, target: Value, kind: TypeId, value: Value) {
		self.build_store_as(target, kind, value, false);
	}

	pub fn build_store_as(&mut self, target: Value, kind: TypeId, value: Value, volatile: bool) {
		if self.dialect.contains(DialectOption::DENY_HEAP) {
			panic!("dialect setted: DENY_HEAP")
		}

		self.emit(lir::Expr::HeapStore {
			target,
			kind,
			value,
			volatile,
		});
	}

	pub fn build_load(&mut self, target: Value, kind: TypeId) -> Value {
		self.build_load_as(target, kind, false)
	}

	pub fn build_load_as(&mut self, target: Value, kind: TypeId, volatile: bool) -> Value {
		if self.dialect.contains(DialectOption::DENY_HEAP) {
			panic!("dialect setted: DENY_HEAP")
		}

		self
			.emit(lir::Expr::HeapLoad {
				target,
				kind,
				volatile,
			})
			.unwrap()
			.into()
	}
}
