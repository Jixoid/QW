// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use itertools::Itertools;
use qwc_diagnostic::{Label, Message, Status, Status::*, Summary, msg::*, ret_err};
use qwc_ast as ast;
use qwc_hir::{self as hir, PushOkApi};
use qwc_resolve::LocalScopeManager;
use qwc_string_interner::Sid;

use crate::{Bounds, Ctx, FunCtx, ItemLow, Specialization, TypeLow, ctx};


/// The body of a default method, lowered once every impl is known.
pub struct DefaultBody {
	scope: ast::AnyId,
	path: hir::DefPathId,
	trait_ty: hir::TypeId,
	self_ty: hir::TypeId,
	field: ast::FieldId,
	item: hir::ItemId,
	loc: LocalScopeManager,
	fctx: FunCtx,
}

/// Trait methods with a body: functions generic over `Self`, of which every impl that leaves one
/// out has an instance.
pub struct DefaultMethods;

impl DefaultMethods {
	/// Makes the generic of the default methods of the trait `id`, without their bodies.
	pub fn declare(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: ast::ItemId,
		fields: ast::FieldRng,
		trait_ty: hir::TypeId,
	) -> Status<()> {
		let fields = ctx
			.src
			.extra_get(fields)
			.filter(|&id| {
				matches!(
					ctx.src.get(id).kind,
					ast::FieldKind::Fun { blok: Some(_), .. }
				)
			})
			.collect_vec();
		if fields.is_empty() {
			return Success(());
		}

		let block = match ctx.cmap.generic_blocks.get(&id).copied() {
			Some(block) => Some(ItemLow::generic_header(ctx, sum, block)?),
			None => None,
		};
		if let Some(block) = block {
			ctx.cmap.generic_types.insert(trait_ty, block);
		}
		if let Some(block) = block
			&& Specialization::has_receiver(ctx, block)
		{
			ret_err!(
				sum,
				Message::error(
					X_IS_NOT_SUPPORTED_YET.args(&["a default body in a trait generic over `self`"]),
					Label::new_pos(ctx.src.get(fields[0]).pos)
				)
			);
		}

		let generic = Self::generic(ctx, sum, block, trait_ty);
		let self_ty = ctx.tin.ty_generic_type(ctx.cre, generic, 0);
		if let hir::TypeKind::ItemTrait { defaults, .. } = &mut ctx.cre.get_mut(trait_ty).kind {
			*defaults = Some(generic);
		}

		let mut items = vec![];
		for field in fields {
			let it = ctx.src.get(field);
			let ast::FieldKind::Fun { kind, blok } = it.kind else {
				unreachable!()
			};

			// The trait lowered the signature with a `Self` that is not a type parameter.
			TypeLow::forget(ctx, kind);
			Self::enter(ctx, trait_ty, self_ty);
			let made = ItemLow::prep_fun_field(ctx, sum, field, it, kind, blok);
			Self::leave(ctx);
			let (item, _, loc, mut fctx) = made?;
			fctx.generic = block.or(Some(generic));

			items.push(match block {
				Some(block) => {
					ctx.cmap.generic_items.insert(item, block);
					let args = ctx.cmap.own_args[&generic][1..].to_vec();
					let own = Specialization::spec_item(ctx, sum, block, &args, item);
					ctx.cre.get_mut(own).path = ctx.cre.get(item).path;
					Self::same_pos(ctx, item, own);
					own
				}
				None => item,
			});
			ctx.cmap.default_bodies.push(DefaultBody {
				scope: id.to_any(),
				path: ctx.path,
				trait_ty,
				self_ty,
				field,
				item,
				loc,
				fctx,
			});
		}

		let items = ctx.cre.extra(&items);
		if let hir::ItemKind::GenericNS { rng, .. } = &mut ctx.cre.get_mut(generic).kind {
			*rng = items;
		}
		Success(())
	}

	/// The parameters are `Self: Trait` and those of the block of the trait.
	fn generic(
		ctx: &mut Ctx,
		sum: &mut Summary,
		block: Option<hir::ItemId>,
		trait_ty: hir::TypeId,
	) -> hir::ItemId {
		let mut params = vec![hir::Thing::Name(ctx.sin.sid_self_type())];
		if let Some(block) = block {
			params.extend(
				Specialization::params(ctx, block)
					.into_iter()
					.map(|param| match param {
						hir::Thing::DefaultType(name, _) => hir::Thing::Name(name),
						param => param,
					}),
			);
		}
		let params = params
			.into_iter()
			.map(|param| param.push(ctx.cre))
			.collect_vec();

		let generic = hir::Item {
			name: None,
			kind: hir::ItemKind::GenericNS {
				rng: hir::Rng::empty(ctx.cre.cid()),
				args: ctx.cre.extra(&params),
				reqs: hir::Rng::empty(ctx.cre.cid()),
			},
			path: ctx.path,
			vis: hir::ItemVis::Private,
			attr: hir::ItemAttr::empty(),
		}
		.push(ctx.cre);
		Bounds::note_params(ctx, generic);
		Self::require(ctx, generic, trait_ty);

		if let Some(block) = block {
			Self::require_block(ctx, sum, generic, block);
		}
		generic
	}

	/// Requires `Self: trait_ty`, as the first of the requirements.
	fn require(ctx: &mut Ctx, generic: hir::ItemId, trait_ty: hir::TypeId) {
		let ty = ctx.tin.ty_generic_type(ctx.cre, generic, 0);
		let first = hir::Thing::Require {
			ty,
			trait_ty,
			types: hir::Rng::empty(ctx.cre.cid()),
		}
		.push(ctx.cre);
		let hir::ItemKind::GenericNS { reqs, .. } = ctx.cre.get(generic).kind else {
			unreachable!()
		};
		let all = std::iter::once(first)
			.chain(ctx.cre.extra_get(reqs).skip(1))
			.collect_vec();
		Self::set_reqs(ctx, generic, &all);
	}

	/// Repeats the requirements of `block` for the parameters of `generic`.
	fn require_block(ctx: &mut Ctx, sum: &mut Summary, generic: hir::ItemId, block: hir::ItemId) {
		let args = ctx.cmap.own_args[&generic][1..].to_vec();
		let reqs_of = |ctx: &Ctx, id: hir::ItemId| match ctx.cre.get(id).kind {
			hir::ItemKind::GenericNS { reqs, .. } => ctx.cre.extra_get(reqs).collect_vec(),
			_ => unreachable!(),
		};
		let mut all = reqs_of(ctx, generic);
		for id in reqs_of(ctx, block) {
			let hir::Thing::Require {
				ty,
				trait_ty,
				types,
			} = *ctx.cre.get(id)
			else {
				unreachable!()
			};
			let types = ctx
				.cre
				.extra_get(types)
				.collect_vec()
				.into_iter()
				.map(|id| {
					let hir::Thing::NamedType(name, ty) = *ctx.cre.get(id) else {
						unreachable!()
					};
					let ty = Specialization::spec_type(ctx, sum, block, &args, ty);
					hir::Thing::NamedType(name, ty).push(ctx.cre)
				})
				.collect_vec();
			let req = hir::Thing::Require {
				ty: Specialization::spec_type(ctx, sum, block, &args, ty),
				trait_ty: Specialization::spec_type(ctx, sum, block, &args, trait_ty),
				types: ctx.cre.extra(&types),
			};
			all.push(req.push(ctx.cre));
		}
		Self::set_reqs(ctx, generic, &all);
	}

	fn set_reqs(ctx: &mut Ctx, generic: hir::ItemId, all: &[hir::ThingId]) {
		let all = ctx.cre.extra(all);
		if let hir::ItemKind::GenericNS { reqs, .. } = &mut ctx.cre.get_mut(generic).kind {
			*reqs = all;
		}
	}

	fn enter(ctx: &mut Ctx, trait_ty: hir::TypeId, self_ty: hir::TypeId) {
		ctx.cmap.self_ty.push(self_ty);
		ctx.cmap.current_trait.push(trait_ty);
		let hir::TypeKind::ItemTrait { reqs, .. } = ctx.get(trait_ty).kind else {
			unreachable!()
		};
		ctx.cmap.trait_reqs.push(reqs);
		ctx.cmap.receivers.push(None);
	}

	fn leave(ctx: &mut Ctx) {
		ctx.cmap.receivers.pop();
		ctx.cmap.current_trait.pop();
		ctx.cmap.trait_reqs.pop();
		ctx.cmap.self_ty.pop();
	}

	pub fn low_bodies(ctx: &mut Ctx, sum: &mut Summary) {
		let mut traits = vec![];
		while let Some(body) = ctx.cmap.default_bodies.pop() {
			let it = ctx.src.get(body.field);
			let ast::FieldKind::Fun {
				blok: Some(blok), ..
			} = it.kind
			else {
				unreachable!()
			};
			let hir::ItemKind::Function { kind, .. } = ctx.cre.get(body.item).kind else {
				unreachable!()
			};
			let (Some(lscp), path) = (ctx.scp.get(&body.scope), body.path) else {
				unreachable!()
			};

			Self::enter(ctx, body.trait_ty, body.self_ty);
			// An error is in `sum`.
			let _ = ItemLow::finish_fun_field(
				ctx!(lscp, path -> ctx),
				sum,
				it,
				blok,
				body.item,
				kind,
				body.loc,
				body.fctx,
			);
			Self::leave(ctx);
			traits.push(body.trait_ty);
		}

		// The bodies were lowered with the parameters of the block of the trait; from here on
		// there are only the instances over the parameters of the generic.
		for trait_ty in traits.into_iter().unique() {
			let hir::TypeKind::ItemTrait {
				defaults: Some(generic),
				..
			} = ctx.cre.get(trait_ty).kind
			else {
				unreachable!()
			};
			if let Some(&block) = ctx.cmap.generic_types.get(&trait_ty) {
				let args = ctx.cmap.own_args[&generic][1..].to_vec();
				let own = Specialization::spec_type(ctx, sum, block, &args, trait_ty);
				Self::require(ctx, generic, own);
			}
		}
	}

	/// The default methods of `trait_ty` by name, and their generic.
	fn of(ctx: &Ctx, trait_ty: hir::TypeId) -> Option<(hir::ItemId, Vec<(Sid, hir::ItemId)>)> {
		let template = match Bounds::instance_of(ctx, trait_ty) {
			Some((hir::SpecOrigin::Type(template), _)) => template,
			_ => trait_ty,
		};
		let hir::TypeKind::ItemTrait {
			defaults: Some(generic),
			..
		} = ctx.get(template).kind
		else {
			return None;
		};
		let hir::ItemKind::GenericNS { rng, .. } = ctx.get(generic).kind else {
			unreachable!()
		};
		let methods = ctx
			.extra_get(rng)
			.filter_map(|id| Some((ctx.get(id).name?, id)))
			.collect();
		Some((generic, methods))
	}

	pub fn names(ctx: &Ctx, trait_ty: hir::TypeId) -> Vec<Sid> {
		Self::of(ctx, trait_ty).map_or(vec![], |(_, methods)| {
			methods.into_iter().map(|(name, _)| name).collect()
		})
	}

	/// The methods `names` of the impl `type_ty: trait_ty` that it does not write, still without
	/// their bodies; `fill` gives them those once the impl has all its methods.
	pub fn instances(
		ctx: &mut Ctx,
		sum: &mut Summary,
		type_ty: hir::TypeId,
		trait_ty: hir::TypeId,
		names: &[Sid],
	) -> Vec<(hir::ItemId, hir::ItemId)> {
		let Some((generic, methods)) = Self::of(ctx, trait_ty) else {
			return vec![];
		};
		let mut args = vec![type_ty.to_any()];
		args.extend(Bounds::instance_of(ctx, trait_ty).map_or(vec![], |(_, args)| args));

		let mut made = vec![];
		for &name in names {
			let Some(&(_, template)) = methods.iter().find(|&&(n, _)| n == name) else {
				unreachable!()
			};
			let item = Specialization::declare(ctx, sum, generic, &args, template);
			let path = ctx.cre.push(hir::DefPath::Path {
				base: ctx.path,
				name,
			});
			let it = ctx.cre.get_mut(item);
			it.path = path;
			it.vis = hir::ItemVis::Public(hir::SymVis::Internal);
			Self::same_pos(ctx, template, item);
			made.push((template, item));
		}
		made
	}

	/// `item` is declared where `template` is; its path does not tell.
	fn same_pos(ctx: &mut Ctx, template: hir::ItemId, item: hir::ItemId) {
		if let Some(pos) = ctx.get_krate(template.cid()).pos(template.to_any()) {
			ctx.cre.set_pos(item.to_any(), pos);
		}
	}

	pub fn fill(ctx: &mut Ctx, sum: &mut Summary, made: &[(hir::ItemId, hir::ItemId)]) {
		for &(template, _) in made {
			Specialization::fill_declared(ctx, sum, template);
		}
	}
}
