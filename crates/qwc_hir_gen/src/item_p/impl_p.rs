// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use itertools::Itertools;
use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	CollectOrErrors, StatusApi, StatusApi2, Summary,
	msg::*,
	ret_err, send_err,
};
use qwc_ast::{self as ast, Ident};
use qwc_hir::{self as hir, PushOkApi};
use qwc_string_interner::Sid;
use rustc_hash::FxHashMap;

use crate::{Ctx, TypeLow, TypeMatch, ItemLow, item_p::read_attrs, ctx};


pub fn low_impl(
	ctx: &mut Ctx,
	sum: &mut Summary,
	id: ast::ItemId,
	it: &ast::Item,
	type_ty: ast::TypeId,
	trait_ty: Option<ast::TypeId>,
	ctn: ast::FieldRng,
) -> Status<hir::ItemId> {
	let ast_type_ty = type_ty;
	let type_ty = TypeLow::low(ctx, sum, type_ty)?;
	let trait_pos = trait_ty.map(|id| ctx.src.get(id).pos);
	let trait_ty = trait_ty.map(|id| TypeLow::low(ctx, sum, id)).transpose()?;

	let resolved_type_path = ctx.type_path(type_ty).unwrap_or_else(|| {
		if let ast::TypeKind::Nick(ident) = ctx.src.get(ast_type_ty).kind {
			ctx.cre.push(hir::DefPath::Path {
				base: ctx.path,
				name: ident.sid(),
			})
		} else {
			ctx.path
		}
	});

	let impl_path = if let Some(trait_ty) = trait_ty {
		let trait_path = ctx.type_path(trait_ty).unwrap_or(ctx.path);
		ctx.cre.push(hir::DefPath::Impl {
			base: trait_path,
			spec: resolved_type_path,
		})
	} else {
		resolved_type_path
	};

	let (vis, attr) = read_attrs(ctx, sum, it.vis, ctx.src.get_attached(id))?;

	let empty_items: &[hir::ItemId] = &[];
	let impl_item = hir::Item {
		name: None,
		kind: hir::ItemKind::Impl {
			type_ty,
			trait_ty,
			methods: ctx.cre.extra(empty_items),
		},
		path: impl_path,
		vis,
		attr,
	}
	.push(ctx.cre);

	ctx.cmap.cache_item.insert(id, Some(impl_item));

	let lscp = ctx.scp.get(&id.to_any()).unwrap_or(ctx.lscp);

	let mut prep_methods = vec![];
	let mut method_ids = vec![];
	let mut type_ids = vec![];

	{
		let ctx = ctx!(lscp, impl_path -> ctx);

		for fid in ctx.src.extra_get(ctn) {
			let fit = ctx.src.get(fid);

			match fit.kind {
				ast::FieldKind::Fun { kind, blok } | ast::FieldKind::Init { kind, blok, .. } => {
					ctx.cmap.self_ty.push(type_ty);
					let res = ItemLow::prep_fun_field(ctx, sum, fid, fit, kind, blok);
					ctx.cmap.self_ty.pop();
					let (method_item, hir_kind, loc, fctx) = res?;
					if trait_ty.is_some() && ctx.cre.get(method_item).vis == hir::ItemVis::Private {
						ctx.cre.get_mut(method_item).vis = hir::ItemVis::Public(hir::SymVis::Internal);
					}

					method_ids.push((fit.name.unwrap(), method_item, kind, fit.pos));
					if let Some(blok) = blok {
						prep_methods.push((fit, blok, method_item, hir_kind, loc, fctx));
					}
				}

				ast::FieldKind::Type(kind) => {
					let Some(kind) = kind else {
						ret_err!(
							sum,
							Message::error(TYPE_NOT_SPECIFIED, Label::new_pos(fit.pos))
						)
					};

					ctx.cmap.self_ty.push(type_ty);
					let kind_res = TypeLow::low(ctx, sum, kind);
					ctx.cmap.self_ty.pop();
					let kind = kind_res?;

					type_ids.push((fit.name.unwrap(), kind, fit.pos));
				}

				_ => ret_err!(
					sum,
					Message::error(IT_CAN_NOT_BE_DEFINED_WITHIN_X, Label::new_pos(fit.pos))
				),
			}
		}
	}

	let methods = if let Some(trait_ty) = trait_ty {
		low_impl_validate(
			ctx,
			sum,
			type_ty,
			trait_ty,
			it.pos,
			trait_pos.unwrap(),
			method_ids,
			type_ids,
		)?
	} else {
		let ids = method_ids.into_iter().map(|(_, id, ..)| id).collect_vec();
		ctx.cre.extra(&ids)
	};

	if let hir::ItemKind::Impl {
		methods: ref mut m, ..
	} = ctx.cre.get_mut(impl_item).kind
	{
		*m = methods;
	}

	if let Some(container) = ctx.scp.get(&id.to_any()).and_then(|scope| scope.parent)
		&& let container = ast::ItemId::from_any(container)
		&& let ast::ItemKind::Generic { .. } = ctx.src.get(container).kind
	{
		let generic = ItemLow::generic_header(ctx, sum, container)?;
		for method in ctx.cre.extra_get(methods).collect_vec() {
			ctx.cmap.generic_items.insert(method, generic);
		}
	}

	// Phase 2: Lower method bodies
	{
		let ctx = ctx!(lscp, impl_path -> ctx);
		for (fit, expr, method_item, hir_kind, loc, fctx) in prep_methods {
			ctx.cmap.self_ty.push(type_ty);
			let res = ItemLow::finish_fun_field(ctx, sum, fit, expr, method_item, hir_kind, loc, &fctx);
			ctx.cmap.self_ty.pop();
			res?;
		}
	}

	Status::Success(impl_item)
}

#[allow(clippy::too_many_arguments)]
fn low_impl_validate(
	ctx: &mut Ctx,
	sum: &mut Summary,
	type_ty: hir::TypeId,
	trait_ty: hir::TypeId,
	impl_span: Span,
	trait_span: Span,
	implemented_methods: Vec<(Ident, hir::ItemId, ast::TypeId, Span)>,
	implemented_types: Vec<(Ident, hir::TypeId, Span)>,
) -> Status<hir::ItemRng> {
	let (trait_methods, trait_types, trait_reqs) = match ctx.get(trait_ty).kind {
		hir::TypeKind::ItemIface { methods, .. } => (methods, None, None),
		hir::TypeKind::ItemTrait {
			methods,
			types,
			reqs,
			..
		} => (methods, Some(types), Some(reqs)),

		hir::TypeKind::GenericRaw { .. } => ret_err!(
			sum,
			Message::error(
				CANNOT_USE_GENERIC_WITHOUT_SPECIALIZATION,
				Label::new_pos(trait_span)
			)
		),

		hir::TypeKind::Error => return Status::Fail,

		_ => ret_err!(
			sum,
			Message::error(
				EXPECTED_BUT_FOUND.args(&["trait", &ctx.type_name(sum, trait_ty)]),
				Label::new_pos(trait_span)
			)
		),
	};

	let krate = ctx.get_krate(trait_ty.cid());

	if let Some(reqs) = trait_reqs {
		for req in ctx.extra_get(reqs) {
			match ctx.get(req).kind {
				hir::TypeKind::ItemIface { .. } => {}
				hir::TypeKind::ItemTrait { .. } => {}

				hir::TypeKind::GenericRaw { .. } => ret_err!(
					sum,
					Message::error(
						CANNOT_USE_GENERIC_WITHOUT_SPECIALIZATION,
						Label::new_pos(trait_span)
					)
				),

				_ => ret_err!(
					sum,
					Message::error(
						EXPECTED_BUT_FOUND.args(&["trait", &ctx.type_name(sum, trait_ty)]),
						Label::new_pos(trait_span)
					)
				),
			};

			let derived = ctx.cmap.derived_impls.iter().any(|&id| {
				matches!(
					ctx.get(id).kind,
					hir::ItemKind::Impl { type_ty: t, trait_ty: Some(r), .. } if t == type_ty && r == req
				)
			});
			ctx
				.type_impls
				.get(&type_ty)
				.and_then(|tms| tms.traits.get(&req).map(|_| ()))
				.or(derived.then_some(()))
				.status()
				.map_err(|| {
					send_err!(
						sum,
						Message::error(
							X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
								"trait",
								&ctx.type_name(sum, req),
								&ctx.type_name(sum, type_ty)
							]),
							Label::new_pos(impl_span)
						)
					)
				})?;
		}
	};


	// Expected List
	let expected_methods = krate
		.extra_get(trait_methods)
		.map(|id| {
			let hir::Thing::NamedType(name, kind) = *krate.get(id) else {
				ret_err!(
					sum,
					Message::error(IT_CAN_NOT_BE_DEFINED_WITHIN_X, Label::new_pos(trait_span))
				);
			};

			Success((name, kind))
		})
		.collect_or_errors()?;

	let expected_types = trait_types.map(|id| {
		krate
			.extra_get(id)
			.map(|id| {
				let (name, kind) = match *krate.get(id) {
					hir::Thing::Name(name) => (name, None),
					hir::Thing::NamedType(name, kind) => (name, Some(kind)),
					_ => unreachable!(),
				};

				(name, kind)
			})
			.collect_vec()
			.into_boxed_slice()
	});


	// Implementation Map
	let impl_method_map = {
		let mut map: FxHashMap<Sid, (Ident, hir::ItemId, Span)> = FxHashMap::default();

		for (ident, method_id, _, pos) in &implemented_methods {
			if let Some((.., first_pos)) = map.get(&ident.sid()) {
				ret_err!(
					sum,
					Message::error(DUPLICATE_IDENTIFIER, Label::new_pos(*ident))
						+ Label::new(*first_pos, FIRST_DEFINITION_HERE)
				);
			}

			map.insert(ident.sid(), (*ident, *method_id, *pos));
		}

		map
	};

	let impl_types_map = {
		let mut map: FxHashMap<Sid, (Ident, hir::TypeId, Span)> = FxHashMap::default();

		for (ident, type_id, pos) in &implemented_types {
			if let Some((.., first_pos)) = map.get(&ident.sid()) {
				ret_err!(
					sum,
					Message::error(DUPLICATE_IDENTIFIER, Label::new_pos(*ident))
						+ Label::new(*first_pos, FIRST_DEFINITION_HERE)
				);
			}

			map.insert(ident.sid(), (*ident, *type_id, *pos));
		}

		map
	};


	let trait_name = ctx.type_name(sum, trait_ty);

	// Extra Check
	for (sid, (ident, _, pos)) in &impl_method_map {
		if !expected_methods.iter().any(|(exp_sid, _)| exp_sid == sid) {
			ret_err!(
				sum,
				Message::error(
					METHOD_NOT_A_MEMBER_OF_IFACE.args(&[ident.str(ctx.far), &trait_name]),
					Label::new(*pos, NOT_A_MEMBER_OF_IFACE.args(&[&trait_name]))
				)
			);
		}
	}

	for (sid, (ident, _, pos)) in &impl_types_map {
		if let Some(expected_types) = &expected_types
			&& !expected_types.iter().any(|(exp_sid, _)| exp_sid == sid)
		{
			ret_err!(
				sum,
				Message::error(
					METHOD_NOT_A_MEMBER_OF_IFACE.args(&[ident.str(ctx.far), &trait_name]),
					Label::new(*pos, NOT_A_MEMBER_OF_IFACE.args(&[&trait_name]))
				)
			);
		}
	}


	// Missing Check
	{
		let missing = expected_methods
			.iter()
			.map(|(sid, _)| sid)
			.filter(|&sid| !impl_method_map.contains_key(sid))
			.map(|sid| format!("`{}`", ctx.sin.str(*sid)))
			.collect_vec()
			.into_boxed_slice();

		if !missing.is_empty() {
			let missing_str = missing.join(", ");
			ret_err!(
				sum,
				Message::error(
					NOT_ALL_IFACE_ITEMS_IMPLEMENTED.args(&[&missing_str]),
					Label::new(impl_span, MISSING_IN_IMPLEMENTATION.args(&[&missing_str]))
				)
			);
		};
	};

	if let Some(expected_types) = &expected_types {
		let missing = expected_types
			.iter()
			.map(|(sid, _)| sid)
			.filter(|&sid| !impl_types_map.contains_key(sid))
			.map(|sid| format!("`{}`", ctx.sin.str(*sid)))
			.collect_vec()
			.into_boxed_slice();

		if !missing.is_empty() {
			let missing_str = missing.join(", ");
			ret_err!(
				sum,
				Message::error(
					NOT_ALL_IFACE_ITEMS_IMPLEMENTED.args(&[&missing_str]),
					Label::new(impl_span, MISSING_IN_IMPLEMENTATION.args(&[&missing_str]))
				)
			);
		};
	};


	let assoc_by_idx: FxHashMap<u32, hir::TypeId> = match &expected_types {
		Some(expected_types) => expected_types
			.iter()
			.enumerate()
			.filter_map(|(idx, (name, _))| impl_types_map.get(name).map(|(_, ty, _)| (idx as u32, *ty)))
			.collect(),
		None => FxHashMap::default(),
	};

	// Signature Matching
	for (exp_sid, exp_fun) in &expected_methods {
		let (_, method_id, pos) = impl_method_map.get(exp_sid).unwrap();

		let hir::ItemKind::Function { kind: act_fun, .. } = ctx.get(*method_id).kind else {
			send_err!(
				sum,
				Message::error(IT_CAN_NOT_BE_DEFINED_WITHIN_X, Label::new_pos(*pos))
			);
			continue;
		};

		ctx.cmap.self_ty.push(type_ty);
		let res = TypeMatch::match_fun(ctx, sum, *exp_fun, act_fun, *pos, Some(&assoc_by_idx));
		ctx.cmap.self_ty.pop();
		res?;
	}


	// Order methods according to iface declaration order
	let mut ordered_ids = Vec::with_capacity(expected_methods.len());
	for (exp_sid, _) in &expected_methods {
		let (_, method_id, _) = impl_method_map.get(exp_sid).unwrap();
		ordered_ids.push(*method_id);
	}

	Status::Success(ctx.cre.extra(&ordered_ids))
}
