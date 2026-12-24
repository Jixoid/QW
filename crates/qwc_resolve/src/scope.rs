// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast::{self as ast, Ident};
use std::sync::Mutex;
use qwc_hir as hir;
use qwc_string_interner::Sid;
use rustc_hash::FxHashMap;
use qwc_diagnostic::{Label, Message, Span, Summary, msg::*};


#[derive(Default)]
pub struct ScopeMap {
	pub(crate) map: FxHashMap<ast::AnyId, Scope>,
	uses: Option<Mutex<Uses>>,
}

/// What each name in the source was resolved to, by its place.
pub type Uses = FxHashMap<Span, UseDef>;

/// What a name refers to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UseDef {
	/// What is declared at a place in this crate.
	Place(Span),
	Node(hir::AnyId),
	/// The field, case or trait method of a type.
	Member(hir::TypeId, Sid),
}

impl UseDef {
	pub fn of_scope(kind: ScopeKind, place: Span) -> Self {
		match kind {
			ScopeKind::Ast(_) => Self::Place(place),
			ScopeKind::Hir(
				ScopeKindHir::Type(ty) | ScopeKindHir::GenericType(_, ty) | ScopeKindHir::Member(_, ty, _),
			) => Self::Node(ty.to_any()),
			ScopeKind::Hir(
				ScopeKindHir::Expr(item, _)
				| ScopeKindHir::GenericExpr(_, item, _)
				| ScopeKindHir::Module(item),
			) => Self::Node(item.to_any()),
		}
	}
}

impl ScopeMap {
	/// Keeps what names are resolved to from now on; only tools need it.
	pub fn keep_uses(&mut self) {
		self.uses = Some(Mutex::default());
	}

	pub fn has_uses(&self) -> bool {
		self.uses.is_some()
	}

	pub fn note_use(&self, name: Ident, def: impl FnOnce() -> UseDef) {
		if let Some(uses) = &self.uses {
			uses.lock().unwrap().insert(name.into(), def());
		}
	}

	pub fn take_uses(&mut self) -> Uses {
		let uses = self.uses.take().map(|uses| uses.into_inner().unwrap());
		uses.unwrap_or_default()
	}

	pub fn get(&self, id: &ast::AnyId) -> Option<&Scope> {
		self.map.get(id)
	}

	pub fn get_mut(&mut self, id: &ast::AnyId) -> Option<&mut Scope> {
		self.map.get_mut(id)
	}

	pub fn iter(&self) -> impl Iterator<Item = (&ast::AnyId, &Scope)> {
		self.map.iter()
	}

	pub fn iter_mut(&mut self) -> impl Iterator<Item = (&ast::AnyId, &mut Scope)> {
		self.map.iter_mut()
	}

	/// Whether the name `sid` of the scope `holder` can be used in the scope `from`.
	pub fn sees(&self, from: &Scope, holder: &Scope, sid: &Sid) -> bool {
		(holder.limits.get(sid)).is_none_or(|&module| self.is_within(from, module))
	}

	/// Whether `scope` is in `module` or in a module inside it.
	pub fn is_within(&self, scope: &Scope, module: ast::AnyId) -> bool {
		let mut cur = Some(scope);
		while let Some(scope) = cur {
			if scope.module == module {
				return true;
			}
			cur = scope.parent.and_then(|id| self.get(&id));
		}
		false
	}

	/// The innermost scope that holds `off` in file `fid`.
	pub fn scope_at(&self, cre: &ast::Krate, fid: u16, off: u32) -> Option<ast::AnyId> {
		let root = cre.root()?;
		self.scope_in(cre, root, fid, off, cre.get(root).pos.fid() == fid)
	}

	fn scope_in(
		&self,
		cre: &ast::Krate,
		id: ast::ItemId,
		fid: u16,
		off: u32,
		inside: bool,
	) -> Option<ast::AnyId> {
		let children = match cre.get(id).kind {
			ast::ItemKind::Krate(rng)
			| ast::ItemKind::Module(rng)
			| ast::ItemKind::ModuleFile(rng, _) => Some(rng),
			ast::ItemKind::Generic { ctn, .. } => Some(ctn),
			_ => None,
		};

		for child in children.into_iter().flat_map(|rng| cre.extra_get(rng)) {
			let it = cre.get(child);
			let child_inside = match it.kind {
				ast::ItemKind::ModuleFile(_, cfid) => cfid == fid,
				_ => inside && it.pos.contains(fid, off),
			};
			if !child_inside
				&& !matches!(
					it.kind,
					ast::ItemKind::ModuleFile(..) | ast::ItemKind::Module(..)
				) {
				continue;
			}
			if let Some(found) = self.scope_in(cre, child, fid, off, child_inside) {
				return Some(found);
			}
		}

		(inside && self.map.contains_key(&id.to_any())).then(|| id.to_any())
	}
}


#[derive(Clone, Copy, Debug, PartialEq, Eq)]

pub enum ScopeKind {
	Ast(ScopeKindAst),
	Hir(ScopeKindHir),
}


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeKindAst {
	Type(ast::ItemId),
	GenericType(ast::ItemId, ast::TypeId),
	TypeParam(ast::ItemId, u32, ast::ThingId),
	AssocType(u32, ast::FieldId),

	Expr(ast::ItemId),
	GenericExpr(ast::ItemId, ast::ItemId),
	ExprParam(ast::ItemId, u32, ast::ThingId),

	/// A case of an `enum`, `flags` or `variant`: the type as in `Type`, or with its block as in
	/// `GenericType`.
	Member(ast::ItemId, Option<ast::TypeId>, Sid),

	Module(ast::ItemId),
	Local(u32),
}


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeKindHir {
	Type(hir::TypeId),
	GenericType(hir::ItemId, hir::TypeId),

	Expr(hir::ItemId, hir::TypeId),
	GenericExpr(hir::ItemId, hir::ItemId, hir::TypeId),

	/// The case of a type at an index, and the generic block of that type.
	Member(Option<hir::ItemId>, hir::TypeId, u32),

	Module(hir::ItemId),
}


#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImportSegment {
	Crate,
	Super,
	Name(Ident),
}

impl ImportSegment {
	pub fn as_ident(&self) -> Option<Ident> {
		match self {
			Self::Name(ident) => Some(*ident),
			_ => None,
		}
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportStatus {
	Unsolved,
	Solved,
	Failed,
}

#[derive(Clone, Debug)]
pub struct ImportDef {
	pub span: Span,
	pub vis: qwc_ast::Visibility,
	pub segments: Vec<ImportSegment>,
	pub glob: bool,
	pub alias: Option<Ident>,
	pub status: ImportStatus,
	/// The names this import put into its scope.
	pub bound: Vec<Sid>,
}

impl ImportDef {
	pub fn new(
		span: Span,
		vis: qwc_ast::Visibility,
		segments: Vec<ImportSegment>,
		glob: bool,
		alias: Option<Ident>,
	) -> Self {
		Self {
			span,
			vis,
			segments,
			glob,
			alias,
			status: ImportStatus::Unsolved,
			bound: vec![],
		}
	}

	pub fn is_solved(&self) -> bool {
		matches!(self.status, ImportStatus::Solved)
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InsertResult {
	Inserted,
	AlreadyPresentSame,
	Conflict(Span),
}


pub struct Scope {
	pub parent: Option<ast::AnyId>,
	/// The module the scope is in, or is.
	pub module: ast::AnyId,
	/// The module around `module`; the root has itself.
	pub outer: ast::AnyId,
	/// The names that can only be used inside a module.
	pub(crate) limits: FxHashMap<Sid, ast::AnyId>,
	pub import: Vec<ImportDef>,
	pub(crate) map: FxHashMap<Sid, (ScopeKind, Span)>,
}

impl Scope {
	/// The scope of the module `id`.
	pub fn of_module(id: ast::AnyId, parent: Option<(ast::AnyId, &Scope)>) -> Self {
		Self {
			parent: parent.map(|(id, _)| id),
			module: id,
			outer: parent.map_or(id, |(_, scope)| scope.module),
			limits: FxHashMap::default(),
			import: vec![],
			map: FxHashMap::default(),
		}
	}

	/// A scope inside the one `parent` of the same module.
	pub fn inside(id: ast::AnyId, parent: &Scope) -> Self {
		Self {
			parent: Some(id),
			module: parent.module,
			outer: parent.outer,
			limits: FxHashMap::default(),
			import: vec![],
			map: FxHashMap::default(),
		}
	}

	/// The module outside of which something `vis` declared here cannot be used.
	pub fn limit(&self, vis: ast::Visibility) -> Option<ast::AnyId> {
		match vis {
			ast::Visibility::Public | ast::Visibility::Crate => None,
			ast::Visibility::Super => Some(self.outer),
			_ => Some(self.module),
		}
	}

	pub fn insert_item(
		&mut self,
		ident: Ident,
		vis: ast::Visibility,
		kind: ScopeKindAst,
		sum: &mut Summary,
	) {
		if !self.contains_key(&ident.sid())
			&& let Some(module) = self.limit(vis)
		{
			self.limits.insert(ident.sid(), module);
		}
		self.insert(ident, kind, sum);
	}

	pub fn insert(&mut self, ident: Ident, kind: ScopeKindAst, sum: &mut Summary) {
		use std::collections::hash_map::Entry;

		match self.map.entry(ident.sid()) {
			Entry::Occupied(entry) => {
				let (_, last) = entry.get();
				sum.add(
					Message::error(
						DUPLICATE_IDENTIFIER,
						Label::new(ident, CONFLICTING_DEFINITION),
					) + Label::new(*last, FIRST_DEFINITION_HERE),
				);
			}
			Entry::Vacant(entry) => {
				entry.insert((ScopeKind::Ast(kind), ident.into()));
			}
		}
	}

	/// Makes room for `sid` from an import that is written out, which goes before the prelude.
	pub fn hide_prelude(&mut self, sid: &Sid) {
		if self.map.get(sid).is_some_and(|(_, span)| span.is_builtin()) {
			self.map.remove(sid);
			self.limits.remove(sid);
		}
	}

	pub fn insert_import(
		&mut self,
		sid: Sid,
		vis: ast::Visibility,
		kind: ScopeKind,
		span: Span,
	) -> InsertResult {
		use std::collections::hash_map::Entry;

		match (self.limit(vis), self.map.get(&sid)) {
			(Some(module), None) => _ = self.limits.insert(sid, module),
			(None, Some(&(existing, _))) if existing == kind => _ = self.limits.remove(&sid),
			_ => {}
		}

		match self.map.entry(sid) {
			Entry::Occupied(entry) => {
				let &(existing_kind, existing_span) = entry.get();
				if existing_kind == kind {
					InsertResult::AlreadyPresentSame
				} else {
					InsertResult::Conflict(existing_span)
				}
			}
			Entry::Vacant(entry) => {
				entry.insert((kind, span));
				InsertResult::Inserted
			}
		}
	}

	pub fn get(&self, sid: &Sid) -> Option<&(ScopeKind, Span)> {
		self.map.get(sid)
	}

	pub fn iter(&self) -> impl Iterator<Item = (&Sid, &(ScopeKind, Span))> {
		self.map.iter()
	}

	pub fn contains_key(&self, sid: &Sid) -> bool {
		self.map.contains_key(sid)
	}
}
