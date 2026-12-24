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
	CollectOrErrors, StatusApi, Summary,
	msg::*,
	ret_err, send_err,
};
use qwc_ast::{self as ast, Ident};
use qwc_hir::{self as hir, PushOkApi};
use qwc_string_interner::Sid;
use rustc_hash::FxHashMap;

use crate::{Ctx, DefaultMethods, TypeLow, TypeMatch, ItemLow, item_p::read_attrs, ctx};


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
	let ast_trait_ty = trait_ty;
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
			types: hir::Rng::empty(ctx.cre.cid()),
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
	let mut failed = false;

	{
		let ctx = ctx!(lscp, impl_path -> ctx);

		for fid in ctx.src.extra_get(ctn) {
			let fit = ctx.src.get(fid);

			match fit.kind {
				ast::FieldKind::Fun { kind, blok } => {
					ctx.cmap.self_ty.push(type_ty);
					let res = ItemLow::prep_fun_field(ctx, sum, fid, fit, kind, blok);
					ctx.cmap.self_ty.pop();
					let Success((method_item, hir_kind, loc, fctx)) = res else {
						failed = true;
						ctx.cmap.broken_members.insert(fit.name.unwrap().sid());
						continue;
					};
					let unsized_self = matches!(
						ctx.get(type_ty).kind,
						hir::TypeKind::Slice(_) | hir::TypeKind::Str | hir::TypeKind::DynTrait(..)
					);
					if unsized_self
						&& let hir::ItemKind::Function { kind, .. } = ctx.get(method_item).kind
						&& let hir::TypeKind::Fun {
							self_kind: Some(this),
							..
						} = ctx.get(kind).kind
						&& !matches!(ctx.get(this).kind, hir::TypeKind::Ref { .. })
					{
						ret_err!(
							sum,
							Message::error(
								UNSIZED_X_CANNOT_BE_SELF.args(&[&ctx.type_name(sum, type_ty)]),
								Label::new_pos(fit.pos)
							)
						);
					}
					if trait_ty.is_none() {
						crate::Privacy::note(ctx, method_item.to_any(), fit.vis);
					} else if ctx.cre.get(method_item).vis == hir::ItemVis::Private {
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

	// Without all of its methods it is no impl of the trait.
	if failed && trait_ty.is_some() {
		let names = method_ids.iter().map(|(name, ..)| name.sid());
		ctx.cmap.broken_members.extend(names);
		return Status::Fail;
	}

	let mut omitted = vec![];
	let (methods, types) = if let Some(trait_ty) = trait_ty {
		ctx
			.cmap
			.written_impls
			.push((type_ty, trait_ty, trait_pos.unwrap()));
		low_impl_validate(
			ctx,
			sum,
			type_ty,
			trait_ty,
			it.pos,
			trait_pos.unwrap(),
			method_ids,
			type_ids,
			&mut omitted,
		)?
	} else {
		let ids = method_ids.into_iter().map(|(_, id, ..)| id).collect_vec();
		(ctx.cre.extra(&ids), hir::Rng::empty(ctx.cre.cid()))
	};

	// `impl T: Add(self, T) -> R` says what the associated type `add` returns is.
	if let Some(trait_ty) = trait_ty
		&& let Some(ast_trait) = ast_trait_ty
		&& let ast::TypeKind::Sam { ret: Some(ret), .. } = ctx.src.get(ast_trait).kind
	{
		ctx.cmap.self_ty.push(type_ty);
		let want = TypeLow::low(ctx, sum, ret);
		ctx.cmap.self_ty.pop();
		for (idx, want) in crate::Bounds::returned_assocs(ctx, trait_ty, want?) {
			let id = ctx.extra_get(types).nth(idx as usize).unwrap();
			let hir::Thing::NamedType(_, found) = *ctx.get(id) else {
				unreachable!()
			};
			TypeMatch::matches(ctx, sum, want, found, ctx.src.get(ret).pos, None)?;
		}
	}

	if let hir::ItemKind::Impl {
		methods: m,
		types: t,
		..
	} = &mut ctx.cre.get_mut(impl_item).kind
	{
		*m = methods;
		*t = types;
	}

	// A default method may need the types of the impl, and its body the other methods.
	let mut made = vec![];
	let mut methods = methods;
	if let Some(trait_ty) = trait_ty
		&& !omitted.is_empty()
	{
		let lscp = ctx.lscp;
		made = DefaultMethods::instances(
			ctx!(lscp, impl_path -> ctx),
			sum,
			type_ty,
			trait_ty,
			&omitted,
		);
		let mut all = ctx.cre.extra_get(methods).collect_vec();
		all.extend(made.iter().map(|&(_, item)| item));
		let order = method_names(ctx, trait_ty);
		all.sort_by_key(|&id| order.iter().position(|&n| Some(n) == ctx.cre.get(id).name));
		methods = ctx.cre.extra(&all);
		if let hir::ItemKind::Impl { methods: m, .. } = &mut ctx.cre.get_mut(impl_item).kind {
			*m = methods;
		}
	}

	if let Some(trait_ty) = trait_ty
		&& let hir::TypeKind::ItemTrait { methods: of, .. } = ctx.get(trait_ty).kind
	{
		for method in ctx.cre.extra_get(methods).collect_vec() {
			let name = ctx.cre.get(method).name;
			let fun = ctx.extra_get(of).find_map(|id| match *ctx.get(id) {
				hir::Thing::NamedType(sid, fun) if Some(sid) == name => Some(fun),
				_ => None,
			});
			if fun.is_some_and(|fun| crate::Bounds::returns_held(ctx, trait_ty, fun)) {
				ctx.cre.get_mut(method).attr |= hir::ItemAttr::ReturnsHeld;
			}
		}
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

	DefaultMethods::fill(ctx, sum, &made);

	// Phase 2: Lower method bodies
	{
		let ctx = ctx!(lscp, impl_path -> ctx);
		for (fit, expr, method_item, hir_kind, loc, fctx) in prep_methods {
			ctx.cmap.self_ty.push(type_ty);
			let res = ItemLow::finish_fun_field(ctx, sum, fit, expr, method_item, hir_kind, loc, fctx);
			ctx.cmap.self_ty.pop();
			failed |= res.is_fail();
		}
		if failed {
			return Status::Fail;
		}
	}

	Status::Success(impl_item)
}

fn method_names(ctx: &Ctx, trait_ty: hir::TypeId) -> Vec<Sid> {
	let hir::TypeKind::ItemTrait { methods, .. } = ctx.get(trait_ty).kind else {
		return vec![];
	};
	ctx
		.extra_get(methods)
		.filter_map(|id| match *ctx.get(id) {
			hir::Thing::NamedType(name, _) => Some(name),
			_ => None,
		})
		.collect()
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
	omitted: &mut Vec<Sid>,
) -> Status<(hir::ItemRng, hir::ThingRng)> {
	let (trait_methods, trait_types, trait_reqs) = match ctx.get(trait_ty).kind {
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

	if let Some(reqs) = trait_reqs {
		for req in ctx.extra_get(reqs).collect_vec() {
			match ctx.get(req).kind {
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

			if !crate::Bounds::implements(ctx, sum, type_ty, req) {
				ret_err!(
					sum,
					Message::error(
						X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
							"trait",
							&ctx.type_name(sum, req),
							&ctx.type_name(sum, type_ty)
						]),
						Label::new_pos(impl_span)
					)
				);
			}
		}
	};


	// Expected List
	let krate = ctx.get_krate(trait_ty.cid());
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
	let expected_methods = if trait_reqs.is_some_and(|reqs| reqs.count() != 0) {
		expected_methods
			.into_iter()
			.map(|(name, kind)| (name, crate::Bounds::for_required(ctx, sum, kind, type_ty)))
			.collect()
	} else {
		expected_methods
	};

	let krate = ctx.get_krate(trait_ty.cid());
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
					METHOD_NOT_A_MEMBER_OF_TRAIT.args(&[ident.str(ctx.far), &trait_name]),
					Label::new(*pos, NOT_A_MEMBER_OF_TRAIT.args(&[&trait_name]))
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
					METHOD_NOT_A_MEMBER_OF_TRAIT.args(&[ident.str(ctx.far), &trait_name]),
					Label::new(*pos, NOT_A_MEMBER_OF_TRAIT.args(&[&trait_name]))
				)
			);
		}
	}


	// Missing Check
	{
		let defaults = DefaultMethods::names(ctx, trait_ty);
		omitted.extend(
			expected_methods
				.iter()
				.map(|&(sid, _)| sid)
				.filter(|sid| !impl_method_map.contains_key(sid) && defaults.contains(sid)),
		);
		let missing = expected_methods
			.iter()
			.map(|(sid, _)| sid)
			.filter(|&sid| !impl_method_map.contains_key(sid) && !omitted.contains(sid))
			.map(|sid| format!("`{}`", ctx.sin.str(*sid)))
			.collect_vec()
			.into_boxed_slice();

		if !missing.is_empty() {
			let missing_str = missing.join(", ");
			ret_err!(
				sum,
				Message::error(
					NOT_ALL_TRAIT_ITEMS_IMPLEMENTED.args(&[&missing_str]),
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
					NOT_ALL_TRAIT_ITEMS_IMPLEMENTED.args(&[&missing_str]),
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
		let Some((_, method_id, pos)) = impl_method_map.get(exp_sid) else {
			continue;
		};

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
		if let Some((_, method_id, _)) = impl_method_map.get(exp_sid) {
			ordered_ids.push(*method_id);
		}
	}

	let types = expected_types
		.iter()
		.flatten()
		.map(|(name, _)| hir::Thing::NamedType(*name, impl_types_map[name].1).push(ctx.cre))
		.collect_vec();

	Status::Success((ctx.cre.extra(&ordered_ids), ctx.cre.extra(&types)))
}
