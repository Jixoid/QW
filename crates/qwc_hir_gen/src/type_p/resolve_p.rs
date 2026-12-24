// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use itertools::Itertools;
use qwc_diagnostic::{Label, Message, Span, Status, Summary, msg::*, ret_err};
use qwc_resolve::{LookupResult, Resolver};
use qwc_ast::{self as ast, Ident};
use qwc_hir::{self as hir, PushOkApi, TypeAttr};
use qwc_resolve as resolve;

use crate::{Ctx, ctx, ItemLow, TypeLow, type_p::int_p::IntWidth};


// Resolve
pub fn low_nick(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Type,
	ident: Ident,
) -> Status<hir::TypeId> {
	let resolver = Resolver::new(ctx.scp, ctx.sin, ctx.lscp, ctx.ideps, ctx.imods);
	if let Some((bits, signed)) = IntWidth::parse(ident.str(ctx.far))
		&& resolver.lookup(&mut Summary::new(), ident).is_fail()
	{
		return IntWidth::ty(ctx, sum, bits, signed, it.pos);
	}
	let (kind, lscp, _) = resolver.lookup(sum, ident)?.get_k();
	low_resolved(ctx, sum, it, kind, lscp)
}

pub fn low_path(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Type,
	rng: ast::TypeRng,
) -> Status<hir::TypeId> {
	let ids = ctx.src.extra_get(rng).collect_vec();
	if ids.is_empty() {
		unreachable!()
	}

	let first = ctx.src.get(ids[0]);

	if let ast::TypeKind::SelfT = first.kind {
		let self_ty = match ctx.cmap.self_ty.last() {
			Some(&v) => v,
			None => ret_err!(
				sum,
				Message::error(
					SELF_TYPE_IS_ONLY_ALLOWED_IN_ASSOCIATED_CONTEXT,
					Label::new_pos(first.pos)
				)
			),
		};

		if ids.len() == 1 {
			return Status::Success(self_ty);
		}

		let mut segments = vec![];
		for &id in &ids[1..] {
			let item = ctx.src.get(id);
			match item.kind {
				ast::TypeKind::Nick(ident) => segments.push(ident),
				ast::TypeKind::SelfT => ret_err!(
					sum,
					Message::error(
						X_IN_PATHS_CAN_ONLY_BE_USED_IN_START_POSITION.args(&["Self"]),
						Label::new_pos(item.pos)
					)
				),
				_ => ret_err!(
					sum,
					Message::fatal_pos(
						ICE_UNREACHABLE,
						Label::new(
							item.pos,
							ICE_EXPECTED_BUT_FOUND.args(&["Nick", &format!("{:#?}", item.kind)])
						)
					)
				),
			}
		}

		let first_seg = segments[0];
		let (kind, span) = match ctx.lscp.get(&first_seg.sid()) {
			Some(&(kind, span)) => (kind, span),
			None => {
				// An associated type of a trait that this one requires.
				if segments.len() == 1
					&& let Some(ty) = crate::Bounds::assoc_named(ctx, sum, self_ty, first_seg)?
				{
					return Status::Success(ty);
				}
				ret_err!(
					sum,
					Message::error(
						NOT_FOUND_IN_SCOPE.args(&[ctx.sin.str(first_seg.sid()), "Self"]),
						Label::new_pos(first_seg)
					)
				);
			}
		};

		let target = LookupResult {
			kind,
			span,
			in_scope: ctx.lscp,
		};

		let (final_target, lscp) = if segments.len() > 1 {
			let resolver = Resolver::new(ctx.scp, ctx.sin, ctx.lscp, ctx.ideps, ctx.imods);
			let res = resolver.resolve_from_target(sum, target, first_seg, &segments[1..])?;
			(res.kind, res.in_scope)
		} else {
			(target.kind, target.in_scope)
		};

		return low_resolved_kind(ctx, sum, it.pos, final_target, lscp);
	}

	let mut segment = vec![];
	for &id in &ids {
		let item = ctx.src.get(id);
		match item.kind {
			ast::TypeKind::Nick(ident) => segment.push(ident),
			ast::TypeKind::SelfT => ret_err!(
				sum,
				Message::error(
					X_IN_PATHS_CAN_ONLY_BE_USED_IN_START_POSITION.args(&["Self"]),
					Label::new_pos(item.pos)
				)
			),
			_ => ret_err!(
				sum,
				Message::fatal_pos(
					ICE_UNREACHABLE,
					Label::new(
						item.pos,
						ICE_EXPECTED_BUT_FOUND.args(&["Nick", &format!("{:#?}", item.kind)])
					)
				)
			),
		}
	}

	if let Some(ty) = low_assoc_path(ctx, sum, it, &segment)? {
		return Status::Success(ty);
	}

	let (kind, lscp, _) = Resolver::new(ctx.scp, ctx.sin, ctx.lscp, ctx.ideps, ctx.imods)
		.resolve_path(sum, &segment)?
		.get_k();
	low_resolved(ctx, sum, it, kind, lscp)
}


/// `T::Out`: the start of the path names a type, the rest associated types.
fn low_assoc_path(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Type,
	segments: &[Ident],
) -> Status<Option<hir::TypeId>> {
	use resolve::{ScopeKind::*, ScopeKindAst, ScopeKindHir};

	let resolver = Resolver::new(ctx.scp, ctx.sin, ctx.lscp, ctx.ideps, ctx.imods);
	let start = (1..segments.len()).find_map(|len| {
		let found = resolver.resolve_path(&mut Summary::new(), &segments[..len]);
		let (kind, lscp, _) = found.ok()?.get_k();
		let is_type = matches!(
			kind,
			Ast(ScopeKindAst::Type(_) | ScopeKindAst::TypeParam(..) | ScopeKindAst::AssocType(..))
				| Hir(ScopeKindHir::Type(_))
		);
		is_type.then_some((len, kind, lscp))
	});
	let Some((len, kind, lscp)) = start else {
		return Status::Success(None);
	};

	let mut ty = low_resolved(ctx, sum, it, kind, lscp)?;
	for &name in &segments[len..] {
		let Some(found) = crate::Bounds::assoc_named(ctx, sum, ty, name)? else {
			ret_err!(
				sum,
				Message::error(
					NOT_FOUND_IN_SCOPE.args(&[name.str(ctx.far), &ctx.type_name(sum, ty)]),
					Label::new_pos(name)
				)
			);
		};
		ty = found;
	}
	Status::Success(Some(ty))
}


fn low_resolved(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Type,
	kind: resolve::ScopeKind,
	lscp: &resolve::Scope,
) -> Status<hir::TypeId> {
	low_resolved_kind(ctx, sum, it.pos, kind, lscp)
}

pub fn low_resolved_kind(
	ctx: &mut Ctx,
	sum: &mut Summary,
	pos: Span,
	kind: resolve::ScopeKind,
	lscp: &resolve::Scope,
) -> Status<hir::TypeId> {
	let ty = match kind {
		resolve::ScopeKind::Ast(ast_kind) => match ast_kind {
			resolve::ScopeKindAst::Type(item) => {
				if let ast::ItemKind::ItemTy(kind) = ctx.src.get(item).kind
					&& let Some(&open) = ctx.cmap.open_types.get(&kind)
				{
					return Status::Success(open);
				}
				let item = ItemLow::low(ctx!(lscp -> ctx), sum, item)?.unwrap();
				let hir::ItemKind::Using { kind } = ctx.get(item).kind else {
					unreachable!()
				};
				kind
			}

			resolve::ScopeKindAst::TypeParam(generic, idx, thing) => {
				let generic_hir = ItemLow::generic_header(ctx, sum, generic)?;
				if let Some((limit_generic, limit)) = ctx.cmap.default_param_limit
					&& limit_generic == generic_hir
					&& idx >= limit
				{
					let thing = ctx.src.get(thing);
					let (ast::ThingKind::Name(name)
					| ast::ThingKind::DefaultType(name, _)
					| ast::ThingKind::NamedType(name, _)) = thing.kind
					else {
						unreachable!()
					};
					ret_err!(
						sum,
						Message::error(
							GENERIC_DEFAULT_REFERS_TO_LATER_PARAMETER_X.args(&[name.str(ctx.far)]),
							Label::new_pos(pos)
						)
					);
				}
				ctx.tin.ty_generic_type(ctx.cre, generic_hir, idx)
			}

			resolve::ScopeKindAst::AssocType(idx, field) => {
				let field_obj = ctx.src.get(field);
				match field_obj.kind {
					ast::FieldKind::Type(Some(ty)) => {
						let lscp = lscp.parent.and_then(|p| ctx.scp.get(&p)).unwrap_or(lscp);
						TypeLow::low(ctx!(lscp -> ctx), sum, ty)?
					}

					ast::FieldKind::Type(None) => {
						let trait_ty = *ctx
							.cmap
							.current_trait
							.last()
							.expect("associated type outside trait");
						if let Some(&self_ty) = ctx.cmap.self_ty.last()
							&& let hir::TypeKind::GenericType { .. } = ctx.get(self_ty).kind
						{
							return Status::Success(crate::Bounds::project(ctx, sum, self_ty, trait_ty, idx));
						}
						hir::Type {
							kind: hir::TypeKind::AssociatedType { trait_ty, idx },
							layout: hir::Layout::DSAT,
							attr: TypeAttr::empty(),
						}
						.push(ctx.cre)
					}

					_ => unreachable!(),
				}
			}

			// Expr
			resolve::ScopeKindAst::Expr(..) => {
				ret_err!(
					sum,
					Message::error(
						EXPECTED_BUT_FOUND.args(&["type", "expr"]),
						Label::new_pos(pos)
					)
				)
			}

			// Module
			resolve::ScopeKindAst::Module(..) => {
				ret_err!(
					sum,
					Message::error(
						EXPECTED_BUT_FOUND.args(&["type", "module"]),
						Label::new_pos(pos)
					)
				)
			}

			resolve::ScopeKindAst::ExprParam(..) => {
				ret_err!(
					sum,
					Message::error(
						EXPECTED_BUT_FOUND.args(&["type", "expr"]),
						Label::new_pos(pos)
					)
				)
			}

			resolve::ScopeKindAst::GenericType(generic, kind) => {
				let generic_item = ItemLow::generic_header(ctx, sum, generic)?;
				let known = ctx.cmap.cache_type.get(&kind);
				let kind = match known.or_else(|| ctx.cmap.open_types.get(&kind)) {
					Some(&cached) => cached,
					None => {
						let ast::ItemKind::Generic { ctn, .. } = ctx.src.get(generic).kind else {
							unreachable!()
						};
						// A trait has a scope of its own, for its associated types.
						let item = ctx.src.extra_get(ctn).find(
							|&item| matches!(ctx.src.get(item).kind, ast::ItemKind::ItemTy(ty) if ty == kind),
						);
						if let ast::TypeKind::Trait { .. } = ctx.src.get(kind).kind
							&& let Some(item) = item
						{
							let lscp = ctx.scp.get(&generic.to_any()).unwrap();
							ItemLow::low(ctx!(lscp -> ctx), sum, item)?;
						}
						let lscp = item
							.and_then(|item| ctx.scp.get(&item.to_any()))
							.unwrap_or_else(|| ctx.scp.get(&generic.to_any()).unwrap());
						TypeLow::low(ctx!(lscp -> ctx), sum, kind)?
					}
				};
				ctx.cmap.generic_types.insert(kind, generic_item);
				hir::Type {
					kind: hir::TypeKind::GenericRaw {
						generic: generic_item,
						kind,
					},
					attr: TypeAttr::empty(),
					layout: hir::Layout::META,
				}
				.push(ctx.cre)
			}

			resolve::ScopeKindAst::GenericExpr(..) | resolve::ScopeKindAst::Member(..) => {
				ret_err!(
					sum,
					Message::error(
						EXPECTED_BUT_FOUND.args(&["type", "expr"]),
						Label::new_pos(pos)
					)
				)
			}

			resolve::ScopeKindAst::Local(..) => {
				ret_err!(
					sum,
					Message::error(
						EXPECTED_BUT_FOUND.args(&["type", "value"]),
						Label::new_pos(pos)
					)
				)
			}
		},

		resolve::ScopeKind::Hir(hir_kind) => match hir_kind {
			resolve::ScopeKindHir::Type(ty) => ty,

			resolve::ScopeKindHir::GenericType(generic, kind) => hir::Type {
				kind: hir::TypeKind::GenericRaw { generic, kind },
				attr: TypeAttr::empty(),
				layout: hir::Layout::META,
			}
			.push(ctx.cre),

			resolve::ScopeKindHir::Expr(..)
			| resolve::ScopeKindHir::GenericExpr(..)
			| resolve::ScopeKindHir::Member(..)
			| resolve::ScopeKindHir::Module(..) => {
				ret_err!(
					sum,
					Message::error(
						EXPECTED_BUT_FOUND.args(&["type", "expr"]),
						Label::new_pos(pos)
					)
				)
			}
		},
	};

	if ctx.dialect.contains(qwc_target::DialectOption::DENY_FLOAT)
		&& matches!(ctx.get(ty).kind, hir::TypeKind::Float(..))
	{
		ret_err!(
			sum,
			Message::error(FLOATS_NOT_ALLOWED_IN_DIALECT, Label::new_pos(pos))
		);
	}

	Status::Success(ty)
}
