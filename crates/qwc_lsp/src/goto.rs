// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::path::Path;
use tower_lsp::lsp_types::{Location, Position, Range, Url};

use qwc_ast as ast;
use qwc_diagnostic::Span;
use qwc_resolve::{ExportKind, ExportMap, ScopeKind, ScopeKindHir};

use crate::AnalysisState;
use crate::complete::{Cursor, Namespace, Receiver, Step};
use crate::members::Val;


impl AnalysisState {
	pub fn definition(
		&self,
		crates: &[(&str, &ExportMap)],
		text: &str,
		pos: Position,
		path: &Path,
	) -> Option<Location> {
		let (recv, _, col) = Cursor::word_at(text, pos)?;
		let (fid, off, scope) = self.point(path, pos.line, col);
		let span = self.def_of(crates, scope, fid?, off, &recv)?;
		self.location(span)
	}

	fn def_of(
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
				ExportKind::Type(ty) | ExportKind::GenericType(_, ty) => self.def_pos(ty.to_any()),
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
			ScopeKind::Hir(ScopeKindHir::Type(ty) | ScopeKindHir::GenericType(_, ty)) => {
				self.def_pos(ty.to_any())
			}
			ScopeKind::Hir(
				ScopeKindHir::Expr(item, _)
				| ScopeKindHir::GenericExpr(_, item, _)
				| ScopeKindHir::Module(item),
			) => self.def_pos(item.to_any()),
		}
	}

	/// Where a member is declared; the members of an instance are declared in its template.
	fn member_def(&self, val: Val, name: &str) -> Option<Span> {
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

	fn location(&self, span: Span) -> Option<Location> {
		let file = self.files.get(span.fid());
		let path = Path::new(file.fpath());
		let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
		let uri = Url::from_file_path(path).ok()?;

		let map = file.map();
		let text = &map[..map.len().saturating_sub(8)];
		let rng = span.range();
		let at = |off: usize| -> Position {
			let off = off.min(text.len());
			let line_start = text[..off]
				.iter()
				.rposition(|&b| b == b'\n')
				.map_or(0, |i| i + 1);
			let line = text[..line_start].iter().filter(|&&b| b == b'\n').count() as u32;
			let col = String::from_utf8_lossy(&text[line_start..off])
				.encode_utf16()
				.count() as u32;
			Position::new(line, col)
		};
		let (start, end) = (at(rng.start), at(rng.end));
		let end = if end.line == start.line { end } else { start };
		Some(Location::new(uri, Range::new(start, end)))
	}
}
