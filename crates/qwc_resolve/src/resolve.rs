// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{
	Applicability, Label, Message, Span,
	Status::{self, Success},
	Suggestion, Summary,
	msg::*,
	ret_err,
};
use qwc_ast as ast;
use qwc_hir::{self as hir, CID, Deps};
use qwc_string_interner::StrInterner;
use strsim::damerau_levenshtein;

use crate::{LocalScopeManager, Scope, ScopeKind, ScopeKindAst, ScopeKindHir, ScopeMap};


#[derive(Copy, Clone)]
pub struct LookupResult<'ast> {
	pub kind: ScopeKind,
	pub span: Span,
	pub in_scope: &'ast Scope,
}

impl<'ast> LookupResult<'ast> {
	pub fn get_k(self) -> (ScopeKind, &'ast Scope, Span) {
		(self.kind, self.in_scope, self.span)
	}
}


pub struct Resolver<'ast, 'loc, 'imod> {
	scp: &'ast ScopeMap,
	sin: &'ast StrInterner,
	current: &'ast Scope,
	loc: Option<&'loc LocalScopeManager>,

	ideps: &'imod Deps,
	imods: &'imod [CID],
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


impl<'ast, 'loc, 'imod> Resolver<'ast, 'loc, 'imod> {
	pub fn new(
		scp: &'ast ScopeMap,
		sin: &'ast StrInterner,
		current: &'ast Scope,
		ideps: &'imod Deps,
		imods: &'imod [CID],
	) -> Self {
		Self {
			scp,
			sin,
			current,
			loc: None,
			imods,
			ideps,
		}
	}

	pub fn with_locals(
		scp: &'ast ScopeMap,
		sin: &'ast StrInterner,
		current: &'ast Scope,
		ideps: &'imod Deps,
		imods: &'imod [CID],
		loc: Option<&'loc LocalScopeManager>,
	) -> Self {
		Self {
			scp,
			sin,
			current,
			loc,
			imods,
			ideps,
		}
	}


	pub fn lookup(&self, sum: &mut Summary, ident: ast::Ident) -> Status<LookupResult<'ast>> {
		self.lookup_in_scope(sum, ident, self.current)
	}

	pub fn resolve_path(
		&self,
		sum: &mut Summary,
		segments: &[ast::Ident],
	) -> Status<LookupResult<'ast>> {
		self.resolve_path_in_scope(sum, segments, self.current)
	}

	pub fn resolve_path_in_scope(
		&self,
		sum: &mut Summary,
		segments: &[ast::Ident],
		scope: &'ast Scope,
	) -> Status<LookupResult<'ast>> {
		if segments.is_empty() {
			unreachable!()
		}

		// İlk segmenti ara
		let current_target = self.lookup_in_scope(sum, segments[0], scope)?;

		self.resolve_from_target(sum, current_target, segments[0], &segments[1..])
	}

	pub fn resolve_from_target(
		&self,
		sum: &mut Summary,
		mut current_target: LookupResult<'ast>,
		mut prev_seg: ast::Ident,
		remaining: &[ast::Ident],
	) -> Status<LookupResult<'ast>> {
		// Kalan segmentleri eklemeli ara
		for &seg in remaining {
			match current_target.kind {
				ScopeKind::Ast(ScopeKindAst::Module(id)) => {
					let me_scope = self.scp.get(&id.to_any()).unwrap();

					let finded = match me_scope.get(&seg.sid()) {
						Some(v) => v,
						None => {
							let sugg = {
								let mut pool = vec![];

								for (&id, &(_, s)) in &me_scope.map {
									pool.push((self.sin.str(id), s));
								}

								find_did_you_mean(self.sin.str(seg.sid()), &pool).map(|(str, span)| {
									Suggestion::new(
										DID_YOU_MEAN.args(&[str]),
										Applicability::MaybeIncorrect,
										str.to_string(),
										Label::new(seg, YOU_SAID.args(&[self.sin.str(seg.sid())])),
									) + Label::new(span, X_DEFINED_HERE.args(&[str]))
								})
							};

							ret_err!(
								sum,
								Message::error(
									NOT_FOUND_IN_SCOPE.args(&[self.sin.str(seg.sid()), self.sin.str(prev_seg.sid())]),
									Label::new_pos(seg)
								) + Label::new(
									current_target.span,
									X_DEFINED_HERE.args(&[self.sin.str(prev_seg.sid())])
								) + sugg
							);
						}
					};

					if !self.scp.sees(self.current, me_scope, &seg.sid()) {
						let name = self.sin.str(seg.sid());
						ret_err!(
							sum,
							Message::error(X_IS_PRIVATE.args(&[name]), Label::new_pos(seg))
								+ Label::new(finded.1, X_DEFINED_HERE.args(&[name]))
						);
					}

					current_target = LookupResult {
						kind: finded.0,
						span: finded.1,
						in_scope: me_scope,
					};
				}

				ScopeKind::Hir(ScopeKindHir::Module(item_id)) => {
					let krate = self.ideps.get(item_id.cid());
					let item: &hir::Item = krate.get(item_id);
					let rng = match item.kind {
						hir::ItemKind::RootNS { rng } | hir::ItemKind::NameSpace { rng, .. } => rng,
						_ => {
							ret_err!(
								sum,
								Message::error(
									NOT_FOUND_IN_SCOPE.args(&[self.sin.str(seg.sid()), self.sin.str(prev_seg.sid())]),
									Label::new_pos(seg)
								)
							);
						}
					};

					let mut found = None;
					for id in krate.extra_get(rng) {
						let it = krate.get(id);
						match it.kind {
							hir::ItemKind::NameSpace { .. } if it.name == Some(seg.sid()) => {
								found = Some(ScopeKind::Hir(ScopeKindHir::Module(id)));
								break;
							}
							hir::ItemKind::Using { kind } if it.name == Some(seg.sid()) => {
								found = Some(ScopeKind::Hir(ScopeKindHir::Type(kind)));
								break;
							}
							hir::ItemKind::Variable { kind, .. } | hir::ItemKind::Function { kind, .. }
								if it.name == Some(seg.sid()) =>
							{
								found = Some(ScopeKind::Hir(ScopeKindHir::Expr(id, kind)));
								break;
							}
							hir::ItemKind::GenericNS { rng: grng, .. } => {
								for gid in krate.extra_get(grng) {
									let git = krate.get(gid);
									if let hir::ItemKind::Using { kind } = git.kind
										&& git.name == Some(seg.sid())
									{
										found = Some(ScopeKind::Hir(ScopeKindHir::GenericType(id, kind)));
										break;
									}
									if let hir::ItemKind::Function { kind, .. } = git.kind
										&& git.name == Some(seg.sid())
									{
										found = Some(ScopeKind::Hir(ScopeKindHir::GenericExpr(id, gid, kind)));
										break;
									}
								}
								if found.is_some() {
									break;
								}
							}
							_ => {}
						}
					}

					let next_kind = match found {
						Some(k) => k,
						None => {
							ret_err!(
								sum,
								Message::error(
									NOT_FOUND_IN_SCOPE.args(&[self.sin.str(seg.sid()), self.sin.str(prev_seg.sid())]),
									Label::new_pos(seg)
								) + Label::new(
									current_target.span,
									X_DEFINED_HERE.args(&[self.sin.str(prev_seg.sid())])
								)
							);
						}
					};

					current_target = LookupResult {
						kind: next_kind,
						span: seg.into(),
						in_scope: current_target.in_scope,
					};
				}

				_ => {
					ret_err!(
						sum,
						Message::error(
							NOT_FOUND_IN_SCOPE.args(&[self.sin.str(seg.sid()), self.sin.str(prev_seg.sid())]),
							Label::new_pos(seg)
						)
					);
				}
			}
			prev_seg = seg;
		}

		Success(current_target)
	}


	fn lookup_in_scope(
		&self,
		sum: &mut Summary,
		ident: ast::Ident,
		scope: &'ast Scope,
	) -> Status<LookupResult<'ast>> {
		// Local scope check (only when searching the starting/current scope)
		if std::ptr::eq(scope, self.current)
			&& let Some(loc) = self.loc
			&& let Some(local_id) = loc.lookup(&ident.sid())
		{
			let local = loc.get_local(local_id);
			return Success(LookupResult {
				kind: ScopeKind::Ast(ScopeKindAst::Local(local_id)),
				in_scope: scope,
				span: local.span,
			});
		}

		// Yerel Kapsam
		if let Some(&(kind, span)) = scope.get(&ident.sid()) {
			return Success(LookupResult {
				kind,
				in_scope: scope,
				span,
			});
		}

		// Üst Kapsam Fallback
		if let Some(parent_id) = scope.parent {
			let parent = self.scp.get(&parent_id).unwrap();

			return self.lookup_in_scope(sum, ident, parent);
		}

		// Dış Bağımlılıklar Fallback
		for &cid in self.imods {
			let krate = self.ideps.get(cid);
			if let Some(root_id) = krate.root() {
				let root_item = krate.get(root_id);
				let crate_sid = match krate.get(root_item.path) {
					hir::DefPath::Root(crate_sid) => Some(*crate_sid),
					_ => root_item.name,
				};
				if crate_sid == Some(ident.sid()) {
					return Success(LookupResult {
						kind: ScopeKind::Hir(ScopeKindHir::Module(root_id)),
						in_scope: scope,
						span: ident.into(),
					});
				}
			}
		}

		// Suggestion
		let sugg = {
			let mut pool = vec![];

			if let Some(loc) = self.loc {
				for local in loc.locals() {
					pool.push((self.sin.str(local.name), local.span));
				}
			}

			let mut cur_opt = Some(self.current);
			while let Some(cur) = cur_opt {
				for (&id, &(_, s)) in &cur.map {
					pool.push((self.sin.str(id), s));
				}
				cur_opt = cur.parent.and_then(|pid| self.scp.get(&pid));
			}

			for &cid in self.imods {
				let krate = self.ideps.get(cid);
				if let Some(root_id) = krate.root() {
					let root_item = krate.get(root_id);
					let crate_sid = match krate.get(root_item.path) {
						hir::DefPath::Root(crate_sid) => Some(*crate_sid),
						_ => root_item.name,
					};
					if let Some(crate_sid) = crate_sid {
						pool.push((self.sin.str(crate_sid), ident.into()));
					}
				}
			}

			find_did_you_mean(self.sin.str(ident.sid()), &pool).map(|(str, span)| {
				Suggestion::new(
					DID_YOU_MEAN.args(&[str]),
					Applicability::MaybeIncorrect,
					str.to_string(),
					Label::new(ident, YOU_SAID.args(&[self.sin.str(ident.sid())])),
				) + Label::new(span, X_DEFINED_HERE.args(&[str]))
			})
		};

		// Hiçbir yerde bulunamadı
		ret_err!(
			sum,
			Message::error(
				CANNOT_FIND_X_IN_SCOPE.args(&[self.sin.str(ident.sid())]),
				Label::new_pos(ident)
			) + sugg
		)
	}
}
