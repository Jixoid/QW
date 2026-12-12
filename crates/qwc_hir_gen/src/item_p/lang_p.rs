// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{Label, Message, Span, Status, Summary, msg::*, ret_err};
use qwc_ast::{self as ast, Attribute};
use qwc_hir::{self as hir, LangKey, LangNs};

use crate::{Ctx, ItemLow, ctx};


pub struct LangBind;

impl LangBind {
	/// The key of an `![lang = "..."]` attribute, with the position of its value.
	pub fn key_of(
		ctx: &Ctx,
		sum: &mut Summary,
		attrs: Option<&Vec<Attribute>>,
	) -> Status<Option<(LangKey, Span)>> {
		let Some(attr) = attrs
			.into_iter()
			.flatten()
			.find(|a| a.ident.sid() == ctx.sin.sid_lang())
		else {
			return Status::Success(None);
		};

		let (name, pos) = match attr.kind {
			ast::AttrKind::Set(expr) => match ctx.src.get(expr).kind {
				ast::ExprKind::String(_, sid) => (ctx.sin.str(sid), ctx.src.get(expr).pos),
				_ => ret_err!(
					sum,
					Message::error(LANG_EXPECTS_A_STRING, Label::new_pos(ctx.src.get(expr).pos))
				),
			},
			_ => ret_err!(
				sum,
				Message::error(LANG_EXPECTS_A_STRING, Label::new_pos(attr.ident))
			),
		};

		match LangKey::parse(name) {
			Some(key) => Status::Success(Some((key, pos))),
			None => ret_err!(
				sum,
				Message::error(UNKNOWN_LANG_ITEM_X.args(&[name]), Label::new_pos(pos))
			),
		}
	}

	/// Lowers the generic types bound to `type::` keys, then the items bound to `trait::` keys, in
	/// source order: the impls are collected before anything else is lowered, and the traits'
	/// signatures may need other traits and `?T`.
	pub fn traits_first(ctx: &mut Ctx, sum: &mut Summary, rng: ast::ItemRng) {
		Self::lang_first(ctx, sum, rng, LangNs::Type);
		Self::lang_first(ctx, sum, rng, LangNs::Trait);
	}

	fn lang_first(ctx: &mut Ctx, sum: &mut Summary, rng: ast::ItemRng, ns: LangNs) {
		for id in ctx.src.extra_get(rng) {
			let it = ctx.src.get(id);
			match it.kind {
				ast::ItemKind::Module(rng) | ast::ItemKind::ModuleFile(rng, _) => {
					let lscp = ctx.scp.get(&id.to_any()).unwrap();
					let Some(path) = ctx.scope_path(id.to_any()) else {
						continue;
					};
					Self::lang_first(ctx!(lscp, path -> ctx), sum, rng, ns);
				}
				ast::ItemKind::Generic { ctn, .. } => {
					if ctx.src.extra_get(ctn).any(|id| Self::binds_ns(ctx, id, ns)) {
						let _ = ItemLow::low(ctx, sum, id);
					}
				}
				_ if ns == LangNs::Trait && Self::binds_ns(ctx, id, ns) => {
					let _ = ItemLow::low(ctx, sum, id);
				}
				_ => {}
			}
		}
	}

	fn binds_ns(ctx: &Ctx, id: ast::ItemId, ns: LangNs) -> bool {
		matches!(
			Self::key_of(ctx, &mut Summary::new(), ctx.src.get_attached(id)),
			Status::Success(Some((key, _))) if key.ns() == ns
		)
	}

	/// Binds `item` to the key of its `![lang = "..."]` attribute, if it has one.
	pub fn bind(
		ctx: &mut Ctx,
		sum: &mut Summary,
		attrs: Option<&Vec<Attribute>>,
		item: hir::ItemId,
	) -> Status<()> {
		let Some((key, pos)) = Self::key_of(ctx, sum, attrs)? else {
			return Status::Success(());
		};
		let name = key.name();

		let ns = match key.ns() {
			LangNs::Op => LangNs::Fn,
			ns => ns,
		};
		if Self::ns_of(ctx, item) != Some(ns) {
			let expected = match ns {
				LangNs::Type => "a type",
				LangNs::Trait => "a trait",
				LangNs::Fn | LangNs::Op => "a function",
				LangNs::Case => "a variant case",
			};
			ret_err!(
				sum,
				Message::error(
					LANG_ITEM_X_MUST_BE_BOUND_TO_X.args(&[name, expected]),
					Label::new_pos(pos)
				)
			);
		}

		if key.ns() != LangNs::Op
			&& (ctx.cre.lang_item(key).is_some() || ctx.ideps.lang_item(key).is_some())
		{
			ret_err!(
				sum,
				Message::error(
					LANG_ITEM_X_IS_ALREADY_BOUND.args(&[name]),
					Label::new_pos(pos)
				)
			);
		}

		ctx.cre.push_lang(key, item);
		Status::Success(())
	}

	fn ns_of(ctx: &Ctx, item: hir::ItemId) -> Option<LangNs> {
		match ctx.cre.get(item).kind {
			hir::ItemKind::Function { .. } => Some(LangNs::Fn),
			hir::ItemKind::Using { kind } => {
				let kind = match ctx.get(kind).kind {
					hir::TypeKind::GenericRaw { kind, .. } => ctx.get(kind).kind,
					kind => kind,
				};
				match kind {
					hir::TypeKind::ItemTrait { .. } => Some(LangNs::Trait),
					_ => Some(LangNs::Type),
				}
			}
			_ => None,
		}
	}
}
