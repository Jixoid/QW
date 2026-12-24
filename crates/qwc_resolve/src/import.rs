// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast::{AnyId, Ident, ItemKind, Krate, ThingId, ThingKind, TypeKind};
use qwc_diagnostic::{Applicability, Label, Message, Span, Suggestion, Summary, msg::*};
use qwc_string_interner::{Sid, StrInterner};
use strsim::damerau_levenshtein;

use crate::{
	ExportKind, Imod, ImportDef, ImportSegment, ImportStatus, InsertResult, Scope, ScopeKind,
	ScopeKindAst, ScopeKindHir, ScopeMap,
};


pub fn resolve_imports(
	scp: &mut ScopeMap,
	cre: &Krate,
	sin: &mut StrInterner,
	imods: &[Imod<'_>],
	sum: &mut Summary,
) {
	let root_id = match cre.root() {
		Some(id) => id.to_any(),
		None => return,
	};

	ImportResolver {
		sin,
		cre,
		root_id,
		imods,
	}
	.resolve(scp, sum);
}


struct ImportResolver<'a, 'imod> {
	sin: &'a mut StrInterner,
	cre: &'a Krate,
	root_id: AnyId,
	imods: &'a [Imod<'imod>],
}

enum ResolveResult {
	Specific {
		name: Sid,
		kind: ScopeKind,
		span: Span,
	},
	Glob {
		items: Vec<(Sid, ScopeKind, Span)>,
		is_fully_solved: bool,
	},
	Pending,
	Failed,
}

enum ImportAction {
	BindSpecific {
		scope_id: AnyId,
		import_idx: usize,
		name: Sid,
		kind: ScopeKind,
		span: Span,
	},
	BindGlob {
		scope_id: AnyId,
		import_idx: usize,
		items: Vec<(Sid, ScopeKind, Span)>,
		is_fully_solved: bool,
	},
}


fn find_did_you_mean<'a, S: Copy>(
	input: &str,
	candidates: &[(&'a str, S)],
) -> Option<(&'a str, S)> {
	let max_distance = (input.chars().count() / 3).max(1);

	candidates
		.iter()
		.map(|&(candidate, span)| ((candidate, span), damerau_levenshtein(input, candidate)))
		.filter(|&(_, dist)| dist <= max_distance)
		.min_by_key(|&(_, dist)| dist)
		.map(|(matched, _)| matched)
}

impl<'a, 'imod> ImportResolver<'a, 'imod> {
	fn resolve(&mut self, scp: &mut ScopeMap, sum: &mut Summary) {
		let scope_ids: Vec<AnyId> = scp.map.keys().copied().collect();
		let mut progress = true;
		let mut pass = 0;
		const MAX_PASSES: usize = 256;

		while progress && pass < MAX_PASSES {
			progress = false;
			pass += 1;

			let mut actions = Vec::new();

			for &scope_id in &scope_ids {
				let scope = match scp.get(&scope_id) {
					Some(s) => s,
					None => continue,
				};

				for (idx, import) in scope.import.iter().enumerate() {
					if import.is_solved() {
						continue;
					}

					match self.try_resolve_import(scp, scope_id, import) {
						ResolveResult::Specific { name, kind, span } => {
							actions.push(ImportAction::BindSpecific {
								scope_id,
								import_idx: idx,
								name,
								kind,
								span,
							});
						}
						ResolveResult::Glob {
							items,
							is_fully_solved,
						} => {
							if !items.is_empty() || is_fully_solved {
								actions.push(ImportAction::BindGlob {
									scope_id,
									import_idx: idx,
									items,
									is_fully_solved,
								});
							}
						}
						ResolveResult::Pending => {}
						ResolveResult::Failed => {}
					}
				}
			}

			for action in actions {
				match action {
					ImportAction::BindSpecific {
						scope_id,
						import_idx,
						name,
						kind,
						span,
					} => {
						let scope = scp.get_mut(&scope_id).unwrap();
						let vis = scope.import[import_idx].vis;
						scope.hide_prelude(&name);
						match scope.insert_import(name, vis, kind, span) {
							InsertResult::Inserted => {
								progress = true;
								scope.import[import_idx].bound.push(name);
							}
							InsertResult::AlreadyPresentSame => {}
							InsertResult::Conflict(first_span) => {
								let import_span = scope.import[import_idx].span;
								sum.add(
									Message::error(DUPLICATE_IDENTIFIER, Label::new_pos(import_span))
										+ (Label::new(first_span, FIRST_DEFINITION_HERE)),
								);
							}
						}
						scope.import[import_idx].status = ImportStatus::Solved;
					}
					ImportAction::BindGlob {
						scope_id,
						import_idx,
						items,
						is_fully_solved,
					} => {
						let scope = scp.get_mut(&scope_id).unwrap();
						let written = !scope.import[import_idx].span.is_builtin();
						for (name, kind, span) in items {
							if written {
								scope.hide_prelude(&name);
							}
							if !scope.contains_key(&name) {
								scope.insert_import(name, scope.import[import_idx].vis, kind, span);
								scope.import[import_idx].bound.push(name);
								progress = true;
							}
						}
						if is_fully_solved {
							scope.import[import_idx].status = ImportStatus::Solved;
						}
					}
				}
			}
		}

		// Error reporting for any remaining unsolved imports
		for &scope_id in &scope_ids {
			let scope = scp.get(&scope_id).unwrap();
			for (idx, import) in scope.import.iter().enumerate() {
				if !import.is_solved() {
					self.report_unresolved_import(scp, scope_id, idx, sum);
				} else {
					self.report_private_import(scp, scope, scope_id, import, sum);
				}
			}
		}
	}

	/// The first name on the way of `import` that cannot be used where it stands.
	fn report_private_import(
		&self,
		scp: &ScopeMap,
		from: &Scope,
		from_id: AnyId,
		import: &ImportDef,
		sum: &mut Summary,
	) {
		let mut cur = from_id;
		for (idx, seg) in import.segments.iter().enumerate() {
			let kind = match *seg {
				ImportSegment::Crate => {
					cur = self.root_id;
					continue;
				}
				ImportSegment::Super => {
					let Some(parent) = scp.get(&cur).and_then(|scope| scope.parent) else {
						return;
					};
					cur = parent;
					continue;
				}
				ImportSegment::Name(name) if idx == 0 => {
					self.find_in_scope_or_ancestors(scp, from_id, name.sid())
				}
				ImportSegment::Name(name) => {
					let holder = scp.get(&cur).unwrap();
					let found = holder.get(&name.sid()).copied();
					if let Some((_, span)) = found
						&& !scp.sees(from, holder, &name.sid())
					{
						let name_str = self.sin.str(name.sid());
						sum.add(
							Message::error(X_IS_PRIVATE.args(&[name_str]), Label::new_pos(name))
								+ Label::new(span, X_DEFINED_HERE.args(&[name_str])),
						);
						return;
					}
					found
				}
			};
			let Some((ScopeKind::Ast(ScopeKindAst::Module(module)), _)) = kind else {
				return;
			};
			cur = module.to_any();
		}
	}

	fn find_in_scope_or_ancestors(
		&self,
		scp: &ScopeMap,
		start_scope_id: AnyId,
		sid: Sid,
	) -> Option<(ScopeKind, Span)> {
		let mut cur = Some(start_scope_id);
		while let Some(scope_id) = cur {
			if let Some(scope) = scp.get(&scope_id) {
				if let Some(&target) = scope.get(&sid) {
					return Some(target);
				}
				cur = scope.parent;
			} else {
				break;
			}
		}
		None
	}

	fn resolve_imod_import(
		&mut self,
		imod: &Imod<'_>,
		mut current_item: qwc_hir::ItemId,
		segments: &[ImportSegment],
		glob: bool,
		alias: Option<Ident>,
		span: Span,
	) -> ResolveResult {
		for (idx, seg) in segments.iter().enumerate() {
			let seg_ident = match seg {
				ImportSegment::Name(ident) => *ident,
				_ => return ResolveResult::Failed,
			};

			let is_last_segment = idx == segments.len() - 1;

			let exports = match imod.expmap.get(&current_item.to_any()) {
				Some(e) => e,
				None => return ResolveResult::Failed,
			};

			let seg_name = self.sin.str(seg_ident.sid());
			let export_kind = match exports.get(seg_name) {
				Some(k) => *k,
				None => return ResolveResult::Failed,
			};

			if is_last_segment && !glob {
				let hir_kind = ScopeKindHir::from(export_kind);
				return ResolveResult::Specific {
					name: alias.map_or(seg_ident.sid(), |alias| alias.sid()),
					kind: ScopeKind::Hir(hir_kind),
					span,
				};
			} else {
				match export_kind {
					ExportKind::NameSpace(sub_item) => {
						current_item = sub_item;
					}
					_ => {
						let kind = ScopeKind::Hir(export_kind.into());
						return self.of_type(kind, &segments[idx + 1..], glob, alias, span);
					}
				}
			}
		}

		if glob {
			let exports = match imod.expmap.get(&current_item.to_any()) {
				Some(e) => e,
				None => return ResolveResult::Failed,
			};

			let mut items = Vec::new();
			for (name_str, &export_kind) in exports.iter() {
				let hir_kind = ScopeKindHir::from(export_kind);
				let name_sid = self.sin.sid(name_str);
				items.push((name_sid, ScopeKind::Hir(hir_kind), span));
			}

			ResolveResult::Glob {
				items,
				is_fully_solved: true,
			}
		} else {
			ResolveResult::Specific {
				name: imod.name,
				kind: ScopeKind::Hir(ScopeKindHir::Module(current_item)),
				span,
			}
		}
	}

	/// The cases of the type `kind`, an `enum`, `flags` or `variant`.
	fn members(&mut self, kind: ScopeKind) -> Option<Vec<(Sid, ScopeKind)>> {
		match kind {
			ScopeKind::Ast(kind) => {
				let (item, of, ty) = match kind {
					ScopeKindAst::Type(item) => match self.cre.get(item).kind {
						ItemKind::ItemTy(ty) => (item, None, ty),
						_ => return None,
					},
					ScopeKindAst::GenericType(item, ty) => (item, Some(ty), ty),
					_ => return None,
				};
				let (TypeKind::Enum { fields, .. }
				| TypeKind::Flags { fields, .. }
				| TypeKind::Variant { fields, .. }) = self.cre.get(ty).kind
				else {
					return None;
				};
				let case = |id: ThingId| {
					let name = match self.cre.get(id).kind {
						ThingKind::Name(name)
						| ThingKind::NamedExpr(name, _)
						| ThingKind::NamedExprList(name, _)
						| ThingKind::NamedType(name, _)
						| ThingKind::NamedTypeList(name, _) => name.sid(),
						_ => return None,
					};
					Some((name, ScopeKind::Ast(ScopeKindAst::Member(item, of, name))))
				};
				Some(self.cre.extra_get(fields).filter_map(case).collect())
			}
			ScopeKind::Hir(kind) => {
				let (of, ty) = match kind {
					ScopeKindHir::Type(ty) => (None, ty),
					ScopeKindHir::GenericType(generic, ty) => (Some(generic), ty),
					_ => return None,
				};
				let holder = self.imods.iter().find(|im| im.expmap.cid() == ty.cid())?;
				let names = holder.expmap.members(ty)?.iter().enumerate();
				let case = |(idx, name): (usize, &String)| {
					let kind = ScopeKindHir::Member(of, ty, idx as u32);
					(self.sin.sid(name), ScopeKind::Hir(kind))
				};
				Some(names.map(case).collect())
			}
		}
	}

	/// What a `use` that goes on after the type `kind` names: `use Color::Red;`, `use Color::*;`.
	fn of_type(
		&mut self,
		kind: ScopeKind,
		rest: &[ImportSegment],
		glob: bool,
		alias: Option<Ident>,
		span: Span,
	) -> ResolveResult {
		let Some(members) = self.members(kind) else {
			return ResolveResult::Failed;
		};
		match *rest {
			[] if glob => ResolveResult::Glob {
				items: (members.into_iter())
					.map(|(name, kind)| (name, kind, span))
					.collect(),
				is_fully_solved: true,
			},
			[ImportSegment::Name(name)] if !glob => {
				let found = members.into_iter().find(|(sid, _)| *sid == name.sid());
				found.map_or(ResolveResult::Failed, |(sid, kind)| {
					ResolveResult::Specific {
						name: alias.map_or(sid, |alias| alias.sid()),
						kind,
						span,
					}
				})
			}
			_ => ResolveResult::Failed,
		}
	}

	/// Reports the `use` of a case that the type `kind`, written `of`, does not have.
	fn report_member(
		&mut self,
		kind: ScopeKind,
		of: Ident,
		rest: &[ImportSegment],
		sum: &mut Summary,
	) -> bool {
		let Some(members) = self.members(kind) else {
			return false;
		};
		let Some(&ImportSegment::Name(name)) = rest.first() else {
			return false;
		};
		let (input, of) = (self.sin.str(name.sid()), self.sin.str(of.sid()));
		let pool: Vec<_> = (members.iter())
			.map(|&(sid, _)| (self.sin.str(sid), ()))
			.collect();
		let sugg = find_did_you_mean(input, &pool).map(|(matched, _)| {
			Suggestion::new(
				DID_YOU_MEAN.args(&[matched]),
				Applicability::MaybeIncorrect,
				matched.to_string(),
				Label::new(name, YOU_SAID.args(&[input])),
			)
		});
		sum.add(Message::error(NOT_FOUND_IN_SCOPE.args(&[input, of]), Label::new_pos(name)) + sugg);
		true
	}

	fn try_resolve_import(
		&mut self,
		scp: &ScopeMap,
		importing_scope_id: AnyId,
		import: &ImportDef,
	) -> ResolveResult {
		if import.segments.is_empty() {
			return ResolveResult::Failed;
		}

		let first_seg = import.segments[0];
		let mut next_seg_idx = 1;

		let cur_scope_id = match first_seg {
			ImportSegment::Crate => self.root_id,
			ImportSegment::Super => {
				let mut cur = match scp.get(&importing_scope_id).and_then(|s| s.parent) {
					Some(p) => p,
					None => return ResolveResult::Failed,
				};

				while next_seg_idx < import.segments.len() {
					if let ImportSegment::Super = import.segments[next_seg_idx] {
						match scp.get(&cur).and_then(|s| s.parent) {
							Some(p) => cur = p,
							None => return ResolveResult::Failed,
						}
						next_seg_idx += 1;
					} else {
						break;
					}
				}
				cur
			}
			ImportSegment::Name(first_ident) => {
				let first_target =
					self.find_in_scope_or_ancestors(scp, importing_scope_id, first_ident.sid());
				let (kind, span) = match first_target {
					Some(t) => t,
					None => {
						// Check if first_ident is an imod!
						if let Some(imod) = self.imods.iter().find(|im| im.name == first_ident.sid()) {
							let root_id = match imod.expmap.root() {
								Some(r) => r,
								None => return ResolveResult::Failed,
							};
							return self.resolve_imod_import(
								imod,
								root_id,
								&import.segments[1..],
								import.glob,
								import.alias,
								import.span,
							);
						}
						return ResolveResult::Pending;
					}
				};

				if next_seg_idx == import.segments.len() {
					if import.glob {
						match kind {
							ScopeKind::Ast(ScopeKindAst::Module(mod_id)) => mod_id.to_any(),
							ScopeKind::Hir(ScopeKindHir::Module(item_id)) => {
								if let Some(imod) = self
									.imods
									.iter()
									.find(|im| im.expmap.cid() == item_id.cid())
								{
									return self.resolve_imod_import(
										imod,
										item_id,
										&[],
										true,
										import.alias,
										import.span,
									);
								}
								return ResolveResult::Failed;
							}
							_ => return self.of_type(kind, &[], true, import.alias, import.span),
						}
					} else {
						return ResolveResult::Specific {
							name: import.alias.map_or(first_ident.sid(), |alias| alias.sid()),
							kind,
							span,
						};
					}
				} else {
					match kind {
						ScopeKind::Ast(ScopeKindAst::Module(mod_id)) => mod_id.to_any(),
						ScopeKind::Hir(ScopeKindHir::Module(item_id)) => {
							if let Some(imod) = self
								.imods
								.iter()
								.find(|im| im.expmap.cid() == item_id.cid())
							{
								return self.resolve_imod_import(
									imod,
									item_id,
									&import.segments[1..],
									import.glob,
									import.alias,
									import.span,
								);
							}
							return ResolveResult::Failed;
						}
						_ => {
							let rest = &import.segments[next_seg_idx..];
							return self.of_type(kind, rest, import.glob, import.alias, import.span);
						}
					}
				}
			}
		};

		let mut current_scope_id = cur_scope_id;

		for (idx, seg) in import.segments[next_seg_idx..].iter().enumerate() {
			let seg_ident = match seg {
				ImportSegment::Name(ident) => *ident,
				_ => return ResolveResult::Failed,
			};

			let is_last_segment = (next_seg_idx + idx) == (import.segments.len() - 1);

			let scope = match scp.get(&current_scope_id) {
				Some(s) => s,
				None => return ResolveResult::Pending,
			};

			match scope.get(&seg_ident.sid()) {
				Some(&(item_kind, item_span)) => {
					if is_last_segment && !import.glob {
						return ResolveResult::Specific {
							name: import.alias.map_or(seg_ident.sid(), |alias| alias.sid()),
							kind: item_kind,
							span: item_span,
						};
					} else {
						match item_kind {
							ScopeKind::Ast(ScopeKindAst::Module(sub_mod_id)) => {
								current_scope_id = sub_mod_id.to_any();
							}
							ScopeKind::Hir(ScopeKindHir::Module(item_id)) => {
								if let Some(imod) = self
									.imods
									.iter()
									.find(|im| im.expmap.cid() == item_id.cid())
								{
									let remaining = &import.segments[(next_seg_idx + idx + 1)..];
									return self.resolve_imod_import(
										imod,
										item_id,
										remaining,
										import.glob,
										import.alias,
										import.span,
									);
								}
								return ResolveResult::Failed;
							}
							_ => {
								let rest = &import.segments[(next_seg_idx + idx + 1)..];
								return self.of_type(item_kind, rest, import.glob, import.alias, import.span);
							}
						}
					}
				}
				None => {
					return ResolveResult::Pending;
				}
			}
		}

		if import.glob {
			let target_scope = match scp.get(&current_scope_id) {
				Some(s) => s,
				None => return ResolveResult::Pending,
			};

			let mut items = Vec::new();
			let from = scp.get(&importing_scope_id).unwrap();
			for (&name_sid, &(item_kind, item_span)) in target_scope.iter() {
				if scp.sees(from, target_scope, &name_sid) {
					items.push((name_sid, item_kind, item_span));
				}
			}

			let is_fully_solved = target_scope.import.iter().all(|imp| imp.is_solved());

			ResolveResult::Glob {
				items,
				is_fully_solved,
			}
		} else {
			ResolveResult::Pending
		}
	}

	fn report_unresolved_imod_import(
		&mut self,
		imod: &Imod<'_>,
		segments: &[ImportSegment],
		glob: bool,
		sum: &mut Summary,
	) {
		let mut current_item = match imod.expmap.root() {
			Some(r) => r,
			None => return,
		};

		for (idx, seg) in segments.iter().enumerate() {
			let seg_ident = match seg {
				ImportSegment::Name(ident) => *ident,
				_ => return,
			};

			let is_last_segment = idx == segments.len() - 1;

			let exports = match imod.expmap.get(&current_item.to_any()) {
				Some(e) => e,
				None => return,
			};

			let seg_name = self.sin.str(seg_ident.sid());
			match exports.get(seg_name) {
				Some(&export_kind) => {
					if is_last_segment {
						if glob {
							match export_kind {
								ExportKind::NameSpace(_) => {}
								_ => {
									sum.add(Message::error(
										EXPECTED_MODULE_FOR_GLOB,
										Label::new_pos(seg_ident),
									));
									return;
								}
							}
						}
					} else {
						match export_kind {
							ExportKind::NameSpace(sub_item) => {
								current_item = sub_item;
							}
							_ => {
								let kind = ScopeKind::Hir(export_kind.into());
								if !self.report_member(kind, seg_ident, &segments[idx + 1..], sum) {
									sum.add(Message::error(
										EXPECTED_MODULE_IN_PATH,
										Label::new_pos(seg_ident),
									));
								}
								return;
							}
						}
					}
				}
				None => {
					let mut pool = Vec::new();
					for (name_str, _) in exports.iter() {
						pool.push((name_str.as_str(), ()));
					}
					let input = self.sin.str(seg_ident.sid());
					let sugg = find_did_you_mean(input, &pool).map(|(matched, _)| {
						Suggestion::new(
							DID_YOU_MEAN.args(&[matched]),
							Applicability::MaybeIncorrect,
							matched.to_string(),
							Label::new(seg_ident, YOU_SAID.args(&[input])),
						)
					});

					sum.add(
						Message::error(
							CANNOT_FIND_X_IN_SCOPE.args(&[self.sin.str(seg_ident.sid())]),
							Label::new_pos(seg_ident),
						) + sugg,
					);
					return;
				}
			}
		}
	}

	fn report_unresolved_import(
		&mut self,
		scp: &ScopeMap,
		importing_scope_id: AnyId,
		import_idx: usize,
		sum: &mut Summary,
	) {
		let scope = scp.get(&importing_scope_id).unwrap();
		let import = &scope.import[import_idx];

		if import.segments.is_empty() {
			sum.add(Message::error(
				EMPTY_IMPORT_PATH,
				Label::new_pos(import.span),
			));
			return;
		}

		let mut next_seg_idx = 1;
		let cur_scope_id = match import.segments[0] {
			ImportSegment::Crate => self.root_id,
			ImportSegment::Super => {
				let mut cur = match scp.get(&importing_scope_id).and_then(|s| s.parent) {
					Some(p) => p,
					None => {
						sum.add(Message::error(
							CANNOT_USE_SUPER_AT_ROOT,
							Label::new_pos(import.span),
						));
						return;
					}
				};

				while next_seg_idx < import.segments.len() {
					if let ImportSegment::Super = import.segments[next_seg_idx] {
						match scp.get(&cur).and_then(|s| s.parent) {
							Some(p) => cur = p,
							None => {
								sum.add(Message::error(
									CANNOT_USE_SUPER_AT_ROOT,
									Label::new_pos(import.span),
								));
								return;
							}
						}
						next_seg_idx += 1;
					} else {
						break;
					}
				}
				cur
			}
			ImportSegment::Name(first_ident) => {
				if let Some(imod) = self.imods.iter().find(|im| im.name == first_ident.sid()) {
					self.report_unresolved_imod_import(imod, &import.segments[1..], import.glob, sum);
					return;
				}

				match self.find_in_scope_or_ancestors(scp, importing_scope_id, first_ident.sid()) {
					Some((item, _)) => match item {
						ScopeKind::Ast(kind) => {
							if next_seg_idx == import.segments.len() {
								if import.glob {
									match kind {
										ScopeKindAst::Module(mod_id) => mod_id.to_any(),
										_ => {
											sum.add(Message::error(
												EXPECTED_MODULE_FOR_GLOB,
												Label::new_pos(first_ident),
											));
											return;
										}
									}
								} else {
									return;
								}
							} else {
								match kind {
									ScopeKindAst::Module(mod_id) => mod_id.to_any(),
									_ => {
										let rest = &import.segments[next_seg_idx..];
										if !self.report_member(item, first_ident, rest, sum) {
											sum.add(Message::error(
												EXPECTED_MODULE_IN_PATH,
												Label::new_pos(first_ident),
											));
										}
										return;
									}
								}
							}
						}
						ScopeKind::Hir(kind) => {
							if let ScopeKindHir::Module(item_id) = kind
								&& let Some(imod) = self
									.imods
									.iter()
									.find(|im| im.expmap.cid() == item_id.cid())
							{
								let mut cur = item_id;
								for seg in &import.segments[next_seg_idx..] {
									if let ImportSegment::Name(id) = seg
										&& let Some(exp) = imod.expmap.get(&cur.to_any())
									{
										let seg_name = self.sin.str(id.sid());
										if let Some(&ExportKind::NameSpace(ns)) = exp.get(seg_name) {
											cur = ns;
											continue;
										} else {
											sum.add(Message::error(
												NOT_FOUND_IN_SCOPE.args(&[seg_name, "module"]),
												Label::new_pos(*id),
											));
											return;
										}
									}
								}
							}
							sum.add(Message::error(
								CANNOT_FIND_X_IN_SCOPE.args(&[self.sin.str(first_ident.sid())]),
								Label::new_pos(import.span),
							));
							return;
						}
					},
					None => {
						let sugg = self.build_suggestion(scp, importing_scope_id, first_ident);
						sum.add(
							Message::error(
								CANNOT_FIND_X_IN_SCOPE.args(&[self.sin.str(first_ident.sid())]),
								Label::new_pos(first_ident),
							) + sugg,
						);
						return;
					}
				}
			}
		};

		let mut current_scope_id = cur_scope_id;

		for (idx, seg) in import.segments[next_seg_idx..].iter().enumerate() {
			let seg_ident = match seg {
				ImportSegment::Name(ident) => *ident,
				_ => {
					sum.add(Message::error(
						UNKNOWN_USE_SEGMENT,
						Label::new_pos(import.span),
					));
					return;
				}
			};

			let is_last_segment = (next_seg_idx + idx) == (import.segments.len() - 1);

			let scope = match scp.get(&current_scope_id) {
				Some(s) => s,
				None => {
					sum.add(Message::error(
						MODULE_SCOPE_NOT_FOUND,
						Label::new_pos(seg_ident),
					));
					return;
				}
			};

			match scope.get(&seg_ident.sid()) {
				Some(&(item_kind, _)) => {
					if is_last_segment {
						if import.glob {
							match item_kind {
								ScopeKind::Ast(ScopeKindAst::Module(_))
								| ScopeKind::Hir(ScopeKindHir::Module(..)) => {}
								_ => {
									sum.add(Message::error(
										EXPECTED_MODULE_FOR_GLOB,
										Label::new_pos(seg_ident),
									));
									return;
								}
							}
						}
					} else {
						match item_kind {
							ScopeKind::Ast(ScopeKindAst::Module(sub_mod_id)) => {
								current_scope_id = sub_mod_id.to_any();
							}
							ScopeKind::Hir(..) => {
								return;
							}
							_ => {
								let rest = &import.segments[(next_seg_idx + idx + 1)..];
								if !self.report_member(item_kind, seg_ident, rest, sum) {
									sum.add(Message::error(
										EXPECTED_MODULE_IN_PATH,
										Label::new_pos(seg_ident),
									));
								}
								return;
							}
						}
					}
				}
				None => {
					let sugg = self.build_suggestion(scp, current_scope_id, seg_ident);
					sum.add(
						Message::error(
							NOT_FOUND_IN_SCOPE.args(&[self.sin.str(seg_ident.sid()), "module"]),
							Label::new_pos(seg_ident),
						) + sugg,
					);
					return;
				}
			}
		}

		// Fallback: cyclic or otherwise unresolvable import must never fail silently
		sum.add(Message::error(
			CANNOT_FIND_X_IN_SCOPE.args(&["import"]),
			Label::new_pos(import.span),
		));
	}

	fn build_suggestion(&self, scp: &ScopeMap, scope_id: AnyId, ident: Ident) -> Option<Suggestion> {
		let scope = scp.get(&scope_id)?;
		let mut pool = Vec::new();
		for (&sid, &(_, span)) in scope.iter() {
			pool.push((self.sin.str(sid), span));
		}

		let input = self.sin.str(ident.sid());
		find_did_you_mean(input, &pool).map(|(matched, span)| {
			Suggestion::new(
				DID_YOU_MEAN.args(&[matched]),
				Applicability::MaybeIncorrect,
				matched.to_string(),
				Label::new(ident, YOU_SAID.args(&[input])),
			) + Label::new(span, X_DEFINED_HERE.args(&[matched]))
		})
	}
}
