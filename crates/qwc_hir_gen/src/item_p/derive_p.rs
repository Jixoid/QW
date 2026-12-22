// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast::{AttrKind, Attribute, Ident};
use qwc_diagnostic::{Label, Message, Status, Summary, msg::*, ret_err};
use qwc_hir::{self as hir, LangKey, LangNs, PushOkApi, TypeAttr};
use qwc_resolve::Resolver;

use crate::{Ctx, Specialization, type_p::resolve_p};


/// `![derive(Trait, ...)]`: an impl of each trait whose methods are bound to the operations
/// `fn::<class>::<method>` of the type's class (`int`, `float`, `bool`, `char`, `enum`, `flags`), with `Self`, the trait's parameters and its
/// associated types all being the type itself.
pub struct Derive;

impl Derive {
	pub fn apply(
		ctx: &mut Ctx,
		sum: &mut Summary,
		attrs: Option<&Vec<Attribute>>,
		item: hir::ItemId,
	) -> Status<()> {
		let Some(attr) = attrs
			.into_iter()
			.flatten()
			.find(|a| a.ident.sid() == ctx.sin.sid_derive())
		else {
			return Status::Success(());
		};

		let AttrKind::List(traits) = &attr.kind else {
			ret_err!(
				sum,
				Message::error(DERIVE_EXPECTS_A_LIST_OF_TRAITS, Label::new_pos(attr.ident))
			);
		};

		let self_ty = match ctx.cre.get(item).kind {
			hir::ItemKind::Using { kind } => kind,
			_ => ret_err!(
				sum,
				Message::error(
					DERIVE_NEEDS_A_TYPE_WITH_OPERATIONS,
					Label::new_pos(attr.ident)
				)
			),
		};
		let class = match ctx.get(self_ty).kind {
			hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(..) => "int",
			hir::TypeKind::Float(..) => "float",
			hir::TypeKind::Bool => "bool",
			hir::TypeKind::Char => "char",
			hir::TypeKind::Ptr { .. } => "ptr",
			hir::TypeKind::ItemEnum { .. } => "enum",
			hir::TypeKind::ItemFlag { .. } => "flags",
			_ => ret_err!(
				sum,
				Message::error(
					DERIVE_NEEDS_A_TYPE_WITH_OPERATIONS,
					Label::new_pos(attr.ident)
				)
			),
		};

		for t in traits.iter() {
			Self::derive_one(ctx, sum, self_ty, class, t.ident)?;
		}

		Status::Success(())
	}

	fn derive_one(
		ctx: &mut Ctx,
		sum: &mut Summary,
		self_ty: hir::TypeId,
		class: &str,
		name: Ident,
	) -> Status<()> {
		let (kind, lscp, _) = Resolver::new(ctx.scp, ctx.sin, ctx.lscp, ctx.ideps, ctx.imods)
			.lookup(sum, name)?
			.get_k();
		let trait_ty = resolve_p::low_resolved_kind(ctx, sum, name.into(), kind, lscp)?;

		let trait_ty = match ctx.get(trait_ty).kind {
			hir::TypeKind::GenericRaw { generic, kind } => {
				let args = vec![self_ty.to_any(); Specialization::params(ctx, generic).len()];
				Specialization::spec_type(ctx, sum, generic, &args, kind)
			}
			_ => trait_ty,
		};

		let hir::TypeKind::ItemTrait { methods, .. } = ctx.get(trait_ty).kind else {
			ret_err!(
				sum,
				Message::error(
					EXPECTED_BUT_FOUND.args(&["trait", name.str(ctx.far)]),
					Label::new_pos(name)
				)
			);
		};

		let impl_path = ctx.cre.push(hir::DefPath::Impl {
			base: ctx.type_path(trait_ty).unwrap_or(ctx.path),
			spec: ctx.type_path(self_ty).unwrap_or(ctx.path),
		});

		let trait_methods: Vec<(_, _)> = ctx
			.extra_get(methods)
			.filter_map(|id| match *ctx.get(id) {
				hir::Thing::NamedType(name, ty) => Some((name, ty)),
				_ => None,
			})
			.collect();

		let mut method_ids = Vec::with_capacity(trait_methods.len());
		for (method, fun_ty) in trait_methods {
			let key_name = format!("fn::{class}::{}", ctx.sin.str(method));
			let Some(key) = LangKey::parse(&key_name).filter(|key| key.ns() == LangNs::Op) else {
				ret_err!(
					sum,
					Message::error(
						X_CANNOT_BE_DERIVED_FOR_X_NO_OPERATION_X.args(&[name.str(ctx.far), class, &key_name,]),
						Label::new_pos(name)
					)
				);
			};

			let kind = Self::subst(ctx, fun_ty, self_ty);
			let path = ctx.cre.push(hir::DefPath::Path {
				base: impl_path,
				name: method,
			});
			let id = hir::Item {
				name: Some(method),
				kind: hir::ItemKind::Function { kind, expr: None },
				path,
				vis: hir::ItemVis::Public(hir::SymVis::Internal),
				attr: hir::ItemAttr::empty(),
			}
			.push(ctx.cre);
			ctx.cre.push_lang(key, id);
			method_ids.push(id);
		}

		let methods = ctx.cre.extra(&method_ids);
		let impl_item = hir::Item {
			name: None,
			kind: hir::ItemKind::Impl {
				type_ty: self_ty,
				trait_ty: Some(trait_ty),
				methods,
			},
			path: impl_path,
			vis: hir::ItemVis::Public(hir::SymVis::Internal),
			attr: hir::ItemAttr::empty(),
		}
		.push(ctx.cre);
		ctx.cmap.derived_impls.push(impl_item);
		if let Some(generic) = crate::GenericImpl::generic_in(ctx, self_ty) {
			for method in method_ids {
				ctx.cmap.generic_items.insert(method, generic);
			}
		}

		Status::Success(())
	}

	/// The trait's signature with `Self` and its associated types replaced by `self_ty`.
	fn subst(ctx: &mut Ctx, ty: hir::TypeId, self_ty: hir::TypeId) -> hir::TypeId {
		match ctx.get(ty).kind {
			hir::TypeKind::GenericSelfType | hir::TypeKind::AssociatedType { .. } => self_ty,

			hir::TypeKind::Ref {
				kind,
				ism,
				poly_mut,
				addrspace,
				lifetime,
				view,
			} => {
				let kind = Self::subst(ctx, kind, self_ty);
				ctx.tin
					.ty_ref_full(ctx.cre, kind, ism, poly_mut, addrspace, lifetime, view)
			}

			hir::TypeKind::Fun {
				self_kind,
				args,
				ret,
				named,
			} => {
				let params: Vec<(_, _)> = ctx
					.extra_get(args)
					.map(|id| match *ctx.get(id) {
						hir::Thing::NamedType(name, ty) => (name, ty),
						_ => unreachable!(),
					})
					.collect();
				let params: Vec<hir::ThingId> = params
					.into_iter()
					.map(|(name, ty)| {
						let ty = Self::subst(ctx, ty, self_ty);
						hir::Thing::NamedType(name, ty).push(ctx.cre)
					})
					.collect();
				let args = ctx.cre.extra(&params);
				let self_kind = self_kind.map(|ty| Self::subst(ctx, ty, self_ty));
				let ret = Self::subst(ctx, ret, self_ty);

				hir::Type {
					kind: hir::TypeKind::Fun {
						self_kind,
						args,
						ret,
						named,
					},
					layout: hir::Layout::DST,
					attr: TypeAttr::empty(),
				}
				.push(ctx.cre)
			}

			_ => ty,
		}
	}
}
