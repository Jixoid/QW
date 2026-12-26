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
	BasicBlock, BlockId, Body, FarJump, Global, LocalDecl, LocalId, MergeInfo, Operand, Place,
	Rvalue, Statement, StatementKind, Terminator, TerminatorKind, TypeId, TypeKind,
};
use rustc_hash::FxHashMap;

use crate::symbols::Gen;


#[derive(Debug, Clone)]
pub struct LoopTarget {
	pub continue_bb: BlockId,
	pub break_bb: BlockId,
	pub break_dest: Option<Place>,
	pub scope_depth: usize,
}


pub struct MirBuilder<'a, 'g> {
	pub cre: &'a hir::Krate,
	pub g: &'g mut Gen<'a>,
	/// The body is only checked: what it names has no symbols.
	pub template: bool,
	body: Body,
	cur_bb: BlockId,
	terminated: Vec<bool>,

	/// Stack of lexical scopes; each scope holds locals declared inside it.
	scopes: Vec<Vec<LocalId>>,
	/// The loops around the current block, the innermost last.
	loops: Vec<(hir::LoopId, LoopTarget)>,
	globals: FxHashMap<hir::ItemId, LocalId>,
	/// Temporaries a `let` keeps to the end of its block, by the expression they hold, with the
	/// depth of that block's scope.
	extended: FxHashMap<hir::ExprId, usize>,
}

impl<'a, 'g> MirBuilder<'a, 'g> {
	/// Starts to fill `body`, which has its locals but no blocks.
	pub fn new(g: &'g mut Gen<'a>, cre: &'a hir::Krate, template: bool, mut body: Body) -> Self {
		body.blocks = vec![BasicBlock::new(body.span)];
		let params = (0..body.param_count).map(LocalId).collect();
		for local in &body.locals {
			g.has_end(local.ty, !template);
		}
		Self {
			cre,
			g,
			template,
			body,
			cur_bb: BlockId(0),
			terminated: vec![false],
			scopes: vec![params],
			loops: vec![],
			globals: FxHashMap::default(),
			extended: FxHashMap::default(),
		}
	}

	pub fn ty(&mut self, id: hir::TypeId) -> TypeId {
		self.g.conv.ty(id)
	}

	pub fn kind(&mut self, id: hir::TypeId) -> &TypeKind {
		let id = self.ty(id);
		self.g.conv.types.kind(id)
	}

	/// Whether a value of this type is not worth keeping.
	pub fn is_nothing(&mut self, id: hir::TypeId) -> bool {
		matches!(self.kind(id), TypeKind::Unit | TypeKind::Never)
	}

	pub fn is_never(&mut self, id: hir::TypeId) -> bool {
		matches!(self.kind(id), TypeKind::Never)
	}

	pub fn is_address(&mut self, id: hir::TypeId) -> bool {
		matches!(self.kind(id), TypeKind::Ref { .. } | TypeKind::Ptr { .. })
	}

	pub fn is_copy(&mut self, id: hir::TypeId) -> bool {
		let id = self.ty(id);
		self.g.conv.types.is_copy(id)
	}

	pub fn new_block(&mut self, span: Span) -> BlockId {
		let id = BlockId(self.body.blocks.len() as u32);
		self.body.blocks.push(BasicBlock::new(span));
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
		let ty = self.ty(ty);
		let id = LocalId(self.body.locals.len() as u32);
		self.body.locals.push(LocalDecl {
			name: None,
			ty,
			ism: true,
			span,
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
		let ty = self.body.local(id).ty;
		if self.g.has_end(ty, !self.template) {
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
		let id = LocalId(self.body.locals.len() as u32);
		let global = match self.template {
			true => Global::Open,
			false => Global::Sym(self.g.symbol(item)),
		};
		let ty = self.ty(ty);
		self.g.has_end(ty, !self.template);
		self.body.locals.push(LocalDecl {
			name: self.g.krate(item.cid()).get(item).name,
			ty,
			ism: true,
			span,
			is_temp: true,
			global: Some(global),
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
		self.body.locals[local.0 as usize].is_temp
	}

	pub fn is_global(&self, local: LocalId) -> bool {
		self.body.locals[local.0 as usize].global.is_some()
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
		self.loops.push((id, target));
	}

	pub fn pop_loop(&mut self) {
		self.loops.pop();
	}

	pub fn get_loop(&self, id: hir::LoopId) -> LoopTarget {
		let found = self.loops.iter().rfind(|(it, _)| *it == id);
		found.expect("a loop is around its `break`").1.clone()
	}

	/// Ends the block with a jump to `to`, the start or the end of the loop `id`.
	pub fn jump(&mut self, id: hir::LoopId, to: BlockId, span: Span) {
		let inside = self.loops.iter().rev().take_while(|(it, _)| *it != id);
		let through: Vec<_> = inside.map(|(_, target)| target.break_bb).collect();
		if !through.is_empty() && !self.is_terminated() {
			let from = self.cur_bb;
			self.body.far_jumps.push(FarJump { from, to, through });
		}
		self.terminate(TerminatorKind::Goto(to), span);
	}

	pub fn push_stmt(&mut self, kind: StatementKind, span: Span) {
		if self.is_terminated() {
			return;
		}
		self.body.blocks[self.cur_bb.0 as usize]
			.stmts
			.push(Statement { kind, span });
	}

	pub fn push_assign(&mut self, place: Place, rvalue: Rvalue, span: Span) {
		self.push_stmt(StatementKind::Assign { place, rvalue }, span);
	}

	pub fn set_merge(&mut self, merge: MergeInfo) {
		self.body.blocks[self.cur_bb.0 as usize].merge = Some(merge);
	}

	pub fn terminate(&mut self, kind: TerminatorKind, span: Span) {
		if self.is_terminated() {
			return;
		}
		self.body.blocks[self.cur_bb.0 as usize].term = Terminator { kind, span };
		self.terminated[self.cur_bb.0 as usize] = true;
	}

	pub fn set_return_local(&mut self, local: LocalId) {
		self.body.return_locals.push(local);
	}

	pub fn finish(mut self, tail_ret: Option<Operand>) -> Body {
		if !self.is_terminated() {
			let span = self.body.span;
			self.emit_unwind_scopes(0, span);
			self.terminate(TerminatorKind::Return(tail_ret), span);
		}
		self.body
	}
}
