// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use crate::{Ctx, ItemLow, Specialization, TypeLow, type_p::helper};
use qwc_ast as ast;
use qwc_diagnostic::{
	CollectOrErrors, Label, Message,
	Status::{self, Success},
	StatusApi, Summary,
	msg::*,
	ret_err,
};
use qwc_hir::{self as hir, PushOkApi, TypeAttr};


// Static Interface
pub fn low_trait(
	ctx: &mut Ctx,
	sum: &mut Summary,
	path: ast::DefPathId,
	fields: ast::FieldRng,
	reqs: ast::TypeRng,
) -> Status<hir::TypeId> {
	// Reqs
	let reqs = ctx
		.src
		.extra_get(reqs)
		.map(|id| {
			let id_hir = TypeLow::low(ctx, sum, id)?;

			match ctx.get(id_hir).kind {
				hir::TypeKind::ItemTrait { .. } => {}
				hir::TypeKind::Error => {}

				hir::TypeKind::GenericRaw { .. } => ret_err!(
					sum,
					Message::error(
						CANNOT_USE_GENERIC_WITHOUT_SPECIALIZATION,
						Label::new_pos(ctx.src.get(id).pos)
					)
				),

				_ => ret_err!(
					sum,
					Message::error(
						EXPECTED_BUT_FOUND.args(&["trait", &ctx.type_name(sum, id_hir)]),
						Label::new_pos(ctx.src.get(id).pos)
					)
				),
			};

			Success(id_hir)
		})
		.collect_or_errors()?;

	let reqs = ctx.cre.extra(&reqs);


	// Dummy
	let path = helper::low_defpath(ctx, path);

	let dummy_me = hir::Type {
		kind: hir::TypeKind::Error,
		attr: TypeAttr::empty(),
		layout: hir::Layout::DSAT,
	}
	.push(ctx.cre);


	let block = ctx
		.lscp
		.parent
		.filter(|p| p.kind() == ast::id::NodeKind::Item);
	let receiver = match block.map(ast::ItemId::from_any) {
		Some(block) if matches!(ctx.src.get(block).kind, ast::ItemKind::Generic { .. }) => {
			let generic = ItemLow::generic_header(ctx, sum, block)?;
			Specialization::has_receiver(ctx, generic)
				.then(|| ctx.tin.ty_generic_type(ctx.cre, generic, 0))
		}
		_ => None,
	};
	if receiver.is_some() {
		let methods = ctx
			.src
			.extra_get(fields)
			.filter(|&id| matches!(ctx.src.get(id).kind, ast::FieldKind::Fun { .. }))
			.count();
		if methods != 1 {
			let pos = ctx.src.get(block.map(ast::ItemId::from_any).unwrap()).pos;
			ret_err!(
				sum,
				Message::error(OPEN_RECEIVER_NEEDS_ONE_METHOD, Label::new_pos(pos))
			);
		}
	}

	ctx.cmap.receivers.push(receiver);
	ctx.cmap.current_trait.push(dummy_me);
	ctx.cmap.trait_reqs.push(reqs);
	ctx.cmap.self_ty.push(
		hir::Type {
			kind: hir::TypeKind::GenericSelfType,
			layout: hir::Layout::DSAT,
			attr: TypeAttr::empty(),
		}
		.push(ctx.cre),
	);


	// fields
	let fields = (|| {
		let mut methods = vec![];
		let mut types = vec![];

		for id in ctx.src.extra_get(fields) {
			let it = ctx.src.get(id);

			match it.kind {
				ast::FieldKind::Fun { kind, .. } => {
					let name = it.name.unwrap().sid();
					let fun_ty = TypeLow::low(ctx, sum, kind)?;

					// Post
					let id = hir::Thing::NamedType(name, fun_ty).push(ctx.cre);
					ctx.cre.set_pos(id.to_any(), it.name.unwrap().into());

					methods.push(id);
				}

				ast::FieldKind::Type(kind) => {
					let lscp = ctx
						.lscp
						.parent
						.and_then(|p| ctx.scp.get(&p))
						.unwrap_or(ctx.lscp);
					let kind = kind
						.map(|id| TypeLow::low(crate::ctx!(lscp -> ctx), sum, id))
						.transpose()?;

					// Post
					let id = match kind {
						Some(kind) => hir::Thing::NamedType(it.name.unwrap().sid(), kind),

						None => hir::Thing::Name(it.name.unwrap().sid()),
					}
					.push(ctx.cre) as hir::ThingId;
					ctx.cre.set_pos(id.to_any(), it.name.unwrap().into());

					types.push(id);
				}

				_ => ret_err!(
					sum,
					Message::error(
						X_IS_NOT_SUPPORTED_YET.args(&["this item in a trait"]),
						Label::new_pos(it.pos)
					)
				),
			}
		}

		Success((ctx.cre.extra(&methods), ctx.cre.extra(&types)))
	})();

	ctx.cmap.self_ty.pop();
	ctx.cmap.current_trait.pop();
	ctx.cmap.trait_reqs.pop();
	ctx.cmap.receivers.pop();


	let (methods, types) = fields?;

	let this = hir::Type {
		kind: hir::TypeKind::ItemTrait {
			methods,
			types,
			reqs,
			defaults: None,
			path,
		},
		layout: hir::Layout::DSAT,
		attr: TypeAttr::empty(),
	};
	*ctx.cre.get_mut(dummy_me) = this;

	Status::Success(dummy_me)
}
