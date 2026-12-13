// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{Label, Message, Span, Status, Summary, msg::*, ret_err};
use qwc_hir::{self as hir, LangKey, LangNs, PushOkApi};
use qwc_ast as ast;
use rustc_hash::FxHashMap;

use crate::{Ctx, Specialization, TypeLow, item_p::lang_p::LangBind, type_p::helper};


/// The instances of the generic types bound to `type::Option`, `type::Result` and `type::Range`.
pub struct LangVariant;

impl LangVariant {
	/// `?inner`
	pub fn option(
		ctx: &mut Ctx,
		sum: &mut Summary,
		inner: hir::TypeId,
		pos: Span,
	) -> Status<hir::TypeId> {
		Self::spec(ctx, sum, LangKey::TypeOption, &[inner], pos)
	}

	/// `<ok ! err>`
	pub fn result(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ok: hir::TypeId,
		err: hir::TypeId,
		pos: Span,
	) -> Status<hir::TypeId> {
		Self::spec(ctx, sum, LangKey::TypeResult, &[ok, err], pos)
	}

	/// `elem..elem`
	pub fn range(
		ctx: &mut Ctx,
		sum: &mut Summary,
		elem: hir::TypeId,
		pos: Span,
	) -> Status<hir::TypeId> {
		Self::spec(ctx, sum, LangKey::TypeRange, &[elem], pos)
	}

	fn spec(
		ctx: &mut Ctx,
		sum: &mut Summary,
		key: LangKey,
		args: &[hir::TypeId],
		pos: Span,
	) -> Status<hir::TypeId> {
		let (generic, kind) = Self::template(ctx, sum, key, pos)?;
		let args: Vec<hir::AnyId> = args.iter().map(|ty| ty.to_any()).collect();
		Status::Success(Specialization::spec_type(ctx, sum, generic, &args, kind))
	}

	fn template(
		ctx: &mut Ctx,
		sum: &mut Summary,
		key: LangKey,
		pos: Span,
	) -> Status<(hir::ItemId, hir::TypeId)> {
		if let Some(&found) = ctx.cmap.lang_generic.get(&key) {
			return Status::Success(found);
		}
		let Some(item) = ctx.cre.lang_item(key).or_else(|| ctx.ideps.lang_item(key)) else {
			ret_err!(
				sum,
				Message::error(
					LANG_ITEM_X_IS_NOT_BOUND.args(&[key.name()]),
					Label::new_pos(pos)
				)
			);
		};
		let hir::ItemKind::Using { kind } = ctx.get(item).kind else {
			unreachable!()
		};
		let krate = ctx.get_krate(item.cid());
		let generic = krate.ids::<hir::Item>().find(|&id| {
			matches!(krate.get(id).kind, hir::ItemKind::GenericNS { rng, .. }
				if krate.extra_get(rng).any(|it| it == item))
		});
		let Some(generic) = generic else {
			ret_err!(
				sum,
				Message::error(
					TYPE_X_DOES_NOT_HAVE_A_GENERIC.args(&[key.name()]),
					Label::new_pos(pos)
				)
			);
		};
		ctx.cmap.lang_generic.insert(key, (generic, kind));
		Status::Success((generic, kind))
	}
}


pub fn low_variant(
	ctx: &mut Ctx,
	sum: &mut Summary,
	id: ast::TypeId,
	path: ast::DefPathId,
	rng: ast::ThingRng,
) -> Status<hir::TypeId> {
	let mut names: FxHashMap<_, Span> = FxHashMap::default();
	let mut cases = vec![];

	for thing in ctx.src.extra_get(rng) {
		let (name, payload) = match ctx.src.get(thing).kind {
			ast::ThingKind::Name(name) => (name, ctx.prims.ty_unit),
			ast::ThingKind::NamedType(name, kind) => {
				let payload = TypeLow::low(ctx, sum, kind)?;
				if is_unsized(ctx, payload) {
					ret_err!(
						sum,
						Message::error(
							DST_TYPES_CANNOT_EXIST_IN_X.args(&["variant"]),
							Label::new_pos(ctx.src.get(kind).pos)
						)
					)
				}
				(name, payload)
			}
			_ => unreachable!(),
		};

		if let Some(&first) = names.get(&name.sid()) {
			ret_err!(
				sum,
				Message::error(
					DUPLICATE_IDENTIFIER,
					Label::new(name, CONFLICTING_DEFINITION)
				) + Label::new(first, FIRST_DEFINITION_HERE)
			);
		}
		names.insert(name.sid(), name.into());

		let lang = match LangBind::key_of(ctx, sum, ctx.src.get_attached(thing))? {
			Some((key, _)) if key.ns() == LangNs::Case => Some(key),
			Some((key, pos)) => ret_err!(
				sum,
				Message::error(
					LANG_ITEM_X_MUST_BE_BOUND_TO_X.args(&[key.name(), "a variant case"]),
					Label::new_pos(pos)
				)
			),
			None => None,
		};

		let case = ctx.cre.push(hir::Thing::Case(name.sid(), payload, lang));
		ctx.cre.set_pos(case.to_any(), name.into());
		cases.push(case);
	}

	let cases = ctx.cre.extra(&cases);
	let path = helper::low_defpath(ctx, path);
	let attr = helper::read_attrs(ctx, sum, ctx.src.get_attached(id))?;


	// Post
	hir::Type {
		kind: hir::TypeKind::ItemVariant { cases, path },
		layout: hir::Layout::STATIC,
		attr,
	}
	.push_ok(ctx.cre)
}


pub fn low_option(ctx: &mut Ctx, sum: &mut Summary, kind: ast::TypeId) -> Status<hir::TypeId> {
	let hir_kind = TypeLow::low(ctx, sum, kind)?;

	// Check
	let pos = ctx.src.get(kind).pos;

	if is_unsized(ctx, hir_kind) {
		ret_err!(
			sum,
			Message::error(
				DST_TYPES_CANNOT_EXIST_IN_X.args(&["option"]),
				Label::new_pos(pos)
			)
		)
	}


	// Post
	LangVariant::option(ctx, sum, hir_kind, pos)
}

pub fn low_result(
	ctx: &mut Ctx,
	sum: &mut Summary,
	sub: ast::TypeId,
	err: ast::TypeId,
) -> Status<hir::TypeId> {
	let hir_sub = TypeLow::low(ctx, sum, sub)?;
	let hir_err = TypeLow::low(ctx, sum, err)?;

	// Check
	if is_unsized(ctx, hir_sub) {
		ret_err!(
			sum,
			Message::error(
				DST_TYPES_CANNOT_EXIST_IN_X.args(&["result"]),
				Label::new_pos(ctx.src.get(sub).pos)
			)
		)
	}
	if is_unsized(ctx, hir_err) {
		ret_err!(
			sum,
			Message::error(
				DST_TYPES_CANNOT_EXIST_IN_X.args(&["result"]),
				Label::new_pos(ctx.src.get(err).pos)
			)
		)
	}

	// Post
	let pos = ctx.src.get(sub).pos;
	LangVariant::result(ctx, sum, hir_sub, hir_err, pos)
}

/// `Self` and associated types inside a trait get their size from each `impl`, where it is checked.
fn is_unsized(ctx: &Ctx, ty: hir::TypeId) -> bool {
	let it = ctx.get(ty);
	it.layout.is_dynamic()
		&& !matches!(
			it.kind,
			hir::TypeKind::GenericSelfType | hir::TypeKind::AssociatedType { .. }
		)
}
