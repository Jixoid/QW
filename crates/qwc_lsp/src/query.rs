// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::{collections::HashMap, path::Path};
use tower_lsp::lsp_types::*;

use qwc_diagnostic::Span;
use qwc_hir as hir;
use qwc_lexer::Lexer;
use qwc_resolve::ExportMap;

use crate::{
	AnalysisState,
	members::Val,
	names::{Decl, DeclKind, Name},
	text::{Piece, PieceKind, Shift, Text},
};


/// A document as the editor has it, over the text that was analysed.
struct Page<'a> {
	fid: u16,
	shift: Shift,
	lines: Text<'a>,
}

impl Page<'_> {
	fn range(&self, place: Span) -> Option<Range> {
		if place.fid() != self.fid {
			return None;
		}
		Some(self.lines.range(self.shift.range(place.range())?))
	}

	/// Like `range`, for a place whose inside may have changed.
	fn hull(&self, place: Span) -> Option<Range> {
		let rng = place.range();
		let (start, end) = (self.shift.map(rng.start)?, self.shift.map(rng.end)?);
		(start <= end).then(|| self.lines.range(start..end))
	}
}


/// What a renaming does, and how many names it is to leave for the thing renamed.
pub(crate) struct Renaming {
	pub(crate) edits: Vec<(u16, Vec<std::ops::Range<usize>>)>,
	/// Where one of the renamed names is afterwards.
	pub(crate) probe: (u16, u32),
	pub(crate) count: usize,
}

impl Renaming {
	pub(crate) fn apply(text: &str, places: &[std::ops::Range<usize>], new: &str) -> String {
		let mut out = String::with_capacity(text.len());
		let mut last = 0;
		for place in places {
			out += &text[last..place.start];
			out += new;
			last = place.end;
		}
		out + &text[last..]
	}
}


impl AnalysisState {
	fn page<'a>(&self, path: &Path, text: &'a str) -> Option<Page<'a>> {
		let fid = self.fid_of(path)?;
		Some(Page {
			fid,
			shift: Shift::new(self.source(fid).as_bytes(), text.as_bytes()),
			lines: Text::new(text),
		})
	}

	/// The places of `places`, for each file with its lines counted once.
	fn locations(&self, places: &[Span]) -> Vec<Location> {
		let mut files: HashMap<u16, Option<(Url, Text)>> = HashMap::new();
		let of_file = |&place: &Span| {
			let fid = place.fid();
			let file = files
				.entry(fid)
				.or_insert_with(|| Some((self.uri_of(fid)?, Text::new(self.source(fid)))));
			let (uri, lines) = file.as_ref()?;
			Some(Location::new(uri.clone(), lines.range(place.range())))
		};
		places.iter().filter_map(of_file).collect()
	}

	pub fn references(
		&self,
		crates: &[(&str, &ExportMap)],
		text: &str,
		pos: Position,
		path: &Path,
		declared: bool,
	) -> Option<Vec<Location>> {
		let def = self.def_at(crates, text, pos, path)?;
		let group = self.names.group(self, def);
		Some(self.locations(&self.names.all_of(&group.defs, declared)))
	}

	pub fn highlights(
		&self,
		text: &str,
		pos: Position,
		path: &Path,
	) -> Option<Vec<DocumentHighlight>> {
		let page = self.page(path, text)?;
		let name = self.name_at(text, pos, path)?;
		let group = self.names.group(self, name.def);
		let places = self.names.all_of(&group.defs, true);
		let mark = |place| {
			Some(DocumentHighlight {
				range: page.range(place)?,
				kind: Some(DocumentHighlightKind::TEXT),
			})
		};
		Some(places.into_iter().filter_map(mark).collect())
	}

	pub fn type_definition(&self, text: &str, pos: Position, path: &Path) -> Option<Location> {
		let name = self.name_at(text, pos, path)?;
		let (Val::Value(ty) | Val::Type(ty)) = self.val_of_name(name)?;
		let mut ty = self.deref(ty);
		if let hir::TypeKind::DynTrait(of, _) = self.ty(ty).kind {
			ty = of;
		}
		self.location(self.def_pos(ty.to_any())?)
	}

	/// The impls of a type or trait, or of a trait's method.
	pub fn implementations(
		&self,
		crates: &[(&str, &ExportMap)],
		text: &str,
		pos: Position,
		path: &Path,
	) -> Option<Vec<Location>> {
		let def = self.def_at(crates, text, pos, path)?;
		let mut places: Vec<Span> = self
			.names
			.impls
			.iter()
			.filter(|it| it.of == Some(def) || it.ty == Some(def))
			.map(|it| it.place)
			.collect();
		if places.is_empty() {
			let in_impl = |place: &Span| {
				let holder = self.names.decls.get(place).and_then(|decl| decl.parent);
				self.names.impls.iter().any(|it| Some(it.place) == holder)
			};
			places = self.names.group(self, def).defs;
			places.retain(in_impl);
		}
		places.sort_by_key(|place| place.start());
		let first_line = |mut at: Location| {
			if at.range.end.line > at.range.start.line {
				at.range.end = Position::new(at.range.start.line + 1, 0);
			}
			at
		};
		Some(
			self
				.locations(&places)
				.into_iter()
				.map(first_line)
				.collect(),
		)
	}


	// Symbols

	pub fn document_symbols(&self, text: &str, path: &Path) -> Option<Vec<DocumentSymbol>> {
		let page = self.page(path, text)?;
		let mut inside: HashMap<Option<Span>, Vec<(Span, &Decl)>> = HashMap::new();
		for (&place, decl) in &self.names.decls {
			if place.fid() == page.fid && Self::symbol_kind(decl.kind).is_some() {
				inside.entry(decl.parent).or_default().push((place, decl));
			}
		}
		Some(self.symbols_in(&page, &inside, None))
	}

	fn symbols_in(
		&self,
		page: &Page,
		inside: &HashMap<Option<Span>, Vec<(Span, &Decl)>>,
		parent: Option<Span>,
	) -> Vec<DocumentSymbol> {
		let mut list = inside.get(&parent).cloned().unwrap_or_default();
		list.sort_by_key(|(place, _)| place.start());
		let symbol = |(place, decl): (Span, &Decl)| {
			let range = page.hull(decl.full)?;
			let selection_range = match decl.kind {
				DeclKind::Impl => Range::new(range.start, range.start),
				_ => page.range(place)?,
			};
			let children = self.symbols_in(page, inside, Some(place));
			#[allow(deprecated)]
			Some(DocumentSymbol {
				name: decl.name.clone(),
				detail: self.detail(place, decl),
				kind: Self::symbol_kind(decl.kind)?,
				tags: None,
				deprecated: None,
				range,
				selection_range,
				children: (!children.is_empty()).then_some(children),
			})
		};
		list.into_iter().filter_map(symbol).collect()
	}

	fn detail(&self, place: Span, decl: &Decl) -> Option<String> {
		if !matches!(decl.kind, DeclKind::Fun | DeclKind::Global) {
			return None;
		}
		let used = None;
		let name = Name {
			place,
			def: place,
			used,
		};
		match self.val_of_name(&name)? {
			Val::Value(ty) => Some(self.type_name(ty)),
			Val::Type(_) => None,
		}
	}

	fn symbol_kind(kind: DeclKind) -> Option<SymbolKind> {
		Some(match kind {
			DeclKind::Module | DeclKind::ModuleFile => SymbolKind::MODULE,
			DeclKind::Struct | DeclKind::Alias => SymbolKind::STRUCT,
			DeclKind::Enum | DeclKind::Variant => SymbolKind::ENUM,
			DeclKind::Trait => SymbolKind::INTERFACE,
			DeclKind::Fun => SymbolKind::FUNCTION,
			DeclKind::Method => SymbolKind::METHOD,
			DeclKind::Global => SymbolKind::CONSTANT,
			DeclKind::Field => SymbolKind::FIELD,
			DeclKind::Case => SymbolKind::ENUM_MEMBER,
			DeclKind::AssocType => SymbolKind::TYPE_PARAMETER,
			DeclKind::Impl => SymbolKind::OBJECT,
			DeclKind::TypeParam | DeclKind::ValueParam | DeclKind::Param | DeclKind::Local => {
				return None;
			}
		})
	}

	/// The declarations of the crate whose names hold the letters of `query` in order.
	#[allow(deprecated)]
	pub fn workspace_symbols(&self, query: &str) -> Vec<SymbolInformation> {
		let query: Vec<char> = query.to_lowercase().chars().collect();
		let matches = |name: &str| {
			let mut chars = name.chars().flat_map(char::to_lowercase);
			query.iter().all(|want| chars.any(|c| c == *want))
		};
		let mut found: Vec<_> = self
			.names
			.decls
			.iter()
			.filter(|(_, decl)| decl.kind != DeclKind::Impl && matches(&decl.name))
			.filter_map(|(&place, decl)| Some((place, decl, Self::symbol_kind(decl.kind)?)))
			.collect();
		found.sort_by_key(|(place, decl, _)| (decl.name.len(), place.start()));
		found.truncate(256);

		let places: Vec<_> = found.iter().map(|(place, ..)| *place).collect();
		let symbol = |((_, decl, kind), location): ((Span, &Decl, SymbolKind), Location)| {
			let parent = decl.parent.and_then(|parent| self.names.decls.get(&parent));
			SymbolInformation {
				name: decl.name.clone(),
				kind,
				tags: None,
				deprecated: None,
				location,
				container_name: parent.map(|parent| parent.name.clone()),
			}
		};
		std::iter::zip(found, self.locations(&places))
			.map(symbol)
			.collect()
	}


	// Rename

	/// The place under the cursor if it can be renamed, or why it cannot.
	pub fn can_rename(
		&self,
		text: &str,
		pos: Position,
		path: &Path,
	) -> Result<(Range, String), String> {
		let name = self.name_at(text, pos, path);
		let name = name.ok_or("there is no name here that can be changed")?;
		self.rename_defs(name)?;
		let page = self
			.page(path, text)
			.ok_or("the file is not part of the project")?;
		let range = page
			.range(name.place)
			.ok_or("the code here is being changed")?;
		Ok((range, name.place.str(&self.files).to_string()))
	}

	fn rename_defs(&self, name: &Name) -> Result<Vec<Span>, String> {
		let text = name.def.str(&self.files);
		let group = self.names.group(self, name.def);
		if group.foreign || !self.names.decls.contains_key(&name.def) {
			return Err(format!("`{text}` is declared in another crate"));
		}
		if Lexer::KEYWORDS.contains(&text) {
			return Err(format!("`{text}` is a keyword"));
		}
		if name.place.str(&self.files) != text {
			return Err(format!("this is another name of `{text}`"));
		}
		if self.names.decls[&name.def].kind == DeclKind::ModuleFile {
			return Err(format!("`{text}` is the name of a file"));
		}
		Ok(group.defs)
	}

	pub(crate) fn rename(
		&self,
		text: &str,
		pos: Position,
		path: &Path,
		new: &str,
	) -> Result<Renaming, String> {
		let pieces = Piece::all(new);
		let is_word =
			matches!(&pieces[..], [one] if one.kind == PieceKind::Word && one.rng.len() == new.len());
		if !is_word || Lexer::KEYWORDS.contains(&new) || new == "_" {
			return Err(format!("`{new}` is not a name"));
		}
		let (_, old) = self.can_rename(text, pos, path)?;
		let name = self.name_at(text, pos, path).unwrap();
		let defs = self.rename_defs(name)?;
		let mut places = self.names.all_of(&defs, true);
		places.retain(|place| place.str(&self.files) == old);

		if self.errors > 0
			&& let Some(at) = self.unsettled(&old)
		{
			let at = at.map_or(String::new(), |at| format!(", as at {at}"));
			return Err(format!(
				"`{old}` is also used where the code has errors{at}; fix them first"
			));
		}

		let mut edits: Vec<(u16, Vec<std::ops::Range<usize>>)> = vec![];
		for place in &places {
			match edits.last_mut() {
				Some((fid, list)) if *fid == place.fid() => list.push(place.range()),
				_ => edits.push((place.fid(), vec![place.range()])),
			}
		}
		Ok(Renaming {
			edits,
			probe: (places[0].fid(), places[0].start().1),
			count: places.len(),
		})
	}

	/// A word `name` the analysis did not get to.
	fn unsettled(&self, name: &str) -> Option<Option<String>> {
		self.names.files.iter().find_map(|&fid| {
			let text = self.source(fid);
			let words = Piece::all(text).into_iter();
			let mut words =
				words.filter(|it| it.kind == PieceKind::Word && &text[it.rng.clone()] == name);
			let word = words.find(|it| self.names.at(fid, it.rng.start as u32).is_none())?;
			let line = Text::new(text).position(word.rng.start).line + 1;
			let path = Path::new(self.files.get(fid).fpath()).file_name();
			Some(path.map(|path| format!("{}:{line}", path.to_string_lossy())))
		})
	}

	/// How many names the thing at `probe` has, all of them `name`.
	pub(crate) fn count_at(&self, probe: (u16, u32), name: &str) -> usize {
		let Some(at) = self.names.at(probe.0, probe.1) else {
			return 0;
		};
		let group = self.names.group(self, at.def);
		let mut places = self.names.all_of(&group.defs, true);
		places.retain(|place| place.str(&self.files) == name);
		places.len()
	}


	// Calls

	pub fn prepare_calls(
		&self,
		crates: &[(&str, &ExportMap)],
		text: &str,
		pos: Position,
		path: &Path,
	) -> Option<Vec<CallHierarchyItem>> {
		let def = self.def_at(crates, text, pos, path)?;
		Some(vec![self.call_item(def)?])
	}

	fn call_item(&self, def: Span) -> Option<CallHierarchyItem> {
		let decl = self.names.decls.get(&def);
		let kind = match decl.map(|decl| decl.kind) {
			Some(DeclKind::Fun) => SymbolKind::FUNCTION,
			Some(DeclKind::Method) => SymbolKind::METHOD,
			Some(_) => return None,
			None => SymbolKind::FUNCTION,
		};
		let at = self.location(def)?;
		let full = decl.and_then(|decl| self.location(decl.full));
		Some(CallHierarchyItem {
			name: def.str(&self.files).to_string(),
			kind,
			tags: None,
			detail: None,
			uri: at.uri,
			range: full.map_or(at.range, |full| full.range),
			selection_range: at.range,
			data: None,
		})
	}

	fn def_of_item(&self, item: &CallHierarchyItem) -> Option<Span> {
		let fid = self.fid_of(&item.uri.to_file_path().ok()?)?;
		let off = Text::new(self.source(fid)).offset(item.selection_range.start);
		Some(self.names.at(fid, off as u32)?.def)
	}

	pub fn calls_to(&self, item: &CallHierarchyItem) -> Option<Vec<CallHierarchyIncomingCall>> {
		let group = self.names.group(self, self.def_of_item(item)?);
		let mut callers: Vec<(Span, Vec<Span>)> = vec![];
		for place in self.names.all_of(&group.defs, false) {
			let Some(caller) = self.names.fun_around(place) else {
				continue;
			};
			match callers.iter_mut().find(|(at, _)| *at == caller) {
				Some((_, places)) => places.push(place),
				None => callers.push((caller, vec![place])),
			}
		}
		let call = |(caller, places): (Span, Vec<Span>)| {
			Some(CallHierarchyIncomingCall {
				from: self.call_item(caller)?,
				from_ranges: self
					.locations(&places)
					.into_iter()
					.map(|at| at.range)
					.collect(),
			})
		};
		Some(callers.into_iter().filter_map(call).collect())
	}

	pub fn calls_from(&self, item: &CallHierarchyItem) -> Option<Vec<CallHierarchyOutgoingCall>> {
		let caller = self.def_of_item(item)?;
		let full = self.names.decls.get(&caller)?.full;
		let mut callees: Vec<(Span, Vec<Span>)> = vec![];
		for name in self.names.in_file(caller.fid()) {
			let inside = full.contains(name.place.fid(), name.place.start().1);
			if !inside || name.place == name.def || !self.is_fun(name) {
				continue;
			}
			match callees.iter_mut().find(|(at, _)| *at == name.def) {
				Some((_, places)) => places.push(name.place),
				None => callees.push((name.def, vec![name.place])),
			}
		}
		let call = |(callee, places): (Span, Vec<Span>)| {
			Some(CallHierarchyOutgoingCall {
				to: self.call_item(callee)?,
				from_ranges: self
					.locations(&places)
					.into_iter()
					.map(|at| at.range)
					.collect(),
			})
		};
		Some(callees.into_iter().filter_map(call).collect())
	}

	fn is_fun(&self, name: &Name) -> bool {
		if let Some(decl) = self.names.decls.get(&name.def) {
			return matches!(decl.kind, DeclKind::Fun | DeclKind::Method);
		}
		matches!(self.val_of_name(name), Some(Val::Value(ty)) if matches!(self.ty(ty).kind, hir::TypeKind::Fun { .. }))
	}


	// Colors

	pub const TOKENS: &'static [SemanticTokenType] = &[
		SemanticTokenType::NAMESPACE,
		SemanticTokenType::TYPE,
		SemanticTokenType::STRUCT,
		SemanticTokenType::ENUM,
		SemanticTokenType::INTERFACE,
		SemanticTokenType::TYPE_PARAMETER,
		SemanticTokenType::PARAMETER,
		SemanticTokenType::VARIABLE,
		SemanticTokenType::PROPERTY,
		SemanticTokenType::ENUM_MEMBER,
		SemanticTokenType::FUNCTION,
		SemanticTokenType::METHOD,
	];
	pub const TOKEN_MODIFIERS: &'static [SemanticTokenModifier] = &[
		SemanticTokenModifier::DECLARATION,
		SemanticTokenModifier::DEFAULT_LIBRARY,
	];

	pub fn semantic_tokens(
		&self,
		text: &str,
		path: &Path,
		within: Option<Range>,
	) -> Option<Vec<SemanticToken>> {
		let page = self.page(path, text)?;
		let mut out = vec![];
		let mut last = Position::new(0, 0);
		for name in self.names.in_file(page.fid) {
			let (Some(range), Some(token)) = (page.range(name.place), self.token_of(name)) else {
				continue;
			};
			if within.is_some_and(|within| range.end < within.start || within.end < range.start) {
				continue;
			}
			let declared = name.place == name.def;
			let library = !self.names.files.contains(&name.def.fid());
			let same_line = range.start.line == last.line;
			out.push(SemanticToken {
				delta_line: range.start.line - last.line,
				delta_start: range.start.character - if same_line { last.character } else { 0 },
				length: range.end.character - range.start.character,
				token_type: Self::TOKENS.iter().position(|it| *it == token).unwrap() as u32,
				token_modifiers_bitset: declared as u32 | (library as u32) << 1,
			});
			last = range.start;
		}
		Some(out)
	}

	fn token_of(&self, name: &Name) -> Option<SemanticTokenType> {
		if let Some(decl) = self.names.decls.get(&name.def) {
			return Some(match decl.kind {
				DeclKind::Module | DeclKind::ModuleFile => SemanticTokenType::NAMESPACE,
				DeclKind::Struct => SemanticTokenType::STRUCT,
				DeclKind::Enum | DeclKind::Variant => SemanticTokenType::ENUM,
				DeclKind::Trait => SemanticTokenType::INTERFACE,
				DeclKind::Alias | DeclKind::AssocType => SemanticTokenType::TYPE,
				DeclKind::Fun => SemanticTokenType::FUNCTION,
				DeclKind::Method => SemanticTokenType::METHOD,
				DeclKind::Global | DeclKind::Local => SemanticTokenType::VARIABLE,
				DeclKind::Field => SemanticTokenType::PROPERTY,
				DeclKind::Case => SemanticTokenType::ENUM_MEMBER,
				DeclKind::TypeParam => SemanticTokenType::TYPE_PARAMETER,
				DeclKind::ValueParam | DeclKind::Param => SemanticTokenType::PARAMETER,
				DeclKind::Impl => return None,
			});
		}
		let Some(val) = self.val_of_name(name) else {
			// Another crate, or a module or an item of it.
			return self.imported_token(name);
		};
		Some(match val {
			Val::Type(ty) => match self.ty(ty).kind {
				hir::TypeKind::ItemStruct { .. } | hir::TypeKind::ItemTuple { .. } => {
					SemanticTokenType::STRUCT
				}
				hir::TypeKind::ItemEnum { .. }
				| hir::TypeKind::ItemFlag { .. }
				| hir::TypeKind::ItemVariant { .. } => SemanticTokenType::ENUM,
				hir::TypeKind::ItemTrait { .. } => SemanticTokenType::INTERFACE,
				_ => SemanticTokenType::TYPE,
			},
			Val::Value(ty) => match self.ty(ty).kind {
				hir::TypeKind::Fun {
					self_kind: Some(_), ..
				} => SemanticTokenType::METHOD,
				hir::TypeKind::Fun { .. } => SemanticTokenType::FUNCTION,
				_ => match name.used? {
					qwc_resolve::UseDef::Member(of, _) if !self.cases_of(of).is_empty() => {
						SemanticTokenType::ENUM_MEMBER
					}
					qwc_resolve::UseDef::Member(..) => SemanticTokenType::PROPERTY,
					_ => SemanticTokenType::VARIABLE,
				},
			},
		})
	}

	fn imported_token(&self, name: &Name) -> Option<SemanticTokenType> {
		match name.used {
			Some(qwc_resolve::UseDef::Node(id)) if id.kind() == hir::id::NodeKind::Item => {
				Some(SemanticTokenType::NAMESPACE)
			}
			None if !self.names.files.contains(&name.def.fid()) => Some(SemanticTokenType::NAMESPACE),
			_ => None,
		}
	}
}
