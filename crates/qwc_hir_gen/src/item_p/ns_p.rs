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
	CollectOrErrors, Label, Message,
	Status::{self, Success},
	Summary,
	msg::GENERIC_PARAMETER_X_WITHOUT_DEFAULT_AFTER_DEFAULTS,
	send_err,
};
use qwc_ast as ast;
use qwc_hir::{self as hir, PushOkApi};

use crate::{Ctx, ItemLow, ctx, item_p::read_attrs, TypeLow};


pub fn low_krate(
	ctx: &mut Ctx,
	sum: &mut Summary,
	id: ast::ItemId,
	it: &ast::Item,
	rng: ast::ItemRng,
) -> Status<hir::ItemId> {
	let lscp = ctx.scp.get(&id.to_any()).unwrap();

	let ids = ctx
		.src
		.extra_get(rng)
		.filter_map(|id| ItemLow::low(ctx!(lscp -> ctx), sum, id).transpose())
		.collect_or_errors()?;

	let rng = ctx.cre.extra(&ids);

	let (vis, attr) = read_attrs(ctx, sum, it.vis, ctx.src.get_attached(id))?;


	// Post
	hir::Item {
		name: it.name.map(|n| n.sid()),
		kind: hir::ItemKind::RootNS { rng },
		path: ctx.path,
		vis,
		attr,
	}
	.push_ok(ctx.cre)
}

pub fn low_module(
	ctx: &mut Ctx,
	sum: &mut Summary,
	id: ast::ItemId,
	it: &ast::Item,
	rng: ast::ItemRng,
) -> Status<hir::ItemId> {
	let lscp = ctx.scp.get(&id.to_any()).unwrap();
	let name = it.name.unwrap().sid();
	let path = match ctx.cmap.scope_paths.get(&id.to_any()) {
		Some(&path) => path,
		None => {
			let path = ctx.cre.push(hir::DefPath::Path {
				base: ctx.path,
				name,
			});
			ctx.cmap.scope_paths.insert(id.to_any(), path);
			path
		}
	};

	let ids = ctx
		.src
		.extra_get(rng)
		.filter_map(|id| ItemLow::low(ctx!(lscp, path -> ctx), sum, id).transpose())
		.collect_or_errors()?;

	let rng = ctx.cre.extra(&ids);

	let (vis, attr) = read_attrs(ctx, sum, it.vis, ctx.src.get_attached(id))?;


	// Post
	hir::Item {
		name: Some(name),
		kind: hir::ItemKind::NameSpace { rng },
		path,
		vis,
		attr,
	}
	.push_ok(ctx.cre)
}

/// The generic item with its parameters but not its items: naming a parameter needs no more,
/// and its items (an `impl` among them) may themselves name the parameters.
pub fn generic_header(ctx: &mut Ctx, sum: &mut Summary, id: ast::ItemId) -> Status<hir::ItemId> {
	if let Some(&item) = ctx.cmap.generic_headers.get(&id) {
		return Success(item);
	}

	let it = ctx.src.get(id);
	let ast::ItemKind::Generic { params: args, .. } = it.kind else {
		unreachable!()
	};
	let lscp = ctx.scp.get(&id.to_any()).unwrap();

	let (vis, attr) = read_attrs(ctx, sum, it.vis, ctx.src.get_attached(id))?;

	let dummy_me = hir::Item {
		name: None,
		kind: hir::ItemKind::GenericNS {
			rng: hir::Rng::empty(ctx.cre.cid()),
			args: hir::Rng::empty(ctx.cre.cid()),
		},
		path: ctx.path,
		vis,
		attr,
	}
	.push(ctx.cre);

	ctx.cmap.generic_headers.insert(id, dummy_me);


	// Args
	let mut seen_default = false;
	let args = &ctx
		.src
		.extra_get(args)
		.enumerate()
		.filter_map(|(idx, id)| {
			let thing = ctx.src.get(id);
			match thing.kind {
				ast::ThingKind::DefaultType(name, kind) => {
					seen_default = true;
					let prev = ctx.cmap.default_param_limit.replace((dummy_me, idx as u32));
					let kind = TypeLow::low(ctx!(lscp -> ctx), sum, kind);
					ctx.cmap.default_param_limit = prev;
					kind
						.map(|kind| hir::Thing::DefaultType(name.sid(), kind).push(ctx.cre))
						.ok()
				}

				ast::ThingKind::Name(name) | ast::ThingKind::NamedType(name, _) if seen_default => {
					send_err!(
						sum,
						Message::error(
							GENERIC_PARAMETER_X_WITHOUT_DEFAULT_AFTER_DEFAULTS.args(&[name.str(ctx.far)]),
							Label::new_pos(thing.pos)
						)
					);
					None
				}

				ast::ThingKind::Name(name) => Some(hir::Thing::Name(name.sid()).push(ctx.cre)),

				ast::ThingKind::NamedType(name, kind) => TypeLow::low(ctx, sum, kind)
					.map(|kind| hir::Thing::NamedType(name.sid(), kind).push(ctx.cre))
					.ok(),
				_ => unreachable!(),
			}
		})
		.collect_vec();
	let args = ctx.cre.extra(args);

	if let hir::ItemKind::GenericNS { args: args_me, .. } = &mut ctx.cre.get_mut(dummy_me).kind {
		*args_me = args;
	} else {
		unreachable!()
	}

	Success(dummy_me)
}

pub fn low_generic(
	ctx: &mut Ctx,
	sum: &mut Summary,
	id: ast::ItemId,
	rng: ast::ItemRng,
	reqs: ast::ThingRng,
) -> Status<hir::ItemId> {
	let lscp = ctx.scp.get(&id.to_any()).unwrap();
	let dummy_me = generic_header(ctx, sum, id)?;
	ctx.cmap.cache_item.insert(id, Some(dummy_me));
	let hir::ItemKind::GenericNS { args, .. } = ctx.cre.get(dummy_me).kind else {
		unreachable!()
	};
	let (vis, attr) = (ctx.cre.get(dummy_me).vis, ctx.cre.get(dummy_me).attr);

	// Reqs
	let _reqs = ctx
		.src
		.extra_get(reqs)
		.map(|id| {
			let ast::ThingKind::NamedTypeList(_name, traits) = ctx.src.get(id).kind else {
				unreachable!()
			};

			let _traits = ctx
				.src
				.extra_get(traits)
				.map(|id| TypeLow::low(ctx, sum, id))
				.collect_or_errors()?;

			Success(())
		})
		.collect_or_errors()?;


	// Rng
	let derived = ctx.cmap.derived_impls.len();
	let mut ids = ctx
		.src
		.extra_get(rng)
		.filter_map(|id| ItemLow::low(ctx!(lscp -> ctx), sum, id).transpose())
		.collect_or_errors()?;
	ids.extend_from_slice(&ctx.cmap.derived_impls[derived..]);

	let rng = ctx.cre.extra(&ids);


	// Push
	*ctx.cre.get_mut(dummy_me) = hir::Item {
		name: None,
		kind: hir::ItemKind::GenericNS { rng, args },
		path: ctx.path,
		vis,
		attr,
	};

	Status::Success(dummy_me)
}
