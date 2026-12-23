// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::Span;
use qwc_string_interner::Sid;
use rustc_hash::FxHashMap;
use qwc_hir as hir;


/// The locals of one function body while it is lowered; `finish` gives the table HIR keeps.
#[derive(Clone, Debug)]
pub struct LocalScopeManager {
	table: hir::LocalTable,
	scopes: Vec<(u32, FxHashMap<Sid, u32>)>,
}


impl LocalScopeManager {
	pub fn new(pos: Span) -> Self {
		Self {
			table: hir::LocalTable {
				vars: Vec::new(),
				blocks: vec![hir::LocalBlock { parent: None, pos }],
			},
			scopes: vec![(0, FxHashMap::default())],
		}
	}

	pub fn push_scope(&mut self, pos: Span) {
		let parent = self.current_block();
		let block = self.table.blocks.len() as u32;
		self.table.blocks.push(hir::LocalBlock {
			parent: Some(parent),
			pos,
		});
		self.scopes.push((block, FxHashMap::default()));
	}

	pub fn pop_scope(&mut self) {
		self.scopes.pop();
	}

	fn current_block(&self) -> u32 {
		self.scopes.last().map_or(0, |(block, _)| *block)
	}

	fn push_var(&mut self, name: Sid, ty: hir::TypeId, ism: bool, span: Span, hidden: bool) -> u32 {
		let id = self.table.vars.len() as u32;
		let block = self.current_block();
		self.table.vars.push(hir::LocalVar {
			name,
			ty,
			ism,
			span,
			block,
			hidden,
		});
		id
	}

	pub fn insert(&mut self, name: Sid, ty: hir::TypeId, ism: bool, span: impl Into<Span>) -> u32 {
		let id = self.push_var(name, ty, ism, span.into(), false);
		self
			.scopes
			.last_mut()
			.expect("no active scope")
			.1
			.insert(name, id);
		id
	}

	/// A local no name can reach.
	pub fn insert_hidden(&mut self, name: Sid, ty: hir::TypeId, span: impl Into<Span>) -> u32 {
		self.insert_hidden_as(name, ty, false, span)
	}

	/// A local no name can reach, mutable when `ism`.
	pub fn insert_hidden_as(
		&mut self,
		name: Sid,
		ty: hir::TypeId,
		ism: bool,
		span: impl Into<Span>,
	) -> u32 {
		self.push_var(name, ty, ism, span.into(), true)
	}

	pub fn lookup(&self, name: &Sid) -> Option<u32> {
		for (_, scope) in self.scopes.iter().rev() {
			if let Some(&id) = scope.get(name) {
				return Some(id);
			}
		}
		None
	}

	/// The names that can be used here, each with the local it is.
	pub fn visible(&self) -> Vec<(Sid, u32)> {
		let mut found: Vec<(Sid, u32)> = vec![];
		for (_, scope) in self.scopes.iter().rev() {
			for (&name, &id) in scope {
				if !found.iter().any(|&(known, _)| known == name) {
					found.push((name, id));
				}
			}
		}
		found.sort_by_key(|&(_, id)| id);
		found
	}

	pub fn get_local(&self, id: u32) -> &hir::LocalVar {
		&self.table.vars[id as usize]
	}

	pub fn locals(&self) -> &[hir::LocalVar] {
		&self.table.vars
	}

	pub fn finish(self) -> hir::LocalTable {
		self.table
	}
}

impl Default for LocalScopeManager {
	fn default() -> Self {
		Self::new(Span::BUILTIN)
	}
}
