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

use crate::ty_info::{TypeInfo, krate_of};


#[derive(Debug, Clone)]
pub struct LoopTarget {
	pub continue_bb: BlockId,
	pub break_bb: BlockId,
	pub break_dest: Option<Place>,
	pub scope_depth: usize,
}


pub struct MirBuilder<'a> {
	cre: &'a hir::Krate,
	deps: &'a hir::Deps,
	ty_info: &'a TypeInfo,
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
	globals: FxHashMap<hir::ItemId, LocalId>,
	/// Temporaries a `let` keeps to the end of its block, by the expression they hold, with the
	/// depth of that block's scope.
	extended: FxHashMap<hir::ExprId, usize>,
}

impl<'a> MirBuilder<'a> {
	#[allow(clippy::too_many_arguments)]
	pub fn new(
		cre: &'a hir::Krate,
		deps: &'a hir::Deps,
		ty_info: &'a TypeInfo,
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
			cre,
			deps,
			ty_info,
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
			globals: FxHashMap::default(),
			extended: FxHashMap::default(),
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

	/// Creates a temporary that nothing drops: its value is always moved out.
	pub fn raw_temp(&mut self, ty: hir::TypeId, span: Span) -> LocalId {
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

	/// Creates a temporary that ends with the current scope if its value has to be dropped.
	pub fn new_temp(&mut self, ty: hir::TypeId, span: Span) -> LocalId {
		self.temp_at(self.scopes.len() - 1, ty, span)
	}

	/// `new_temp` for the scope at `depth`.
	pub fn temp_at(&mut self, depth: usize, ty: hir::TypeId, span: Span) -> LocalId {
		let id = self.raw_temp(ty, span);
		if self.ty_info.needs_drop(self.cre, self.deps, ty)
			|| self.ty_info.is_linear(self.cre, self.deps, ty)
		{
			self.scopes[depth].push(id);
		}
		id
	}

	/// Creates a synthetic local aliasing a module-level global variable (`ItemKind::Variable`)
	/// so assignments, field/index projections, and borrows of globals work uniformly.
	pub fn global_local(&mut self, item: hir::ItemId, ty: hir::TypeId, span: Span) -> LocalId {
		if let Some(&id) = self.globals.get(&item) {
			return id;
		}
		let id = LocalId(self.locals.len() as u32);
		self.locals.push(LocalDecl {
			name: krate_of(self.cre, self.deps, item.cid()).get(item).name,
			ty,
			ism: true,
			span,
			is_param: false,
			is_temp: true,
			global: Some(item),
		});
		self.globals.insert(item, id);
		id
	}

	/// Creates the temporary that holds the value of `expr` while it is used as a place. It ends with
	/// the current scope, or with the one `extend` gave it.
	pub fn place_temp(&mut self, expr: hir::ExprId, span: Span) -> LocalId {
		let id = self.raw_temp(self.cre.get(expr).ety, span);
		let innermost = self.scopes.len() - 1;
		let depth = self.extended.get(&expr).copied().unwrap_or(innermost);
		self.scopes[depth].push(id);
		id
	}

	/// Keeps the temporaries that the value of `init` refers to until the current scope ends.
	pub fn extend(&mut self, init: hir::ExprId) {
		use hir::ExprKind;

		let cre = self.cre;
		match cre.get(init).kind {
			ExprKind::Ref(inner, _) => {
				let mut base = inner;
				while let ExprKind::Field { target: next, .. }
				| ExprKind::Index { target: next, .. }
				| ExprKind::VariantPayload { val: next, .. }
				| ExprKind::Deref(next, _) = cre.get(base).kind
				{
					base = next;
				}
				self.extended.insert(base, self.scopes.len() - 1);
				self.extend(base);
			}
			ExprKind::CombinatedInit { fields: rng, .. } | ExprKind::Const(hir::Const::Array(_, rng)) => {
				for item in cre.extra_get(rng) {
					self.extend(item);
				}
			}
			ExprKind::Block {
				expr: Some(inner), ..
			}
			| ExprKind::VariantNew { payload: inner, .. }
			| ExprKind::GenericRaw { kind: inner, .. }
			| ExprKind::CastToIfaceRef {
				ref_of_expr: inner, ..
			}
			| ExprKind::CastToSlice(inner)
			| ExprKind::CastToTrait { expr: inner, .. }
			| ExprKind::CastToPtr { expr: inner } => self.extend(inner),
			_ => {}
		}
	}

	pub fn is_temp(&self, local: LocalId) -> bool {
		self.locals[local.0 as usize].is_temp
	}

	pub fn is_global(&self, local: LocalId) -> bool {
		self.locals[local.0 as usize].global.is_some()
	}

	/// Whether `local` ends with a scope at `depth` or deeper.
	pub fn ends_within(&self, depth: usize, local: LocalId) -> bool {
		self.scopes[depth..]
			.iter()
			.any(|scope| scope.contains(&local))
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
