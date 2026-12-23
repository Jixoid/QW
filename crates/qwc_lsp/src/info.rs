// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::path::Path;
use tower_lsp::lsp_types::{
	Documentation, Hover, HoverContents, MarkupContent, MarkupKind, ParameterInformation,
	ParameterLabel, Position, Range, SignatureHelp, SignatureInformation,
};

use qwc_diagnostic::Span;
use qwc_hir as hir;
use qwc_resolve::ExportMap;

use crate::AnalysisState;
use crate::complete::{Cursor, Namespace, Receiver, Step};
use crate::members::Val;
use crate::names::{DeclKind, Name};


/// A function's signature as one line, with where each parameter sits in it.
pub struct Signature {
	pub label: String,
	pub params: Vec<[u32; 2]>,
}


impl Cursor {
	/// The word under `pos` with the path or receiver written before it, and where the word is.
	pub(crate) fn word_at(text: &str, pos: Position) -> Option<(Receiver, Range, u32)> {
		let line = text.split('\n').nth(pos.line as usize)?;
		let col = Self::byte_col(line, pos.character);

		let start = Self::word_start(&line[..col]);
		let end = col
			+ line[col..]
				.char_indices()
				.find(|&(_, c)| !Self::is_word(c))
				.map_or(line.len() - col, |(idx, _)| idx);
		if start == end || Self::in_comment_or_str(&line[..start]) {
			return None;
		}
		let word = line[start..end].to_string();

		let head = line[..start].trim_end();
		let recv = if let Some(r) = head.strip_suffix('.')
			&& !r.ends_with('.')
		{
			let mut recv = Self::receiver(r)?;
			recv.steps.push(Step::Field(word));
			recv
		} else if head.ends_with("::") {
			let recv = Self::receiver(&format!("{head}{word}"))?;
			if !recv.steps.is_empty() {
				return None;
			}
			recv
		} else {
			Receiver {
				head: vec![word],
				steps: vec![],
			}
		};

		let utf16 = |s: &str| s.encode_utf16().count() as u32;
		let range = Range::new(
			Position::new(pos.line, utf16(&line[..start])),
			Position::new(pos.line, utf16(&line[..end])),
		);
		Some((recv, range, end as u32))
	}
}


impl AnalysisState {
	pub fn hover(
		&self,
		crates: &[(&str, &ExportMap)],
		text: &str,
		pos: Position,
		path: &Path,
	) -> Option<Hover> {
		let known = self.name_at(text, pos, path).copied();
		let def = self.def_at(crates, text, pos, path);
		let docs = def.and_then(|def| self.docs_at(def));
		let hover = |code: String, range| Hover {
			contents: HoverContents::Markup(MarkupContent {
				kind: MarkupKind::Markdown,
				value: match &docs {
					Some(docs) => format!("```qw\n{code}\n```\n\n---\n\n{docs}"),
					None => format!("```qw\n{code}\n```"),
				},
			}),
			range,
		};
		if let Some(code) = known.and_then(|name| self.describe_name(&name)) {
			return Some(hover(
				code,
				Cursor::word_at(text, pos).map(|(_, range, _)| range),
			));
		}

		let (recv, range, col) = Cursor::word_at(text, pos)?;
		let (fid, off, scope) = self.point(path, pos.line, col);
		let fid = fid?;

		let name = match recv.steps.last() {
			Some(Step::Field(name)) => name.clone(),
			_ => recv.head.last()?.clone(),
		};

		let local = (recv.head.len() == 1 && recv.steps.is_empty())
			.then(|| {
				let sid = self.interner.get(&name)?;
				self.locals_at(fid, off).into_iter().find(|v| v.name == sid)
			})
			.flatten();

		let text = if let Some(var) = local {
			let kw = if var.ism { "var" } else { "let" };
			format!("{kw} {name}: {}", self.type_name(var.ty))
		} else if let Some(val) = self.eval_receiver(crates, scope, fid, off, &recv) {
			self.describe(&name, val)
		} else if recv.steps.is_empty() {
			match self.resolve_path(crates, scope, &recv.head)? {
				Namespace::Type(ty) => self.describe(&name, Val::Type(ty)),
				Namespace::Scope(_) | Namespace::Export(..) => format!("mod {name}"),
			}
		} else {
			return None;
		};

		Some(hover(text, Some(range)))
	}

	/// The declaration of a name the analysis resolved.
	fn describe_name(&self, name: &Name) -> Option<String> {
		if let Some(decl) = self.names.decls.get(&name.def) {
			let text = &decl.name;
			let ty = decl.ty.map(|ty| self.type_name(ty));
			match (decl.kind, ty) {
				(DeclKind::Param, Some(ty)) => return Some(format!("{text}: {ty}")),
				(DeclKind::Local, Some(ty)) => {
					let kw = if self.is_var(name.def) { "var" } else { "let" };
					return Some(format!("{kw} {text}: {ty}"));
				}
				(DeclKind::Module | DeclKind::ModuleFile, _) => return Some(format!("mod {text}")),
				(DeclKind::TypeParam, _) => return Some(format!("generic<{text}>")),
				(DeclKind::ValueParam | DeclKind::AssocType, _) => {
					return Some(decl.full.str(&self.files).to_string());
				}
				_ => {}
			}
		}
		let text = name.def.str(&self.files);
		Some(self.describe(text, self.val_of_name(name)?))
	}

	fn is_var(&self, def: Span) -> bool {
		let tables = self
			.hir_cid
			.map(|cid| self.hir_deps.get(cid).local_tables());
		let mut vars = tables
			.into_iter()
			.flatten()
			.flat_map(|(_, table)| &table.vars);
		vars.any(|var| var.span == def && var.ism)
	}

	/// The `///` comment above the line `def` is on.
	pub(crate) fn docs_at(&self, def: Span) -> Option<String> {
		let text = self.source(def.fid());
		let line_start = text.get(..def.range().start)?.rfind('\n')?;
		let mut docs: Vec<&str> = text[..line_start]
			.lines()
			.rev()
			.map(str::trim)
			.skip_while(|line| line.starts_with("!["))
			.map_while(|line| line.strip_prefix("///"))
			.map(|line| line.strip_prefix(' ').unwrap_or(line))
			.collect();
		docs.reverse();
		(!docs.is_empty()).then(|| docs.join("\n"))
	}

	pub fn signature_help(
		&self,
		crates: &[(&str, &ExportMap)],
		text: &str,
		pos: Position,
		path: &Path,
	) -> Option<SignatureHelp> {
		let line_start = text
			.split('\n')
			.take(pos.line as usize)
			.map(|l| l.len() + 1)
			.sum::<usize>();
		let line = text.get(line_start..)?.split('\n').next()?;
		let cursor = line_start + Cursor::byte_col(line, pos.character);

		let (open, commas) = Self::open_call(&text.as_bytes()[..cursor])?;

		let open_line_start = text[..open].rfind('\n').map_or(0, |i| i + 1);
		let callee = &text[open_line_start..open];
		if Cursor::in_comment_or_str(callee) {
			return None;
		}
		let recv = Cursor::receiver(callee)?;
		let name = match recv.steps.last() {
			Some(Step::Field(name)) => name.clone(),
			Some(_) => return None,
			None => recv.head.last()?.clone(),
		};

		let open_line = text[..open].matches('\n').count() as u32;
		let (fid, off, scope) = self.point(path, open_line, callee.len() as u32);
		let Val::Value(fun) = self.eval_receiver(crates, scope, fid?, off, &recv)? else {
			return None;
		};
		let sig = self.signature(&name, fun)?;
		let docs = self
			.def_of(crates, scope, fid?, off, &recv)
			.and_then(|def| self.docs_at(def));

		let active = (commas as u32).min(sig.params.len().saturating_sub(1) as u32);
		Some(SignatureHelp {
			signatures: vec![SignatureInformation {
				label: sig.label,
				documentation: docs.map(Documentation::String),
				parameters: Some(
					sig
						.params
						.into_iter()
						.map(|offsets| ParameterInformation {
							label: ParameterLabel::LabelOffsets(offsets),
							documentation: None,
						})
						.collect(),
				),
				active_parameter: Some(active),
			}],
			active_signature: Some(0),
			active_parameter: Some(active),
		})
	}

	/// The `(` of the call the end of `before` sits in, and how many arguments precede it.
	fn open_call(before: &[u8]) -> Option<(usize, usize)> {
		let mut depth = 0usize;
		let mut commas = 0;
		for (idx, &b) in before.iter().enumerate().rev() {
			match b {
				b')' | b']' | b'}' => depth += 1,
				b'(' if depth == 0 => return Some((idx, commas)),
				b'[' if depth == 0 => return None,
				b'(' | b'[' => depth -= 1,
				b'{' if depth == 0 => return None,
				b'{' => depth -= 1,
				b';' if depth == 0 => return None,
				b',' if depth == 0 => commas += 1,
				_ => {}
			}
		}
		None
	}

	pub(crate) fn signature(&self, name: &str, fun: hir::TypeId) -> Option<Signature> {
		let fun = self.deref(fun);
		let cre = self.hir_deps.get(fun.cid());
		let hir::TypeKind::Fun {
			self_kind,
			args,
			ret,
			..
		} = cre.get(fun).kind
		else {
			return None;
		};

		let mut label = format!("fun {name}(");
		let mut params = vec![];
		let mut first = true;
		let mut push = |label: &mut String, text: String| {
			if !first {
				label.push_str(", ");
			}
			first = false;
			let start = label.encode_utf16().count() as u32;
			label.push_str(&text);
			[start, label.encode_utf16().count() as u32]
		};

		if let Some(this) = self_kind {
			let text = match self.ty(this).kind {
				hir::TypeKind::Ref { poly_mut: true, .. } => "&?uniq self",
				hir::TypeKind::Ref { ism: true, .. } => "&uniq self",
				hir::TypeKind::Ref { .. } => "&self",
				_ => "self",
			};
			push(&mut label, text.into());
		}
		for id in cre.extra_get(args) {
			if let hir::Thing::NamedType(arg, ty) = *cre.get(id) {
				let text = format!("{}: {}", self.interner.str(arg), self.type_name(ty));
				params.push(push(&mut label, text));
			}
		}
		label.push(')');
		if self.ty(ret).kind != hir::TypeKind::Unit {
			label.push_str(&format!(" -> {}", self.type_name(ret)));
		}

		Some(Signature { label, params })
	}

	pub(crate) fn describe(&self, name: &str, val: Val) -> String {
		match val {
			Val::Value(ty) => match self.signature(name, ty) {
				Some(sig) => sig.label,
				None => format!("{name}: {}", self.type_name(ty)),
			},
			Val::Type(ty) => self.describe_type(ty),
		}
	}

	fn describe_type(&self, ty: hir::TypeId) -> String {
		let name = self.type_name(ty);
		let kw = match self.ty(ty).kind {
			hir::TypeKind::ItemStruct { .. } | hir::TypeKind::ItemTuple { .. } => "struct",
			hir::TypeKind::ItemEnum { .. } => "enum",
			hir::TypeKind::ItemFlag { .. } => "flags",
			hir::TypeKind::ItemVariant { .. } => "variant",
			hir::TypeKind::ItemTrait { .. } => "trait",
			hir::TypeKind::DynTrait(..) => "dyn trait",
			_ => return format!("using {name}"),
		};

		let mut body: Vec<String> = self
			.fields_of(ty)
			.into_iter()
			.map(|f| format!("\t{}: {};", f.name, self.type_name(f.kind)))
			.collect();
		body.extend(
			self
				.cases_of(ty)
				.into_iter()
				.map(|case| format!("\t{},", case.name)),
		);

		if body.is_empty() {
			return format!("{kw} {name}");
		}
		if body.len() > 20 {
			body.truncate(20);
			body.push("\t..".into());
		}
		format!("{kw} {name} {{\n{}\n}}", body.join("\n"))
	}
}
