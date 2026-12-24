// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast::{AttrKind, Attribute, Ident};
use qwc_diagnostic::{Label, Message, Span, Status, Summary, msg::*, ret_err};
use qwc_hir::{self as hir, LangKey, LangNs, PushOkApi, TypeAttr};
use qwc_resolve::Resolver;
use qwc_string_interner::Sid;

use crate::{Bounds, Ctx, Specialization, type_p::resolve_p};


/// `![derive(Trait, ...)]`: an impl of each trait whose methods are bound to the operations
/// `fn::<class>::<method>` of the type's class (`int`, `float`, `bool`, `char`, `enum`, `flags`, `struct`), with `Self`, the
/// trait's parameters and its associated types all being the type itself. A trait without methods is
/// derived for any type.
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
			hir::TypeKind::ItemStruct { .. } | hir::TypeKind::ItemTuple { .. } => "struct",
			_ => "",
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

		let raw = trait_ty;
		let trait_ty = Self::trait_of(ctx, sum, raw, self_ty);

		let hir::TypeKind::ItemTrait { methods, .. } = ctx.get(trait_ty).kind else {
			ret_err!(
				sum,
				Message::error(
					EXPECTED_BUT_FOUND.args(&["trait", name.str(ctx.far)]),
					Label::new_pos(name)
				)
			);
		};

		let trait_methods: Vec<(_, _)> = ctx
			.extra_get(methods)
			.filter_map(|id| match *ctx.get(id) {
				hir::Thing::NamedType(name, ty) => Some((name, ty)),
				_ => None,
			})
			.collect();

		if trait_methods.is_empty() {
			ctx
				.cmap
				.written_impls
				.push((self_ty, trait_ty, name.into()));
		} else if class.is_empty() {
			ret_err!(
				sum,
				Message::error(DERIVE_NEEDS_A_TYPE_WITH_OPERATIONS, Label::new_pos(name))
			);
		} else if class == "struct" {
			ctx.cmap.derived_parts.push((self_ty, raw, name.into()));
		}

		let mut ops = Vec::with_capacity(trait_methods.len());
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

			let kind = Self::subst(ctx, fun_ty, None, self_ty);
			ops.push((method, kind, key));
		}

		let method_ids = Self::push_impl(ctx, self_ty, Some(trait_ty), ops);
		if let Some(generic) = crate::GenericImpl::generic_in(ctx, self_ty) {
			for method in method_ids {
				ctx.cmap.generic_items.insert(method, generic);
			}
		}

		Status::Success(())
	}

	/// The trait `raw` whose parameters are all `ty`.
	fn trait_of(ctx: &mut Ctx, sum: &mut Summary, raw: hir::TypeId, ty: hir::TypeId) -> hir::TypeId {
		let hir::TypeKind::GenericRaw { generic, kind } = ctx.get(raw).kind else {
			return raw;
		};
		let mut args = vec![ty.to_any(); Specialization::params(ctx, generic).len()];
		if Specialization::has_receiver(ctx, generic) {
			args[0] = ctx.prims.ty_generic_self_type.to_any();
		}
		Specialization::spec_type(ctx, sum, generic, &args, kind)
	}

	/// Reports the structs with a derived trait that a part of them does not have.
	pub fn check_parts(ctx: &mut Ctx, sum: &mut Summary) {
		for (ty, raw, pos) in std::mem::take(&mut ctx.cmap.derived_parts) {
			for part in Bounds::parts(ctx, ty) {
				// References are read through.
				let part = match ctx.get(part).kind {
					hir::TypeKind::Ref { kind, .. } => kind,
					_ => part,
				};
				let trait_ty = Self::trait_of(ctx, sum, raw, part);
				if !Bounds::implements(ctx, sum, part, trait_ty) {
					let names = [
						"trait",
						&ctx.type_name(sum, trait_ty)[..],
						&ctx.type_name(sum, part),
					];
					let msg = X_NOT_IMPLEMENTED_FOR_TYPE.args(&names);
					sum.add(Message::error(msg, Label::new_pos(pos)));
					break;
				}
			}
		}
	}

	/// Gives the integer `self_ty` the operations of `like` that the compiler emits inline.
	pub fn like(ctx: &mut Ctx, sum: &mut Summary, self_ty: hir::TypeId, like: hir::TypeId) {
		let hir::TypeKind::Int(bits, _) = ctx.get(self_ty).kind else {
			unreachable!()
		};
		let impls: Vec<_> = ctx
			.imods
			.iter()
			.flat_map(|&cid| ctx.ideps.get(cid).impl_items())
			.filter_map(|id| match ctx.get(id).kind {
				hir::ItemKind::Impl {
					type_ty,
					trait_ty,
					methods,
					..
				} if type_ty == like => Some((trait_ty, methods)),
				_ => None,
			})
			.collect();

		for (trait_ty, methods) in impls {
			let methods: Vec<_> = ctx
				.extra_get(methods)
				.filter_map(|id| {
					let it = ctx.get(id);
					let hir::ItemKind::Function { kind, expr: None } = it.kind else {
						return None;
					};
					let key = crate::LangOp::key_of(ctx, id)?;
					crate::LangOp::fits_width(key, bits).then_some((it.name?, kind, key))
				})
				.collect();
			if methods.is_empty() {
				continue;
			}

			let trait_ty = trait_ty.map(|ty| match ctx.spec_of_type(ty) {
				Some(crate::SpecInfo {
					generic,
					origin: hir::SpecOrigin::Type(template),
					args,
				}) => {
					let args: Vec<_> = args
						.into_iter()
						.map(|arg| {
							if arg == like.to_any() {
								self_ty.to_any()
							} else {
								arg
							}
						})
						.collect();
					Specialization::spec_type(ctx, sum, generic, &args, template)
				}
				_ => ty,
			});
			let methods = methods
				.into_iter()
				.map(|(name, kind, key)| (name, Self::subst(ctx, kind, Some(like), self_ty), key))
				.collect::<Vec<_>>();
			Self::push_impl(ctx, self_ty, trait_ty, methods);
		}
	}

	/// An impl whose methods are the operations of their keys.
	fn push_impl(
		ctx: &mut Ctx,
		self_ty: hir::TypeId,
		trait_ty: Option<hir::TypeId>,
		methods: Vec<(Sid, hir::TypeId, LangKey)>,
	) -> Vec<hir::ItemId> {
		let impl_path = ctx.cre.push(hir::DefPath::Impl {
			base: trait_ty
				.and_then(|ty| ctx.type_path(ty))
				.unwrap_or(ctx.path),
			spec: ctx.type_path(self_ty).unwrap_or(ctx.path),
		});

		let mut ids = Vec::with_capacity(methods.len());
		for (name, kind, key) in methods {
			let path = ctx.cre.push(hir::DefPath::Path {
				base: impl_path,
				name,
			});
			let id = hir::Item {
				name: Some(name),
				kind: hir::ItemKind::Function { kind, expr: None },
				path,
				vis: hir::ItemVis::Public(hir::SymVis::Internal),
				attr: hir::ItemAttr::empty(),
			}
			.push(ctx.cre);
			ctx.cre.push_lang(key, id);
			ids.push(id);
		}

		let methods = ctx.cre.extra(&ids);
		let types: Vec<_> = trait_ty
			.map(|ty| crate::Bounds::assoc_names(ctx, ty))
			.unwrap_or_default()
			.into_iter()
			.map(|name| hir::Thing::NamedType(name, self_ty).push(ctx.cre))
			.collect();
		let types = ctx.cre.extra(&types);
		let impl_item = hir::Item {
			name: None,
			kind: hir::ItemKind::Impl {
				type_ty: self_ty,
				trait_ty,
				methods,
				types,
			},
			path: impl_path,
			vis: hir::ItemVis::Public(hir::SymVis::Internal),
			attr: hir::ItemAttr::empty(),
		}
		.push(ctx.cre);
		ctx.cmap.derived_impls.push(impl_item);
		ids
	}

	/// The signature with `Self`, its associated types and `from` replaced by `self_ty`.
	pub fn subst(
		ctx: &mut Ctx,
		ty: hir::TypeId,
		from: Option<hir::TypeId>,
		self_ty: hir::TypeId,
	) -> hir::TypeId {
		if from == Some(ty) {
			return self_ty;
		}
		if let Some(inner) = crate::VariantLow::option_inner(ctx, ty) {
			let inner = Self::subst(ctx, inner, from, self_ty);
			let mut sum = Summary::new();
			return match crate::LangVariant::option(ctx, &mut sum, inner, Span::BUILTIN) {
				Status::Success(ty) => ty,
				Status::Fail => ty,
			};
		}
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
				let kind = Self::subst(ctx, kind, from, self_ty);
				ctx
					.tin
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
						let ty = Self::subst(ctx, ty, from, self_ty);
						hir::Thing::NamedType(name, ty).push(ctx.cre)
					})
					.collect();
				let args = ctx.cre.extra(&params);
				let self_kind = self_kind.map(|ty| Self::subst(ctx, ty, from, self_ty));
				let ret = Self::subst(ctx, ret, from, self_ty);

				hir::Type {
					kind: hir::TypeKind::Fun {
						self_kind,
						args,
						ret,
						named,
					},
					layout: hir::Layout::STATIC,
					attr: TypeAttr::empty(),
				}
				.push(ctx.cre)
			}

			_ => ty,
		}
	}
}
