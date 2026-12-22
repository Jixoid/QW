// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_hir as hir;
use qwc_lir::{self as mir, PushOkApi, SSA, TypeId, Value};
use qwc_target::DialectOption;
use rustc_hash::FxHashMap;

use crate::Ctx;


#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockHandle(pub usize);


#[derive(Debug, Clone)]
pub enum RawTerminator {
	Jump(BlockHandle),
	Branch {
		cond: mir::Value,
		then_bb: BlockHandle,
		else_bb: BlockHandle,
	},
	Return(Option<mir::Value>),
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
	pub insts: Vec<mir::Inst>,
	pub pre_insts: Vec<mir::Inst>,
	pub term: Option<RawTerminator>,
	pub merge: Option<RawMerge>,
}


#[derive(Debug, Clone)]
pub struct LoopTargets {
	pub continue_bb: BlockHandle,
	pub exit_bb: BlockHandle,
	pub result_slot: Option<SSA>,
	pub result_ty: mir::TypeId,
}


#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LocalBinding {
	Value(mir::Value),
	StackSlot(mir::Value),
}


pub struct FunBuilder {
	pub dialect: DialectOption,
	pub blocks: Vec<BasicBlockData>,
	pub current_bb: BlockHandle,
	next_ssa: u32,
	loops: FxHashMap<hir::LoopId, LoopTargets>,
	pub local_bindings: FxHashMap<u32, LocalBinding>,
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
			next_ssa: 0,
			loops: FxHashMap::default(),
			local_bindings: FxHashMap::default(),
		}
	}

	/// Whether a local of this type is kept as an SSA value instead of a stack slot
	pub fn binds_as_value(&self, ctx: &Ctx, ty: TypeId) -> bool {
		self
			.dialect
			.contains(DialectOption::SPECIFIED_ADDRESS_SPACES)
			&& matches!(ctx.cre.get(ty).kind, mir::TypeKind::Ptr { .. })
	}

	pub fn set_local_value(&mut self, local: u32, val: mir::Value) {
		self.local_bindings.insert(local, LocalBinding::Value(val));
	}

	pub fn set_local_slot(&mut self, local: u32, slot: mir::Value) {
		self
			.local_bindings
			.insert(local, LocalBinding::StackSlot(slot));
	}

	pub fn get_local(&self, local: u32) -> Option<LocalBinding> {
		self.local_bindings.get(&local).copied()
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


	pub fn emit(&mut self, expr: mir::Expr) -> Option<mir::SSA> {
		if self.is_current_terminated() {
			panic!("already finished");
			//return None;
		}

		let ret = if expr.have_result() {
			let dest = mir::SSA::new(self.next_ssa);
			self.next_ssa += 1;
			Some(dest)
		} else {
			None
		};

		self.blocks[self.current_bb.0].insts.push(mir::Inst {
			kind: expr,
			dest: ret,
		});
		ret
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


	pub fn enter_loop(&mut self, id: hir::LoopId, targets: LoopTargets) {
		self.loops.insert(id, targets);
	}

	pub fn leave_loop(&mut self, id: hir::LoopId) {
		self.loops.remove(&id);
	}

	pub fn loop_targets(&self, id: hir::LoopId) -> &LoopTargets {
		self
			.loops
			.get(&id)
			.expect("HIR names a loop that does not enclose this `break`/`continue`")
	}


	pub fn finish(self, cre: &mut mir::Krate, is_ret_unit: bool) -> (mir::BlokId, mir::BlokRng) {
		let count = self.blocks.len();

		let mut block_ids: Vec<mir::BlokId> = Vec::with_capacity(count);
		for _ in 0..count {
			let id = mir::Block {
				insts: mir::Rng::empty(),
				term: mir::Terminator::Unreachable,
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
				mir::Rng::empty()
			} else {
				cre.extra(&inst_ids)
			};

			let term = match block_data.term {
				Some(RawTerminator::Jump(target)) => mir::Terminator::Jump(block_ids[target.0]),
				Some(RawTerminator::Branch {
					cond,
					then_bb,
					else_bb,
				}) => mir::Terminator::Branch {
					cond,
					then_bb: block_ids[then_bb.0],
					else_bb: block_ids[else_bb.0],
				},
				Some(RawTerminator::Return(val)) => mir::Terminator::Return(val),
				Some(RawTerminator::Unreachable) => mir::Terminator::Unreachable,
				Some(RawTerminator::Trap) => mir::Terminator::Trap,
				None => {
					if is_ret_unit {
						mir::Terminator::Return(None)
					} else {
						mir::Terminator::Unreachable
					}
				}
			};

			let merge = block_data.merge.map(|merge| match merge {
				RawMerge::Selection { merge_bb } => mir::Merge::Selection {
					merge_bb: block_ids[merge_bb.0],
				},
				RawMerge::Loop {
					merge_bb,
					continue_bb,
				} => mir::Merge::Loop {
					merge_bb: block_ids[merge_bb.0],
					continue_bb: block_ids[continue_bb.0],
				},
			});

			*cre.get_mut(block_ids[i]) = mir::Block { insts, term, merge };
		}

		let blocks = if block_ids.is_empty() {
			mir::Rng::empty()
		} else {
			cre.extra(&block_ids)
		};

		let entry = block_ids[0];
		(entry, blocks)
	}
}

impl FunBuilder {
	pub fn build_alloca(&mut self, kind: TypeId) -> Value {
		if self.dialect.contains(DialectOption::DENY_STACK) {
			panic!("dialect setted: DENY_STACK")
		}

		let dest = mir::SSA::new(self.next_ssa);
		self.next_ssa += 1;
		self.blocks[0].pre_insts.push(mir::Inst {
			kind: mir::Expr::StackAlloca { kind },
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

		self.emit(mir::Expr::HeapStore {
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
			.emit(mir::Expr::HeapLoad {
				target,
				kind,
				volatile,
			})
			.unwrap()
			.into()
	}
}


pub trait ExprEmit {
	fn emit(self, bbld: &mut FunBuilder) -> Option<mir::SSA>;
}

impl ExprEmit for mir::Expr {
	fn emit(self, bbld: &mut FunBuilder) -> Option<qwc_lir::SSA> {
		bbld.emit(self)
	}
}


impl RawTerminator {
	pub fn terminate(self, bbld: &mut FunBuilder) {
		bbld.terminate(self);
	}
}
