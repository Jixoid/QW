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
	/// The jumps, as indices of `FunBuilder::far_jumps`, that go through the end of this loop.
	pub passing: Vec<usize>,
}

/// Where a `break` or `continue` goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopJump {
	pub target: hir::LoopId,
	pub is_continue: bool,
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
	/// The loops around the current block, the innermost last.
	loops: Vec<(hir::LoopId, LoopTargets)>,
	/// The jumps that leave more than one loop, see `jump`.
	far_jumps: Vec<LoopJump>,
	/// Holds the number of the far jump under way, or 0.
	far_slot: Option<Value>,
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
			loops: Vec::new(),
			far_jumps: Vec::new(),
			far_slot: None,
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
		self.loops.push((id, targets));
	}

	/// Ends the innermost loop and goes to its exit.
	pub fn leave_loop(&mut self, int_ty: TypeId) {
		let (_, targets) = self.loops.pop().expect("a loop is open");
		self.switch_to(targets.exit_bb);
		for index in targets.passing {
			let slot = self.far_slot.expect("set by the jump");
			let number = Self::jump_number(index);
			let under_way = self.build_load(slot, int_ty);
			let cond = self
				.emit(mir::Expr::IntCondition {
					op: mir::IntConditionOp::Eq,
					flg2: mir::IntConditionFlg2::Signed,
					kind: int_ty,
					lhs: under_way,
					rhs: number,
				})
				.unwrap();
			let (then_bb, merge_bb) = (self.create_block(), self.create_block());
			self.set_merge(RawMerge::Selection { merge_bb });
			self.terminate(RawTerminator::Branch {
				cond: cond.into(),
				then_bb,
				else_bb: merge_bb,
			});
			self.switch_to(then_bb);
			self.pass_on(index, int_ty);
			self.switch_to(merge_bb);
		}
	}

	/// Ends the current block with a `break` or `continue`. A shader may only leave the innermost
	/// loop, so a jump further out notes where it goes and each loop on the way passes it on.
	pub fn jump(&mut self, jump: LoopJump, int_ty: TypeId) {
		let is_innermost = self.loops.last().is_some_and(|(id, _)| *id == jump.target);
		if is_innermost || self.dialect.contains(DialectOption::DENY_STACK) {
			let targets = self.loop_targets(jump.target);
			let bb = match jump.is_continue {
				true => targets.continue_bb,
				false => targets.exit_bb,
			};
			return self.terminate(RawTerminator::Jump(bb));
		}

		let slot = self.far_slot.unwrap_or_else(|| {
			let slot = self.build_alloca(int_ty);
			let none = mir::Expr::HeapStore {
				target: slot,
				kind: int_ty,
				value: mir::Const::int(32, 0).into(),
				volatile: false,
			};
			self.blocks[0].insts.insert(
				0,
				mir::Inst {
					kind: none,
					dest: None,
				},
			);
			slot
		});
		self.far_slot = Some(slot);
		let index = self.far_jumps.iter().position(|it| *it == jump);
		let index = index.unwrap_or_else(|| {
			self.far_jumps.push(jump);
			self.far_jumps.len() - 1
		});
		self.build_store(slot, int_ty, Self::jump_number(index));
		self.pass_on(index, int_ty);
	}

	fn jump_number(index: usize) -> Value {
		mir::Const::int(32, index as u128 + 1).into()
	}

	/// Takes a far jump one loop further, or to its target.
	fn pass_on(&mut self, index: usize, int_ty: TypeId) {
		let jump = self.far_jumps[index];
		let (id, targets) = self.loops.last_mut().expect("the target is open");
		if *id == jump.target {
			let slot = self.far_slot.expect("set by the jump");
			self.build_store(slot, int_ty, mir::Const::int(32, 0).into());
			return self.jump(jump, int_ty);
		}
		if !targets.passing.contains(&index) {
			targets.passing.push(index);
		}
		let exit_bb = targets.exit_bb;
		self.terminate(RawTerminator::Jump(exit_bb));
	}

	pub fn loop_targets(&self, id: hir::LoopId) -> &LoopTargets {
		self
			.loops
			.iter()
			.rfind(|(it, _)| *it == id)
			.map(|(_, targets)| targets)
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
