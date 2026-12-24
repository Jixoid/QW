// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::collections::HashSet;
use std::path::Path;
use tower_lsp::lsp_types::{
	CompletionItem, CompletionItemKind, CompletionTextEdit, InsertTextFormat, Position, Range,
	TextEdit,
};

use qwc_ast as ast;
use qwc_hir as hir;
use qwc_lexer::Lexer;
use qwc_resolve::{Export, ExportKind, ExportMap, ScopeKind, ScopeKindAst, ScopeKindHir};

use crate::AnalysisState;
use crate::members::Val;


const SNIPPETS: &[(&str, &str)] = &[
	("fun", "fun ${1:name}(${2}) {\n\t$0\n}"),
	("let", "let ${1:name} = ${2:value};"),
	("var", "var ${1:name} = ${2:value};"),
	("struct", "struct ${1:Name} {\n\t$0\n}"),
	("enum", "enum ${1:Name} {\n\t$0\n}"),
	("variant", "variant ${1:Name} {\n\t$0\n}"),
	("trait", "trait ${1:Name} {\n\t$0\n}"),
	("dyn", "dyn "),
	("impl", "impl ${1:Type} {\n\t$0\n}"),
	("generic", "generic<${1:T}> {\n\t$0\n}"),
	("if", "if ${1:condition} {\n\t$0\n}"),
	("else if", "else if ${1:condition} {\n\t$0\n}"),
	("else", "else {\n\t$0\n}"),
	("while", "while ${1:condition} {\n\t$0\n}"),
	("for", "for ${1:item} in ${2:iter} {\n\t$0\n}"),
	("loop", "loop {\n\t$0\n}"),
	("match", "match ${1:expr} {\n\t$0\n}"),
	("mod", "mod ${1:name};"),
	("use", "use ${1:path};"),
];

const RANK_LOCAL: u8 = 0;
const RANK_SCOPE: u8 = 1;
const RANK_OUTER: u8 = 2;
const RANK_CRATE: u8 = 3;
const RANK_KEYWORD: u8 = 4;


#[derive(Debug)]
pub struct Cursor {
	pub line: u32,
	pub col: u32,
	pub prefix: String,
	pub path: Vec<String>,
	pub qualified: bool,
	pub member: bool,
	pub receiver: Option<Receiver>,
	pub range: Range,
}


/// The value before a `.`: a path, then calls, indexing and `.name` steps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receiver {
	pub head: Vec<String>,
	pub steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
	Field(String),
	Call,
	Index,
}

impl Cursor {
	pub fn new(text: &str, pos: Position) -> Option<Self> {
		let line_text = text.split('\n').nth(pos.line as usize)?;
		let col = Self::byte_col(line_text, pos.character);

		let before = &line_text[..col];
		if Self::in_comment_or_str(before) {
			return None;
		}

		let start = Self::word_start(before);
		let prefix = &before[start..];
		if prefix.starts_with(|c: char| c.is_ascii_digit()) {
			return None;
		}

		let head = before[..start].trim_end();
		let member = head.ends_with('.') && !head.ends_with("..");
		let receiver = member
			.then(|| Self::receiver(&head[..head.len() - 1]))
			.flatten();
		let qualified = head.ends_with("::");

		let mut path = vec![];
		let mut rest = head;
		while let Some(r) = rest.strip_suffix("::") {
			let r = r.trim_end();
			let s = Self::word_start(r);
			if s == r.len() {
				break;
			}
			path.push(r[s..].to_string());
			rest = r[..s].trim_end();
		}
		path.reverse();

		let width = prefix.encode_utf16().count() as u32;
		Some(Self {
			line: pos.line,
			col: col as u32,
			prefix: prefix.to_string(),
			path,
			qualified,
			member,
			receiver,
			range: Range::new(Position::new(pos.line, pos.character - width), pos),
		})
	}

	/// The byte column of a UTF-16 column, as the protocol counts them.
	pub(crate) fn byte_col(line: &str, character: u32) -> usize {
		let mut units = 0;
		for (idx, ch) in line.char_indices() {
			if units >= character {
				return idx;
			}
			units += ch.len_utf16() as u32;
		}
		line.len()
	}

	pub(crate) fn receiver(mut s: &str) -> Option<Receiver> {
		let mut steps = vec![];
		loop {
			s = s.trim_end();
			if let Some(r) = [".^", ".&mut", ".&"]
				.iter()
				.find_map(|op| s.strip_suffix(op))
			{
				s = r;
				continue;
			}
			if let Some(open) = Self::group_start(s, b'(', b')') {
				steps.push(Step::Call);
				s = &s[..open];
				continue;
			}
			if let Some(open) = Self::group_start(s, b'[', b']') {
				steps.push(Step::Index);
				s = &s[..open];
				continue;
			}

			let start = Self::word_start(s);
			if start == s.len() {
				return None;
			}
			let name = s[start..].to_string();
			s = s[..start].trim_end();

			if let Some(r) = s.strip_suffix('.')
				&& !r.ends_with('.')
			{
				steps.push(Step::Field(name));
				s = r;
				continue;
			}

			let mut head = vec![name];
			while let Some(r) = s.strip_suffix("::") {
				let r = r.trim_end();
				let start = Self::word_start(r);
				if start == r.len() {
					break;
				}
				head.push(r[start..].to_string());
				s = r[..start].trim_end();
			}
			head.reverse();
			steps.reverse();
			return Some(Receiver { head, steps });
		}
	}

	/// Where the bracketed group that ends `s` opens.
	fn group_start(s: &str, open: u8, close: u8) -> Option<usize> {
		let bytes = s.as_bytes();
		if bytes.last() != Some(&close) {
			return None;
		}
		let mut depth = 0;
		for (idx, &b) in bytes.iter().enumerate().rev() {
			if b == close {
				depth += 1;
			} else if b == open {
				depth -= 1;
				if depth == 0 {
					return Some(idx);
				}
			}
		}
		None
	}

	pub(crate) fn is_word(c: char) -> bool {
		c.is_alphanumeric() || c == '_' || !c.is_ascii()
	}

	pub(crate) fn word_start(s: &str) -> usize {
		s.char_indices()
			.rev()
			.take_while(|&(_, c)| Self::is_word(c))
			.last()
			.map_or(s.len(), |(idx, _)| idx)
	}

	pub(crate) fn in_comment_or_str(before: &str) -> bool {
		let mut in_str = false;
		let mut chars = before.chars().peekable();
		while let Some(c) = chars.next() {
			match c {
				'\\' if in_str => {
					chars.next();
				}
				'"' => in_str = !in_str,
				'/' if !in_str && chars.peek() == Some(&'/') => return true,
				_ => {}
			}
		}
		in_str
	}

	/// Whether `label` holds the typed word as a subsequence, case ignored.
	fn matches(&self, label: &str) -> bool {
		let mut chars = label.chars().flat_map(char::to_lowercase);
		self
			.prefix
			.chars()
			.flat_map(char::to_lowercase)
			.all(|p| chars.any(|c| c == p))
	}
}


pub(crate) enum Namespace<'a> {
	Scope(ast::AnyId),
	Export(&'a ExportMap, &'a Export),
	Type(hir::TypeId),
}


struct Candidate {
	label: String,
	kind: CompletionItemKind,
	detail: Option<String>,
	snippet: Option<&'static str>,
	rank: u8,
}


struct Collector<'c> {
	cursor: &'c Cursor,
	seen: HashSet<String>,
	out: Vec<Candidate>,
}

impl Collector<'_> {
	fn push(&mut self, label: &str, kind: CompletionItemKind, detail: Option<String>, rank: u8) {
		self.push_snippet(label, kind, detail, None, rank);
	}

	fn push_snippet(
		&mut self,
		label: &str,
		kind: CompletionItemKind,
		detail: Option<String>,
		snippet: Option<&'static str>,
		rank: u8,
	) {
		if !self.cursor.matches(label) || !self.seen.insert(label.to_string()) {
			return;
		}
		self.out.push(Candidate {
			label: label.to_string(),
			kind,
			detail,
			snippet,
			rank,
		});
	}

	fn finish(self) -> Vec<CompletionItem> {
		let range = self.cursor.range;
		self
			.out
			.into_iter()
			.map(|c| CompletionItem {
				sort_text: Some(format!("{}_{}", c.rank, c.label)),
				text_edit: Some(CompletionTextEdit::Edit(TextEdit {
					range,
					new_text: c.snippet.unwrap_or(&c.label).to_string(),
				})),
				insert_text_format: c.snippet.map(|_| InsertTextFormat::SNIPPET),
				label: c.label,
				kind: Some(c.kind),
				detail: c.detail,
				..Default::default()
			})
			.collect()
	}
}


impl AnalysisState {
	pub fn fid_of(&self, path: &Path) -> Option<u16> {
		let want = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
		(0..self.files.len() as u16).find(|&fid| {
			let fpath = Path::new(self.files.get(fid).fpath());
			fpath.canonicalize().unwrap_or_else(|_| fpath.to_path_buf()) == want
		})
	}

	/// The offset of a line and byte column in the text last analysed, which may be older than
	/// the editor's.
	pub fn offset_at(&self, fid: u16, line: u32, col: u32) -> u32 {
		let map = self.files.get(fid).map();
		let text = &map[..map.len().saturating_sub(8)];

		let mut start = 0;
		for _ in 0..line {
			match text[start..].iter().position(|&b| b == b'\n') {
				Some(nl) => start += nl + 1,
				None => return text.len() as u32,
			}
		}
		let len = text[start..]
			.iter()
			.position(|&b| b == b'\n')
			.unwrap_or(text.len() - start);
		(start + len.min(col as usize)) as u32
	}

	/// The file, offset and innermost scope of a line and byte column of `path`.
	pub(crate) fn point(
		&self,
		path: &Path,
		line: u32,
		col: u32,
	) -> (Option<u16>, u32, Option<ast::AnyId>) {
		let fid = self.fid_of(path);
		let off = fid.map_or(0, |fid| self.offset_at(fid, line, col));
		let scope = fid
			.and_then(|fid| self.scope_map.scope_at(&self.krate, fid, off))
			.or_else(|| self.krate.root().map(|r| r.to_any()));
		(fid, off, scope)
	}

	pub fn complete(
		&self,
		crates: &[(&str, &ExportMap)],
		cursor: &Cursor,
		path: &Path,
	) -> Vec<CompletionItem> {
		let (fid, off, scope) = self.point(path, cursor.line, cursor.col);

		let mut col = Collector {
			cursor,
			seen: HashSet::new(),
			out: vec![],
		};

		if cursor.member {
			if let (Some(fid), Some(recv)) = (fid, &cursor.receiver)
				&& let Some(Val::Value(ty)) = self.eval_receiver(crates, scope, fid, off, recv)
			{
				self.push_members(&mut col, ty);
			}
			return col.finish();
		}

		if cursor.qualified {
			if let Some(ns) = self.resolve_path(crates, scope, &cursor.path) {
				self.push_namespace(&mut col, &ns, RANK_SCOPE);
			}
			return col.finish();
		}

		if let Some(fid) = fid {
			self.push_locals(&mut col, fid, off);
		}

		let mut cur = scope;
		let mut rank = RANK_SCOPE;
		while let Some(id) = cur {
			self.push_namespace(&mut col, &Namespace::Scope(id), rank);
			rank = RANK_OUTER;
			cur = self.scope_map.get(&id).and_then(|s| s.parent);
		}

		for (name, _) in crates {
			col.push(
				name,
				CompletionItemKind::MODULE,
				Some("crate".into()),
				RANK_CRATE,
			);
		}

		for &(kw, snippet) in SNIPPETS {
			col.push_snippet(
				kw,
				CompletionItemKind::SNIPPET,
				Some("keyword".into()),
				Some(snippet),
				RANK_KEYWORD,
			);
		}
		for kw in Lexer::KEYWORDS {
			col.push(
				kw,
				CompletionItemKind::KEYWORD,
				Some("keyword".into()),
				RANK_KEYWORD,
			);
		}

		col.finish()
	}

	/// The locals of the innermost function at the point, visible there.
	pub(crate) fn locals_at(&self, fid: u16, off: u32) -> Vec<&hir::LocalVar> {
		let Some(cid) = self.hir_cid else {
			return vec![];
		};
		self
			.hir_deps
			.get(cid)
			.local_tables()
			.filter_map(|(_, t)| Some((t.pos()?, t)))
			.filter(|(pos, _)| pos.contains(fid, off))
			.min_by_key(|(pos, _)| pos.range().len())
			.map_or_else(Vec::new, |(_, t)| t.visible_at(fid, off))
	}

	fn push_locals(&self, col: &mut Collector, fid: u16, off: u32) {
		for var in self.locals_at(fid, off) {
			let ty = self.type_name(var.ty);
			let detail = if var.ism { format!("var {ty}") } else { ty };
			col.push(
				self.interner.str(var.name),
				CompletionItemKind::VARIABLE,
				Some(detail),
				RANK_LOCAL,
			);
		}
	}

	fn push_members(&self, col: &mut Collector, ty: hir::TypeId) {
		for field in self.fields_of(ty) {
			let detail = self.type_name(field.kind);
			col.push(
				&field.name,
				CompletionItemKind::FIELD,
				Some(detail),
				RANK_LOCAL,
			);
		}
		for m in self.methods_of(ty).into_iter().filter(|m| m.has_self) {
			let detail = self.type_name(m.kind);
			col.push(
				self.interner.str(m.name),
				CompletionItemKind::METHOD,
				Some(detail),
				RANK_SCOPE,
			);
		}
	}

	fn push_type_members(&self, col: &mut Collector, ty: hir::TypeId, rank: u8) {
		for case in self.cases_of(ty) {
			col.push(&case.name, CompletionItemKind::ENUM_MEMBER, None, rank);
		}
		for m in self.methods_of(ty) {
			let kind = if m.has_self {
				CompletionItemKind::METHOD
			} else {
				CompletionItemKind::FUNCTION
			};
			let detail = self.type_name(m.kind);
			col.push(self.interner.str(m.name), kind, Some(detail), rank);
		}
	}

	pub(crate) fn eval_receiver(
		&self,
		crates: &[(&str, &ExportMap)],
		scope: Option<ast::AnyId>,
		fid: u16,
		off: u32,
		recv: &Receiver,
	) -> Option<Val> {
		let (last, prefix) = recv.head.split_last()?;
		let mut val = if prefix.is_empty() {
			let sid = self.interner.get(last)?;
			match self.locals_at(fid, off).into_iter().find(|v| v.name == sid) {
				Some(var) => Val::Value(var.ty),
				None => self.val_of_kind(self.lookup_name(scope, sid)?)?,
			}
		} else {
			match self.resolve_path(crates, scope, prefix)? {
				Namespace::Type(ty) => self.member(Val::Type(ty), last)?,
				Namespace::Scope(id) => {
					let sid = self.interner.get(last)?;
					let &(kind, _) = self.scope_map.get(&id)?.get(&sid)?;
					self.val_of_kind(kind)?
				}
				Namespace::Export(_, exp) => match *exp.get(last)? {
					ExportKind::Member(_, ty, _) => Val::Value(ty),
					ExportKind::Expr(_, ty) | ExportKind::GenericExpr(_, _, ty) => Val::Value(ty),
					ExportKind::Type(ty) | ExportKind::GenericType(_, ty) => Val::Type(ty),
					ExportKind::NameSpace(_) => return None,
				},
			}
		};

		for step in &recv.steps {
			val = match step {
				Step::Field(name) => self.member(val, name)?,
				Step::Call => self.call(val)?,
				Step::Index => self.index(val)?,
			};
		}
		Some(val)
	}

	pub(crate) fn val_of_kind(&self, kind: ScopeKind) -> Option<Val> {
		match kind {
			ScopeKind::Hir(ScopeKindHir::Expr(_, ty) | ScopeKindHir::GenericExpr(_, _, ty)) => {
				Some(Val::Value(ty))
			}
			ScopeKind::Hir(ScopeKindHir::Type(ty) | ScopeKindHir::GenericType(_, ty)) => {
				Some(Val::Type(ty))
			}
			ScopeKind::Hir(ScopeKindHir::Member(_, ty, _)) => Some(Val::Value(ty)),
			ScopeKind::Ast(
				ScopeKindAst::Expr(item) | ScopeKindAst::GenericExpr(_, item) | ScopeKindAst::Type(item),
			) => self.val_of_ast_item(item),
			_ => None,
		}
	}

	pub(crate) fn lookup_name(
		&self,
		scope: Option<ast::AnyId>,
		sid: qwc_string_interner::Sid,
	) -> Option<ScopeKind> {
		let mut cur = scope;
		while let Some(id) = cur {
			let s = self.scope_map.get(&id)?;
			if let Some(&(kind, _)) = s.get(&sid) {
				return Some(kind);
			}
			cur = s.parent;
		}
		None
	}

	fn push_namespace(&self, col: &mut Collector, ns: &Namespace, rank: u8) {
		match ns {
			Namespace::Scope(id) => {
				let Some(scope) = self.scope_map.get(id) else {
					return;
				};
				for (sid, (kind, _)) in scope.iter() {
					let kind = match *kind {
						ScopeKind::Ast(k) => self.ast_kind(k),
						ScopeKind::Hir(k) => self.hir_kind(k),
					};
					col.push(self.interner.str(*sid), kind, None, rank);
				}
			}
			Namespace::Export(_, exp) => {
				for (name, kind) in exp.iter() {
					col.push(name, self.export_kind(*kind), None, rank);
				}
			}
			Namespace::Type(ty) => self.push_type_members(col, *ty, rank),
		}
	}

	pub(crate) fn resolve_path<'a>(
		&'a self,
		crates: &[(&str, &'a ExportMap)],
		scope: Option<ast::AnyId>,
		path: &[String],
	) -> Option<Namespace<'a>> {
		let (first, rest) = path.split_first()?;

		let mut ns = match first.as_str() {
			"crate" => Namespace::Scope(self.krate.root()?.to_any()),
			"self" => Namespace::Scope(self.module_of(scope?)?),
			"super" => {
				let parent = self.scope_map.get(&self.module_of(scope?)?)?.parent?;
				Namespace::Scope(self.module_of(parent)?)
			}
			name => {
				let found = self
					.interner
					.get(name)
					.and_then(|sid| self.lookup_name(scope, sid));
				match found {
					Some(kind) => self.namespace_of(crates, kind)?,
					None => {
						let (_, exp) = crates.iter().find(|(n, _)| *n == name)?;
						let root = exp.root()?;
						Namespace::Export(exp, exp.get(&root.to_any())?)
					}
				}
			}
		};

		for seg in rest {
			ns = match ns {
				Namespace::Scope(id) => {
					let sid = self.interner.get(seg)?;
					let &(kind, _) = self.scope_map.get(&id)?.get(&sid)?;
					self.namespace_of(crates, kind)?
				}
				Namespace::Export(map, exp) => match *exp.get(seg)? {
					ExportKind::NameSpace(item) => Namespace::Export(map, map.get(&item.to_any())?),
					ExportKind::Type(ty) | ExportKind::GenericType(_, ty) => Namespace::Type(ty),
					_ => return None,
				},
				Namespace::Type(_) => return None,
			};
		}

		Some(ns)
	}

	fn namespace_of<'a>(
		&self,
		crates: &[(&str, &'a ExportMap)],
		kind: ScopeKind,
	) -> Option<Namespace<'a>> {
		match kind {
			ScopeKind::Hir(ScopeKindHir::Type(ty) | ScopeKindHir::GenericType(_, ty)) => {
				Some(Namespace::Type(ty))
			}
			ScopeKind::Ast(ScopeKindAst::Type(item)) => match self.val_of_ast_item(item)? {
				Val::Type(ty) => Some(Namespace::Type(ty)),
				Val::Value(_) => None,
			},
			ScopeKind::Ast(ScopeKindAst::Module(item)) => Some(Namespace::Scope(item.to_any())),
			ScopeKind::Hir(ScopeKindHir::Module(item)) => {
				let (_, map) = crates.iter().find(|(_, m)| m.cid() == item.cid())?;
				Some(Namespace::Export(map, map.get(&item.to_any())?))
			}
			_ => None,
		}
	}

	/// The nearest module scope at or around `id`.
	fn module_of(&self, id: ast::AnyId) -> Option<ast::AnyId> {
		let mut cur = Some(id);
		while let Some(id) = cur {
			if matches!(
				self.krate.get(ast::ItemId::from_any(id)).kind,
				ast::ItemKind::Krate(..) | ast::ItemKind::Module(..) | ast::ItemKind::ModuleFile(..)
			) {
				return Some(id);
			}
			cur = self.scope_map.get(&id)?.parent;
		}
		None
	}

	fn ast_kind(&self, kind: ScopeKindAst) -> CompletionItemKind {
		match kind {
			ScopeKindAst::Type(item) | ScopeKindAst::GenericType(item, _) => {
				match self.krate.get(item).kind {
					ast::ItemKind::ItemTy(ty) => match self.krate.get(ty).kind {
						ast::TypeKind::Enum { .. }
						| ast::TypeKind::Flags { .. }
						| ast::TypeKind::Variant { .. } => CompletionItemKind::ENUM,
						ast::TypeKind::Trait { .. } => CompletionItemKind::INTERFACE,
						_ => CompletionItemKind::STRUCT,
					},
					_ => CompletionItemKind::STRUCT,
				}
			}
			ScopeKindAst::TypeParam(..) | ScopeKindAst::AssocType(..) => {
				CompletionItemKind::TYPE_PARAMETER
			}
			ScopeKindAst::Expr(item) | ScopeKindAst::GenericExpr(_, item) => {
				match self.krate.get(item).kind {
					ast::ItemKind::Let { .. } => CompletionItemKind::CONSTANT,
					_ => CompletionItemKind::FUNCTION,
				}
			}
			ScopeKindAst::Member(..) => CompletionItemKind::ENUM_MEMBER,
			ScopeKindAst::ExprParam(..) => CompletionItemKind::CONSTANT,
			ScopeKindAst::Module(_) => CompletionItemKind::MODULE,
			ScopeKindAst::Local(_) => CompletionItemKind::VARIABLE,
		}
	}

	fn hir_kind(&self, kind: ScopeKindHir) -> CompletionItemKind {
		match kind {
			ScopeKindHir::Type(ty) | ScopeKindHir::GenericType(_, ty) => self.type_kind(ty),
			ScopeKindHir::Expr(..) | ScopeKindHir::GenericExpr(..) => CompletionItemKind::FUNCTION,
			ScopeKindHir::Member(..) => CompletionItemKind::ENUM_MEMBER,
			ScopeKindHir::Module(_) => CompletionItemKind::MODULE,
		}
	}

	fn export_kind(&self, kind: ExportKind) -> CompletionItemKind {
		match kind {
			ExportKind::Type(ty) | ExportKind::GenericType(_, ty) => self.type_kind(ty),
			ExportKind::Expr(..) | ExportKind::GenericExpr(..) => CompletionItemKind::FUNCTION,
			ExportKind::Member(..) => CompletionItemKind::ENUM_MEMBER,
			ExportKind::NameSpace(_) => CompletionItemKind::MODULE,
		}
	}

	fn type_kind(&self, ty: hir::TypeId) -> CompletionItemKind {
		match self.hir_deps.get(ty.cid()).get(ty).kind {
			hir::TypeKind::ItemEnum { .. }
			| hir::TypeKind::ItemFlag { .. }
			| hir::TypeKind::ItemVariant { .. } => CompletionItemKind::ENUM,
			hir::TypeKind::ItemTrait { .. } | hir::TypeKind::DynTrait(..) => {
				CompletionItemKind::INTERFACE
			}
			hir::TypeKind::Int(..)
			| hir::TypeKind::ArchInt(_)
			| hir::TypeKind::Float(_)
			| hir::TypeKind::Bool
			| hir::TypeKind::Char
			| hir::TypeKind::Str => CompletionItemKind::TYPE_PARAMETER,
			_ => CompletionItemKind::STRUCT,
		}
	}
}
