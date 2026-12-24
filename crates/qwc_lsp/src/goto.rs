// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::path::Path;
use tower_lsp::lsp_types::{Location, Position, Url};

use qwc_ast as ast;
use qwc_diagnostic::Span;
use qwc_resolve::{ExportKind, ExportMap, ScopeKind, ScopeKindHir};

use crate::AnalysisState;
use crate::complete::{Cursor, Namespace, Receiver, Step};
use crate::analysis::path_to_uri;
use crate::members::Val;
use crate::names::Name;
use crate::text::{Shift, Text};


impl AnalysisState {
	pub fn definition(
		&self,
		crates: &[(&str, &ExportMap)],
		text: &str,
		pos: Position,
		path: &Path,
	) -> Option<Location> {
		self.location(self.def_at(crates, text, pos, path)?)
	}

	/// The name under the cursor, as the last analysis resolved it.
	pub(crate) fn name_at(&self, text: &str, pos: Position, path: &Path) -> Option<&Name> {
		let fid = self.fid_of(path)?;
		let shift = Shift::new(text.as_bytes(), self.source(fid).as_bytes());
		let off = shift.map(Text::new(text).offset(pos))?;
		self.names.at(fid, off as u32)
	}

	/// Where the name under the cursor is declared; one the analysis did not reach is looked up
	/// from what is written before it.
	pub(crate) fn def_at(
		&self,
		crates: &[(&str, &ExportMap)],
		text: &str,
		pos: Position,
		path: &Path,
	) -> Option<Span> {
		if let Some(name) = self.name_at(text, pos, path) {
			return Some(name.def);
		}
		let (recv, _, col) = Cursor::word_at(text, pos)?;
		let (fid, off, scope) = self.point(path, pos.line, col);
		self.def_of(crates, scope, fid?, off, &recv)
	}

	pub(crate) fn def_of(
		&self,
		crates: &[(&str, &ExportMap)],
		scope: Option<ast::AnyId>,
		fid: u16,
		off: u32,
		recv: &Receiver,
	) -> Option<Span> {
		if let Some(Step::Field(name)) = recv.steps.last() {
			let base = Receiver {
				head: recv.head.clone(),
				steps: recv.steps[..recv.steps.len() - 1].to_vec(),
			};
			let val = self.eval_receiver(crates, scope, fid, off, &base)?;
			return self.member_def(val, name);
		}
		if !recv.steps.is_empty() {
			return None;
		}

		let (last, prefix) = recv.head.split_last()?;
		if prefix.is_empty() {
			if let Some(sid) = self.interner.get(last) {
				if let Some(var) = self.locals_at(fid, off).into_iter().find(|v| v.name == sid) {
					return Some(var.span);
				}
				if let Some(span) = self.scope_def(scope, sid) {
					return Some(span);
				}
			}
			let (_, exp) = crates.iter().find(|(n, _)| *n == last)?;
			return self.def_pos(exp.root()?.to_any());
		}

		match self.resolve_path(crates, scope, prefix)? {
			Namespace::Type(ty) => self.member_def(Val::Type(ty), last),
			Namespace::Scope(id) => {
				let sid = self.interner.get(last)?;
				let &(kind, span) = self.scope_map.get(&id)?.get(&sid)?;
				Some(self.kind_def(kind).unwrap_or(span))
			}
			Namespace::Export(_, exp) => match *exp.get(last)? {
				ExportKind::Type(ty) | ExportKind::GenericType(_, ty) | ExportKind::Member(_, ty, _) => {
					self.def_pos(ty.to_any())
				}
				ExportKind::Expr(item, _)
				| ExportKind::GenericExpr(_, item, _)
				| ExportKind::NameSpace(item) => self.def_pos(item.to_any()),
			},
		}
	}

	/// Where a name the scope chain reaches is declared; an import leads on to what it names.
	fn scope_def(&self, scope: Option<ast::AnyId>, sid: qwc_string_interner::Sid) -> Option<Span> {
		let mut cur = scope;
		while let Some(id) = cur {
			let s = self.scope_map.get(&id)?;
			if let Some(&(kind, span)) = s.get(&sid) {
				return Some(self.kind_def(kind).unwrap_or(span));
			}
			cur = s.parent;
		}
		None
	}

	fn kind_def(&self, kind: ScopeKind) -> Option<Span> {
		match kind {
			ScopeKind::Ast(_) => None,
			ScopeKind::Hir(
				ScopeKindHir::Type(ty) | ScopeKindHir::GenericType(_, ty) | ScopeKindHir::Member(_, ty, _),
			) => self.def_pos(ty.to_any()),
			ScopeKind::Hir(
				ScopeKindHir::Expr(item, _)
				| ScopeKindHir::GenericExpr(_, item, _)
				| ScopeKindHir::Module(item),
			) => self.def_pos(item.to_any()),
		}
	}

	/// Where a member is declared; the members of an instance are declared in its template.
	pub(crate) fn member_def(&self, val: Val, name: &str) -> Option<Span> {
		let found = self
			.find_member(val, name)
			.and_then(|(_, def)| self.def_pos(def?));
		if found.is_some() {
			return found;
		}
		let origin = match val {
			Val::Value(ty) => Val::Value(self.origin_type(ty)?),
			Val::Type(ty) => Val::Type(self.origin_type(ty)?),
		};
		self.def_pos(self.find_member(origin, name)?.1?)
	}

	pub(crate) fn location(&self, span: Span) -> Option<Location> {
		let text = Text::new(self.source(span.fid()));
		Some(Location::new(
			self.uri_of(span.fid())?,
			text.range(span.range()),
		))
	}

	pub(crate) fn uri_of(&self, fid: u16) -> Option<Url> {
		path_to_uri(Path::new(self.files.get(fid).fpath()))
	}
}
