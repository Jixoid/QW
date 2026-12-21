// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::Span;
use qwc_hir as hir;
use qwc_mir::{
	BasicBlock, BlockId, Body, LocalDecl, LocalId, MergeInfo, Operand, Place, Rvalue, Statement,
	StatementKind, Terminator, TerminatorKind,
};
use qwc_string_interner::Sid;
use rustc_hash::FxHashMap;


#[derive(Debug, Clone)]
pub struct LoopTarget {
	pub continue_bb: BlockId,
	pub break_bb: BlockId,
	pub break_dest: Option<Place>,
	pub scope_depth: usize,
}


pub struct MirBuilder {
	item: hir::ItemId,
	name: Option<Sid>,
	param_count: u32,
	span: Span,
	is_drop_fn: bool,
	discharges_linear_self: bool,
	ret_lifetime: hir::Lifetime,
	return_locals: Vec<LocalId>,

	locals: Vec<LocalDecl>,
	blocks: Vec<BasicBlock>,
	cur_bb: BlockId,
	terminated: Vec<bool>,

	/// Stack of lexical scopes; each scope holds locals declared inside it.
	scopes: Vec<Vec<LocalId>>,
	/// Active loops mapped by HIR `LoopId`.
	loops: FxHashMap<hir::LoopId, LoopTarget>,
}

impl MirBuilder {
	#[allow(clippy::too_many_arguments)]
	pub fn new(
		item: hir::ItemId,
		name: Option<Sid>,
		param_count: u32,
		span: Span,
		is_drop_fn: bool,
		discharges_linear_self: bool,
		ret_lifetime: hir::Lifetime,
		locals: Vec<LocalDecl>,
	) -> Self {
		let entry = BasicBlock {
			stmts: Vec::new(),
			term: Terminator {
				kind: TerminatorKind::Unreachable,
				span,
			},
			merge: None,
		};
		let mut root_scope = Vec::new();
		for idx in 0..param_count {
			root_scope.push(LocalId(idx));
		}
		Self {
			item,
			name,
			param_count,
			span,
			is_drop_fn,
			discharges_linear_self,
			ret_lifetime,
			return_locals: Vec::new(),
			locals,
			blocks: vec![entry],
			cur_bb: BlockId(0),
			terminated: vec![false],
			scopes: vec![root_scope],
			loops: FxHashMap::default(),
		}
	}

	pub fn new_block(&mut self, span: Span) -> BlockId {
		let id = BlockId(self.blocks.len() as u32);
		self.blocks.push(BasicBlock {
			stmts: Vec::new(),
			term: Terminator {
				kind: TerminatorKind::Unreachable,
				span,
			},
			merge: None,
		});
		self.terminated.push(false);
		id
	}

	pub fn switch_to(&mut self, bb: BlockId) {
		self.cur_bb = bb;
	}

	pub fn is_terminated(&self) -> bool {
		self.terminated[self.cur_bb.0 as usize]
	}

	pub fn new_temp(&mut self, ty: hir::TypeId, span: Span) -> LocalId {
		let id = LocalId(self.locals.len() as u32);
		self.locals.push(LocalDecl {
			name: None,
			ty,
			ism: true,
			span,
			is_param: false,
			is_temp: true,
			global: None,
		});
		self.push_stmt(StatementKind::StorageLive(id), span);
		id
	}

	/// Creates a synthetic local aliasing a module-level global variable (`ItemKind::Variable`)
	/// so assignments, field/index projections, and borrows of globals work uniformly.
	pub fn global_local(&mut self, item: hir::ItemId, ty: hir::TypeId, span: Span) -> LocalId {
		let id = LocalId(self.locals.len() as u32);
		self.locals.push(LocalDecl {
			name: None,
			ty,
			ism: true,
			span,
			is_param: false,
			is_temp: true,
			global: Some(item),
		});
		id
	}

	/// Creates a temporary bound to the current lexical scope so `StorageDead` is emitted when
	/// the enclosing block exits (used for borrowed temporaries like `make().&`).
	pub fn new_scoped_temp(&mut self, ty: hir::TypeId, span: Span) -> LocalId {
		let id = self.new_temp(ty, span);
		if let Some(scope) = self.scopes.last_mut() {
			scope.push(id);
		}
		id
	}

	pub fn register_local_in_scope(&mut self, local: LocalId, span: Span) {
		self.push_stmt(StatementKind::StorageLive(local), span);
		if let Some(scope) = self.scopes.last_mut() {
			scope.push(local);
		}
	}

	pub fn push_scope(&mut self) {
		self.scopes.push(Vec::new());
	}

	pub fn pop_scope(&mut self, span: Span) {
		if let Some(locals) = self.scopes.pop()
			&& !self.is_terminated()
		{
			for l in locals.into_iter().rev() {
				self.push_stmt(StatementKind::StorageDead(l), span);
			}
		}
	}

	/// Emits `StorageDead` for all locals in scopes down to `target_depth` without popping them.
	pub fn emit_unwind_scopes(&mut self, target_depth: usize, span: Span) {
		if self.is_terminated() {
			return;
		}
		let mut to_dead = Vec::new();
		for scope in self.scopes[target_depth..].iter().rev() {
			for &l in scope.iter().rev() {
				to_dead.push(l);
			}
		}
		for l in to_dead {
			self.push_stmt(StatementKind::StorageDead(l), span);
		}
	}

	pub fn scope_depth(&self) -> usize {
		self.scopes.len()
	}

	pub fn push_loop(&mut self, id: hir::LoopId, target: LoopTarget) {
		self.loops.insert(id, target);
	}

	pub fn pop_loop(&mut self, id: hir::LoopId) {
		self.loops.remove(&id);
	}

	pub fn get_loop(&self, id: hir::LoopId) -> Option<LoopTarget> {
		self.loops.get(&id).cloned()
	}

	pub fn push_stmt(&mut self, kind: StatementKind, span: Span) {
		if self.is_terminated() {
			return;
		}
		self.blocks[self.cur_bb.0 as usize]
			.stmts
			.push(Statement { kind, span });
	}

	pub fn push_assign(&mut self, place: Place, rvalue: Rvalue, span: Span) {
		self.push_stmt(StatementKind::Assign { place, rvalue }, span);
	}

	pub fn set_merge(&mut self, merge: MergeInfo) {
		self.blocks[self.cur_bb.0 as usize].merge = Some(merge);
	}

	pub fn terminate(&mut self, kind: TerminatorKind, span: Span) {
		if self.is_terminated() {
			return;
		}
		self.blocks[self.cur_bb.0 as usize].term = Terminator { kind, span };
		self.terminated[self.cur_bb.0 as usize] = true;
	}

	pub fn set_return_local(&mut self, local: LocalId) {
		self.return_locals.push(local);
	}

	pub fn finish(mut self, tail_ret: Option<Operand>) -> Body {
		if !self.is_terminated() {
			self.emit_unwind_scopes(0, self.span);
			self.terminate(TerminatorKind::Return(tail_ret), self.span);
		}
		Body {
			item: self.item,
			name: self.name,
			param_count: self.param_count,
			locals: self.locals,
			blocks: self.blocks,
			span: self.span,
			is_drop_fn: self.is_drop_fn,
			discharges_linear_self: self.discharges_linear_self,
			return_locals: self.return_locals,
			ret_lifetime: self.ret_lifetime,
		}
	}
}
