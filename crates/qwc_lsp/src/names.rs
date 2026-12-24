// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::collections::{BTreeMap, BTreeSet};
use rustc_hash::FxHashMap;

use qwc_ast::{self as ast, Ident};
use qwc_diagnostic::Span;
use qwc_hir as hir;
use qwc_resolve::{ExportMap, ImportSegment, UseDef, Uses};

use crate::{AnalysisState, complete::Receiver, members::Val};


#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DeclKind {
	Module,
	ModuleFile,
	Struct,
	Enum,
	Variant,
	Trait,
	Alias,
	Fun,
	Method,
	Global,
	Field,
	Case,
	AssocType,
	TypeParam,
	ValueParam,
	Param,
	Local,
	Impl,
}

/// Something with a name in the crate, by the place of the name.
#[derive(Clone, Debug)]
pub(crate) struct Decl {
	pub(crate) name: String,
	pub(crate) kind: DeclKind,
	/// All of it, not only the name.
	pub(crate) full: Span,
	/// The declaration it is written in.
	pub(crate) parent: Option<Span>,
	pub(crate) item: Option<ast::ItemId>,
	pub(crate) ty: Option<hir::TypeId>,
}

#[derive(Clone, Copy)]
pub(crate) struct Name {
	pub(crate) place: Span,
	pub(crate) def: Span,
	pub(crate) used: Option<UseDef>,
}

/// The names in the crate being edited, and what each refers to.
#[derive(Default)]
pub struct Names {
	/// By file and offset.
	names: BTreeMap<(u16, u32), Name>,
	pub(crate) decls: FxHashMap<Span, Decl>,
	by_def: FxHashMap<Span, Vec<Span>>,
	/// The impls written here: the place of each, what it is for, and its trait.
	pub(crate) impls: Vec<ImplAt>,
	/// The files the crate is made of.
	pub(crate) files: BTreeSet<u16>,
}

pub(crate) struct ImplAt {
	pub(crate) place: Span,
	pub(crate) ty: Option<Span>,
	pub(crate) of: Option<Span>,
	of_used: Option<UseDef>,
}

/// One thing under all the names it is declared with: a trait's method and those of its impls.
pub(crate) struct Group {
	pub(crate) defs: Vec<Span>,
	/// A part of it is declared in another crate.
	pub(crate) foreign: bool,
}


impl Names {
	pub(crate) fn of(state: &AnalysisState, crates: &[(&str, &ExportMap)], mut uses: Uses) -> Self {
		let mut walk = Walk {
			state,
			names: Self::default(),
			impls: vec![],
		};
		if let Some(root) = state.krate.root() {
			walk.names.files.insert(state.krate.get(root).pos.fid());
			walk.item(root, None);
		}
		walk.locals();
		let Walk {
			names: mut this,
			impls,
			..
		} = walk;
		let imported = this.imports(state, crates);

		for (&place, decl) in &this.decls {
			if decl.kind != DeclKind::Impl {
				let used = None;
				this.names.insert(
					place.start(),
					Name {
						place,
						def: place,
						used,
					},
				);
			}
		}
		uses.retain(|place, _| this.files.contains(&place.fid()));
		let defined = uses.into_iter().filter_map(|(place, used)| {
			let def = state.place_of(used)?;
			Some((place, def, Some(used)))
		});
		for (place, def, used) in imported.into_iter().chain(defined) {
			if place != def && !this.decls.contains_key(&place) {
				this.names.insert(place.start(), Name { place, def, used });
			}
		}
		for name in this.names.values().filter(|name| name.place != name.def) {
			this.by_def.entry(name.def).or_default().push(name.place);
		}
		this.impls = impls
			.into_iter()
			.map(|(place, ty, of)| {
				let at = |id: Option<ast::TypeId>| this.names.get(&state.head_of(id?)?.start());
				ImplAt {
					place,
					ty: at(Some(ty)).map(|name| name.def),
					of: at(of).map(|name| name.def),
					of_used: at(of).and_then(|name| name.used),
				}
			})
			.collect();
		this
	}

	/// What the parts of `use` paths name.
	fn imports(
		&self,
		state: &AnalysisState,
		crates: &[(&str, &ExportMap)],
	) -> Vec<(Span, Span, Option<UseDef>)> {
		let mut out = vec![];
		for (&id, scope) in state.scope_map.iter() {
			for import in &scope.import {
				let mut head = vec![];
				let mut last = None;
				for segment in &import.segments {
					match segment {
						ImportSegment::Crate => head.push("crate".to_string()),
						ImportSegment::Super => head.push("super".to_string()),
						ImportSegment::Name(name) => {
							head.push(state.interner.str(name.sid()).to_string());
							let recv = Receiver {
								head: head.clone(),
								steps: vec![],
							};
							let place: Span = (*name).into();
							last = state.def_of(crates, Some(id), place.fid(), place.start().1, &recv);
							out.extend(last.map(|def| (place, def, None)));
						}
					}
				}
				let Some(def) = last.filter(|_| !import.glob) else {
					continue;
				};
				let name = import.segments.last().and_then(ImportSegment::as_ident);
				let bound = import.alias.or(name);
				if let Some(bound) = bound
					&& let Some(&(kind, place)) = scope.get(&bound.sid())
				{
					let used = Some(UseDef::of_scope(kind, place));
					out.extend(name.map(|name| (name.into(), def, used)));
					out.extend(import.alias.map(|alias| (alias.into(), def, used)));
				}
			}
		}
		out
	}

	/// The name that holds or ends at `off`.
	pub(crate) fn at(&self, fid: u16, off: u32) -> Option<&Name> {
		let (_, name) = self.names.range(..=(fid, off)).next_back()?;
		let end = name.place.range().end as u32;
		(name.place.fid() == fid && off <= end).then_some(name)
	}

	pub(crate) fn in_file(&self, fid: u16) -> impl Iterator<Item = &Name> {
		self
			.names
			.range((fid, 0)..=(fid, u32::MAX))
			.map(|(_, name)| name)
	}

	pub(crate) fn uses_of(&self, def: Span) -> &[Span] {
		self.by_def.get(&def).map_or(&[], |uses| uses)
	}

	/// All names of `defs`, the declarations among them, in order.
	pub(crate) fn all_of(&self, defs: &[Span], declared: bool) -> Vec<Span> {
		let mut out: Vec<Span> = defs
			.iter()
			.flat_map(|&def| self.uses_of(def).iter().copied())
			.chain(defs.iter().copied().filter(|_| declared))
			.collect();
		out.sort_by_key(|place| place.start());
		out.dedup();
		out
	}

	pub(crate) fn members(&self, of: Span) -> impl Iterator<Item = (&Span, &Decl)> {
		self
			.decls
			.iter()
			.filter(move |(_, decl)| decl.parent == Some(of))
	}

	/// The innermost function around `place`.
	pub(crate) fn fun_around(&self, place: Span) -> Option<Span> {
		let within = |decl: &Decl| {
			matches!(decl.kind, DeclKind::Fun | DeclKind::Method)
				&& decl.full.contains(place.fid(), place.start().1)
		};
		let funs = self.decls.iter().filter(|(_, decl)| within(decl));
		let (&def, _) = funs.min_by_key(|(_, decl)| decl.full.range().len())?;
		Some(def)
	}

	fn is_shared(kind: DeclKind) -> bool {
		matches!(kind, DeclKind::Method | DeclKind::AssocType)
	}

	pub(crate) fn group(&self, state: &AnalysisState, def: Span) -> Group {
		let alone = |foreign| Group {
			defs: vec![def],
			foreign,
		};
		let Some(decl) = self.decls.get(&def) else {
			return self.foreign_group(state, def);
		};
		let holder = decl.parent.filter(|_| Self::is_shared(decl.kind));
		let Some(holder) = holder else {
			return alone(false);
		};

		let (of, used) = match self.impls.iter().find(|it| it.place == holder) {
			Some(it) => match it.of {
				Some(of) => (of, it.of_used),
				None => return alone(false),
			},
			None => (holder, None),
		};
		let mut group = self.of_trait(of, &decl.name);
		if !self.decls.contains_key(&of) {
			group.foreign = true;
			if let Some(def) = state.trait_member(used, &decl.name) {
				group.defs.push(def);
			}
		}
		if !group.defs.contains(&def) {
			group.defs.push(def);
		}
		group
	}

	/// The impls here of a method another crate's trait declares at `def`.
	fn foreign_group(&self, state: &AnalysisState, def: Span) -> Group {
		let mut defs = vec![def];
		for it in &self.impls {
			for (&place, decl) in self.members(it.place) {
				if Self::is_shared(decl.kind) && state.trait_member(it.of_used, &decl.name) == Some(def) {
					defs.push(place);
				}
			}
		}
		Group {
			defs,
			foreign: true,
		}
	}

	/// The members `name` of the trait declared at `of` and of its impls.
	fn of_trait(&self, of: Span, name: &str) -> Group {
		let impls = self.impls.iter().filter(|it| it.of == Some(of));
		let holders = impls.map(|it| it.place).chain([of]);
		let members = holders.flat_map(|holder| self.members(holder));
		let named = members.filter(|(_, decl)| decl.name == name && Self::is_shared(decl.kind));
		Group {
			defs: named.map(|(&place, _)| place).collect(),
			foreign: false,
		}
	}
}


struct Walk<'a> {
	state: &'a AnalysisState,
	names: Names,
	impls: Vec<(Span, ast::TypeId, Option<ast::TypeId>)>,
}

impl Walk<'_> {
	fn decl(
		&mut self,
		name: Ident,
		kind: DeclKind,
		full: Span,
		parent: Option<Span>,
		item: Option<ast::ItemId>,
	) -> Span {
		let place: Span = name.into();
		let full = match full.fid() == place.fid() && full.contains(place.fid(), place.start().1) {
			true => full,
			false => place,
		};
		let decl = Decl {
			name: self.state.interner.str(name.sid()).to_string(),
			kind,
			full,
			parent,
			item,
			ty: None,
		};
		self.names.decls.insert(place, decl);
		place
	}

	fn item(&mut self, id: ast::ItemId, parent: Option<Span>) {
		let cre = &self.state.krate;
		let it = *cre.get(id);
		let mut decl = |kind| {
			let name = it.name?;
			Some(self.decl(name, kind, it.pos, parent, Some(id)))
		};
		match it.kind {
			ast::ItemKind::Krate(rng) => self.items(rng, None),
			ast::ItemKind::Module(rng) => {
				let this = decl(DeclKind::Module);
				self.items(rng, this);
			}
			ast::ItemKind::ModuleFile(rng, fid) => {
				decl(DeclKind::ModuleFile);
				self.names.files.insert(fid);
				self.items(rng, None);
			}
			ast::ItemKind::ModuleUnloaded | ast::ItemKind::Import(_) => {}
			ast::ItemKind::Let { .. } => _ = decl(DeclKind::Global),
			ast::ItemKind::Fun { kind, .. } | ast::ItemKind::Task { kind, .. } => {
				let this = decl(DeclKind::Fun);
				self.params(kind, this);
			}
			ast::ItemKind::Using(_) => _ = decl(DeclKind::Alias),
			ast::ItemKind::ItemTy(ty) => {
				let kind = match cre.get(ty).kind {
					ast::TypeKind::Enum { .. } | ast::TypeKind::Flags { .. } => DeclKind::Enum,
					ast::TypeKind::Variant { .. } => DeclKind::Variant,
					ast::TypeKind::Trait { .. } => DeclKind::Trait,
					_ => DeclKind::Struct,
				};
				let this = decl(kind);
				self.parts(ty, this);
			}
			ast::ItemKind::Generic { params, ctn, .. } => {
				for thing in cre.extra_get(params) {
					match cre.get(thing).kind {
						ast::ThingKind::Name(name) | ast::ThingKind::DefaultType(name, _) => {
							self.decl(name, DeclKind::TypeParam, name.into(), parent, None);
						}
						ast::ThingKind::NamedType(name, _) => {
							self.decl(name, DeclKind::ValueParam, name.into(), parent, None);
						}
						_ => {}
					}
				}
				self.items(ctn, parent);
			}
			ast::ItemKind::Impl {
				type_ty,
				trait_ty,
				ctn,
			} => self.impl_block(it.pos, type_ty, trait_ty, ctn, parent),
		}
	}

	fn items(&mut self, rng: ast::ItemRng, parent: Option<Span>) {
		for id in self.state.krate.extra_get(rng).collect::<Vec<_>>() {
			self.item(id, parent);
		}
	}

	fn impl_block(
		&mut self,
		place: Span,
		ty: ast::TypeId,
		of: Option<ast::TypeId>,
		ctn: ast::FieldRng,
		parent: Option<Span>,
	) {
		let text = |id: ast::TypeId| {
			let pos = self.state.krate.get(id).pos;
			pos.str(&self.state.files).to_string()
		};
		let name = match of {
			Some(of) => format!("impl {}: {}", text(ty), text(of)),
			None => format!("impl {}", text(ty)),
		};
		let decl = Decl {
			name,
			kind: DeclKind::Impl,
			full: place,
			parent,
			item: None,
			ty: None,
		};
		self.names.decls.insert(place, decl);
		self.impls.push((place, ty, of));
		self.fields(ctn, place);
	}

	/// The functions and types of a trait or an impl.
	fn fields(&mut self, rng: ast::FieldRng, holder: Span) {
		let cre = &self.state.krate;
		for id in cre.extra_get(rng).collect::<Vec<_>>() {
			let it = *cre.get(id);
			let Some(name) = it.name else {
				continue;
			};
			let text = self.state.interner.str(name.sid());
			if ast::PropAccessor::of(text) == Some(ast::PropAccessor::Default) {
				continue;
			}
			let kind = match it.kind {
				ast::FieldKind::MemberVar { .. } => DeclKind::Field,
				ast::FieldKind::Fun { .. } => DeclKind::Method,
				ast::FieldKind::Type(_) => DeclKind::AssocType,
				ast::FieldKind::ImplIn { .. } => continue,
			};
			let this = self.decl(name, kind, it.pos, Some(holder), None);
			if let ast::FieldKind::Fun { kind, .. } = it.kind {
				self.params(kind, Some(this));
			}
		}
	}

	fn params(&mut self, fun: ast::TypeId, parent: Option<Span>) {
		let cre = &self.state.krate;
		let (ast::TypeKind::Fun { args, .. } | ast::TypeKind::Task { args, .. }) = cre.get(fun).kind
		else {
			return;
		};
		for id in cre.extra_get(args).collect::<Vec<_>>() {
			let it = cre.get(id);
			if let ast::ThingKind::NamedType(name, _) = it.kind {
				self.decl(name, DeclKind::Param, it.pos, parent, None);
			}
		}
	}

	/// The fields or cases of a type.
	fn parts(&mut self, ty: ast::TypeId, parent: Option<Span>) {
		let cre = &self.state.krate;
		let (rng, kind) = match cre.get(ty).kind {
			ast::TypeKind::Struct { vars, .. } => (vars, DeclKind::Field),
			ast::TypeKind::Enum { fields, .. }
			| ast::TypeKind::Flags { fields, .. }
			| ast::TypeKind::Variant { fields, .. } => (fields, DeclKind::Case),
			ast::TypeKind::Trait { fields, .. } => {
				if let Some(this) = parent {
					self.fields(fields, this);
				}
				return;
			}
			_ => return,
		};
		for id in cre.extra_get(rng).collect::<Vec<_>>() {
			let it = cre.get(id);
			if let ast::ThingKind::Name(name)
			| ast::ThingKind::NamedExpr(name, _)
			| ast::ThingKind::NamedType(name, _)
			| ast::ThingKind::NamedTypeVis(name, ..) = it.kind
			{
				self.decl(name, kind, it.pos, parent, None);
			}
		}
	}

	fn locals(&mut self) {
		let Some(cid) = self.state.hir_cid else {
			return;
		};
		let this = self.state.interner.get("self");
		for (_, table) in self.state.hir_deps.get(cid).local_tables() {
			for var in &table.vars {
				let known = self.names.files.contains(&var.span.fid());
				if var.hidden || var.span.is_builtin() || Some(var.name) == this || !known {
					continue;
				}
				let name = self.state.interner.str(var.name);
				let decl = self.names.decls.entry(var.span).or_insert_with(|| Decl {
					name: name.to_string(),
					kind: DeclKind::Local,
					full: var.span,
					parent: None,
					item: None,
					ty: None,
				});
				decl.ty = Some(var.ty);
			}
		}
	}
}


impl AnalysisState {
	pub(crate) fn source(&self, fid: u16) -> &str {
		let map = self.files.get(fid).map();
		std::str::from_utf8(&map[..map.len().saturating_sub(8)]).unwrap_or("")
	}

	/// The word that names the type `ty`, without its arguments.
	fn head_of(&self, ty: ast::TypeId) -> Option<Span> {
		match self.krate.get(ty).kind {
			ast::TypeKind::Nick(name) => Some(name.into()),
			ast::TypeKind::Path(rng) => self.head_of(self.krate.extra_get(rng).last()?),
			ast::TypeKind::Spec { base, .. } | ast::TypeKind::Sam { base, .. } => self.head_of(base),
			_ => None,
		}
	}

	pub(crate) fn place_of(&self, used: UseDef) -> Option<Span> {
		let place = match used {
			UseDef::Place(place) => place,
			UseDef::Node(id) => self.def_pos(id)?,
			UseDef::Member(ty, sid) => {
				let name = self.interner.str(sid);
				let val = Val::Type(ty);
				self
					.member_def(Val::Value(ty), name)
					.or_else(|| self.member_def(val, name))?
			}
		};
		(!place.is_builtin()).then_some(place)
	}

	/// The method or type `name` of the trait `of`.
	fn trait_member(&self, of: Option<UseDef>, name: &str) -> Option<Span> {
		let UseDef::Node(id) = of? else {
			return None;
		};
		if id.kind() != hir::id::NodeKind::Type {
			return None;
		}
		let ty = hir::TypeId::from_any(id);
		let cre = self.hir_deps.get(ty.cid());
		let hir::TypeKind::ItemTrait { types, .. } = cre.get(ty).kind else {
			return None;
		};
		let sid = self.interner.get(name)?;
		let is_it = |id: &hir::ThingId| match *cre.get(*id) {
			hir::Thing::Name(sname) | hir::Thing::NamedType(sname, _) => sname == sid,
			_ => false,
		};
		self
			.member_def(Val::Type(ty), name)
			.or_else(|| self.def_pos(cre.extra_get(types).find(is_it)?.to_any()))
	}

	/// The value or type a name stands for.
	pub(crate) fn val_of_name(&self, name: &Name) -> Option<Val> {
		if let Some(decl) = self.names.decls.get(&name.def) {
			if let Some(ty) = decl.ty {
				return Some(Val::Value(ty));
			}
			if let Some(item) = decl.item {
				return self.val_of_ast_item(item);
			}
		}
		match name.used? {
			UseDef::Place(_) => None,
			UseDef::Node(id) => self.val_of_node(id),
			UseDef::Member(ty, sid) => {
				let name = self.interner.str(sid);
				self
					.member(Val::Value(ty), name)
					.or_else(|| self.member(Val::Type(ty), name))
			}
		}
	}

	fn val_of_node(&self, id: hir::AnyId) -> Option<Val> {
		let cre = self.hir_deps.get(id.cid());
		match id.kind() {
			hir::id::NodeKind::Type => Some(Val::Type(hir::TypeId::from_any(id))),
			hir::id::NodeKind::Item => match cre.get(hir::ItemId::from_any(id)).kind {
				hir::ItemKind::Using { kind } => Some(Val::Type(kind)),
				hir::ItemKind::Function { kind, .. } | hir::ItemKind::Variable { kind, .. } => {
					Some(Val::Value(kind))
				}
				_ => None,
			},
			hir::id::NodeKind::Thing => match *cre.get(hir::ThingId::from_any(id)) {
				hir::Thing::NamedType(_, ty) => Some(Val::Value(ty)),
				_ => None,
			},
			_ => None,
		}
	}
}
