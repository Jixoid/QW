// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Fail, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir::{self as hir, ExprCategory, PushOkApi};
use qwc_string_interner::Sid;

use qwc_ast as ast;
use crate::{Ctx, GenericImpl, ItemLow, TypeMatch};


pub struct Infer;

impl Infer {
	pub fn resolve_method(
		ctx: &mut Ctx,
		sum: &mut Summary,
		this: hir::ExprId,
		callee: hir::ExprId,
		user_args: &[hir::ExprId],
		pos: impl Into<Span>,
	) -> Status<hir::ExprId> {
		let this_ty = ctx.cre.get(this).ety;

		let method_name = if let hir::ExprKind::GlobalRef(item) = ctx.cre.get(callee).kind {
			ctx.get(item).name
		} else {
			None
		};

		let Some(method_name) = method_name else {
			return Status::Success(callee);
		};
		let Some(type_methods) = ctx.type_impls.get(&this_ty) else {
			return Status::Success(callee);
		};
		let Some(cand_impl_items) = type_methods.methods.get(&method_name) else {
			return Status::Success(callee);
		};

		if cand_impl_items.len() <= 1 {
			return Status::Success(callee);
		}

		let pos_span = pos.into();
		let mut matched = vec![];

		for &impl_ast_id in cand_impl_items {
			if let Success(Some(impl_hir_id)) = ItemLow::low(ctx, sum, impl_ast_id) {
				let hir::ItemKind::Impl { methods, .. } = ctx.cre.get(impl_hir_id).kind else {
					continue;
				};
				let Some(cand_method) = ctx
					.cre
					.extra_get(methods)
					.find(|&m| ctx.cre.get(m).name == Some(method_name))
				else {
					continue;
				};
				let hir::ItemKind::Function {
					kind: cand_fn_ty, ..
				} = ctx.cre.get(cand_method).kind
				else {
					continue;
				};
				let hir::TypeKind::Fun {
					self_kind: cand_self,
					args: cand_params,
					..
				} = ctx.get(cand_fn_ty).kind
				else {
					continue;
				};

				if let Some(cand_self_ty) = cand_self
					&& TypeMatch::matches(ctx, sum, cand_self_ty, this_ty, ctx.get(this).pos, None).is_fail()
				{
					continue;
				}

				if cand_params.count() as usize != user_args.len() {
					continue;
				}

				let mut all_match = true;
				for (&user_arg, cand_param) in user_args.iter().zip(ctx.extra_get(cand_params)) {
					let hir::Thing::NamedType(_, cand_param_ty) = *ctx.get(cand_param) else {
						unreachable!()
					};
					let user_ty = ctx.cre.get(user_arg).ety;
					if TypeMatch::matches(
						ctx,
						sum,
						cand_param_ty,
						user_ty,
						ctx.get(user_arg).pos,
						None,
					)
					.is_fail()
					{
						all_match = false;
						break;
					}
				}

				if all_match {
					matched.push((cand_method, cand_fn_ty));
				}
			}
		}

		if matched.len() == 1 {
			let (matched_method, matched_fn_ty) = matched[0];
			Status::Success(
				hir::Expr {
					kind: hir::ExprKind::GlobalRef(matched_method),
					category: ExprCategory::RValue,
					pos: pos_span,
					ety: matched_fn_ty,
				}
				.push(ctx.cre),
			)
		} else if matched.len() > 1 {
			ret_err!(
				sum,
				Message::error(AMBIGUOUS_METHOD_CALL, Label::new_pos(pos_span))
			)
		} else {
			Status::Success(callee)
		}
	}

	pub fn resolve_static_method(
		ctx: &mut Ctx,
		sum: &mut Summary,
		callee: hir::ExprId,
		user_args: &[hir::ExprId],
		pos: impl Into<Span>,
	) -> Status<hir::ExprId> {
		let pos_span = pos.into();
		let hir::ExprKind::GlobalRef(item) = ctx.cre.get(callee).kind else {
			return Status::Success(callee);
		};
		let Some(method_name) = ctx.get(item).name else {
			return Status::Success(callee);
		};

		let check_fn_matches = |ctx: &mut Ctx, fn_ty: hir::TypeId| -> bool {
			let hir::TypeKind::Fun {
				self_kind: None,
				args,
				..
			} = ctx.get(fn_ty).kind
			else {
				return false;
			};
			let param_tys: Vec<hir::TypeId> = {
				let krate = ctx.get_krate(fn_ty.cid());
				krate
					.extra_get(args)
					.map(|pid| {
						let hir::Thing::NamedType(_, pty) = *krate.get(pid) else {
							unreachable!()
						};
						pty
					})
					.collect()
			};
			if param_tys.len() != user_args.len() {
				return false;
			}
			let mut tmp_sum = Summary::new();
			for (&pty, &arg) in param_tys.iter().zip(user_args.iter()) {
				let arg_ty = ctx.cre.get(arg).ety;
				if TypeMatch::matches(ctx, &mut tmp_sum, pty, arg_ty, ctx.cre.get(arg).pos, None).is_fail()
				{
					return false;
				}
			}
			true
		};

		// Fast path: already matches
		if check_fn_matches(ctx, ctx.cre.get(callee).ety) {
			return Status::Success(callee);
		}

		// Find owning type in local type_impls whose lowered impl produced `item`
		let mut candidate_impls: Option<Vec<ast::ItemId>> = None;
		for type_methods in ctx.type_impls.values() {
			if let Some(impls) = type_methods.methods.get(&method_name)
				&& impls.len() > 1
			{
				let owns = impls.iter().any(|&ast_impl| {
					ctx
						.cmap
						.cache_item
						.get(&ast_impl)
						.copied()
						.flatten()
						.is_some_and(|hir_impl| {
							if let hir::ItemKind::Impl { methods, .. } = ctx.cre.get(hir_impl).kind {
								ctx.cre.extra_get(methods).any(|m| m == item)
							} else {
								false
							}
						})
				});
				if owns {
					candidate_impls = Some(impls.clone());
					break;
				}
			}
		}

		let Some(cand_impl_items) = candidate_impls else {
			return Status::Success(callee);
		};

		let mut matched = Vec::new();
		for impl_ast in cand_impl_items {
			if let Success(Some(impl_hir)) = ItemLow::low(ctx, sum, impl_ast) {
				let hir::ItemKind::Impl { methods, .. } = ctx.cre.get(impl_hir).kind else {
					continue;
				};
				let Some(cand_method) = ctx
					.cre
					.extra_get(methods)
					.find(|&m| ctx.cre.get(m).name == Some(method_name))
				else {
					continue;
				};
				let hir::ItemKind::Function {
					kind: cand_fn_ty, ..
				} = ctx.cre.get(cand_method).kind
				else {
					continue;
				};
				if check_fn_matches(ctx, cand_fn_ty) {
					matched.push((cand_method, cand_fn_ty));
				}
			}
		}

		if matched.len() == 1 {
			let (m, fn_ty) = matched[0];
			Status::Success(
				hir::Expr {
					kind: hir::ExprKind::GlobalRef(m),
					category: ExprCategory::RValue,
					pos: pos_span,
					ety: fn_ty,
				}
				.push(ctx.cre),
			)
		} else if matched.len() > 1 {
			ret_err!(
				sum,
				Message::error(AMBIGUOUS_METHOD_CALL, Label::new_pos(pos_span))
			)
		} else {
			Status::Success(callee)
		}
	}

	pub fn lookup_method(
		ctx: &mut Ctx,
		sum: &mut Summary,
		current_id: hir::ExprId,
		sid: Sid,
	) -> Status<hir::ExprId> {
		let this_ty = ctx.cre.get(current_id).ety;
		let this_unwrapped = match ctx.get(this_ty).kind {
			hir::TypeKind::Ref { kind, .. } => kind,
			_ => this_ty,
		};
		if let Some(methods) = ctx
			.type_impls
			.get(&this_ty)
			.or_else(|| ctx.type_impls.get(&this_unwrapped))
			&& let Some(items) = methods.methods.get(&sid)
		{
			for &item in items {
				if let Success(Some(impl_id)) = ItemLow::low(ctx, sum, item) {
					let hir::ItemKind::Impl { methods, .. } = ctx.cre.get(impl_id).kind else {
						unreachable!()
					};
					let Some(method) = ctx
						.cre
						.extra_get(methods)
						.find(|&m| ctx.cre.get(m).name.unwrap() == sid)
					else {
						continue;
					};
					let hir::ItemKind::Function { kind, .. } = ctx.cre.get(method).kind else {
						unreachable!()
					};

					let callee = hir::Expr {
						kind: hir::ExprKind::GlobalRef(method),
						category: ExprCategory::RValue,
						ety: kind,
						pos: ctx.cre.get(current_id).pos,
					}
					.push(ctx.cre);

					return hir::Expr {
						kind: hir::ExprKind::BoundSelfMethod {
							callee,
							this: current_id,
						},
						category: ExprCategory::RValue,
						ety: ctx.prims.ty_unit,
						pos: ctx.cre.get(current_id).pos,
					}
					.push_ok(ctx.cre);
				}
			}
		}

		let this_unwrapped = match ctx.get(this_ty).kind {
			hir::TypeKind::Ref { kind, .. } => kind,
			_ => this_ty,
		};

		let recv = ctx.resolve_infer(this_unwrapped);

		// A literal takes the methods of its default type; `LangOp::literal_method` keeps its type
		// open.
		let default = match ctx.get(recv).kind {
			hir::TypeKind::InferInt(..) => Some(ctx.prims.ty_i32),
			hir::TypeKind::InferFloat(..) => Some(ctx.prims.ty_f64),
			_ => None,
		};
		if let Some(default) = default
			&& let Success(callee) = Self::lookup_static_method(
				ctx,
				&mut Summary::new(),
				default,
				sid,
				ctx.cre.get(current_id).pos,
			) {
			return hir::Expr {
				kind: hir::ExprKind::BoundSelfMethod {
					callee,
					this: current_id,
				},
				category: ExprCategory::RValue,
				ety: ctx.prims.ty_unit,
				pos: ctx.cre.get(current_id).pos,
			}
			.push_ok(ctx.cre);
		}

		if let Some(&method) = GenericImpl::find(ctx, sum, recv, sid, None)?.first() {
			let hir::ItemKind::Function { kind, .. } = ctx.get(method).kind else {
				unreachable!()
			};
			let pos = ctx.cre.get(current_id).pos;
			let callee = hir::Expr {
				kind: hir::ExprKind::GlobalRef(method),
				category: ExprCategory::RValue,
				ety: kind,
				pos,
			}
			.push(ctx.cre);

			return hir::Expr {
				kind: hir::ExprKind::BoundSelfMethod {
					callee,
					this: current_id,
				},
				category: ExprCategory::RValue,
				ety: ctx.prims.ty_unit,
				pos,
			}
			.push_ok(ctx.cre);
		}

		// Dynamic dispatch on `&dyn Trait` / `&uniq dyn Trait`
		if let hir::TypeKind::Ref { kind: dyn_ty, .. } = ctx.get(this_ty).kind
			&& let hir::TypeKind::DynTrait(iface_ty) = ctx.get(dyn_ty).kind
			&& let hir::TypeKind::ItemTrait { methods, .. } = ctx.get(iface_ty).kind
		{
			let found = {
				let krate = ctx.get_krate(iface_ty.cid());
				krate.extra_get(methods).enumerate().find_map(|(idx, mid)| {
					if let hir::Thing::NamedType(name, fn_ty) = *krate.get(mid)
						&& name == sid
					{
						return Some((idx as u32, fn_ty));
					}
					None
				})
			};
			if let Some((method_idx, fn_ty)) = found {
				return hir::Expr {
					kind: hir::ExprKind::BoundIfaceMethod {
						this: current_id,
						iface_ty,
						method_idx,
						fn_ty,
					},
					category: ExprCategory::RValue,
					ety: ctx.prims.ty_unit,
					pos: ctx.cre.get(current_id).pos,
				}
				.push_ok(ctx.cre);
			}
		}

		let impl_lists = std::iter::once(ctx.cmap.derived_impls.clone())
			.chain(ctx.imods.iter().map(|&cid| ctx.ideps.get(cid).impl_items()))
			.collect::<Vec<_>>();
		for impls in impl_lists {
			for impl_id in impls {
				let hir::ItemKind::Impl {
					type_ty, methods, ..
				} = ctx.get(impl_id).kind
				else {
					continue;
				};
				let same_ty = type_ty == this_ty
					|| type_ty == this_unwrapped
					|| (matches!(
						ctx.get(type_ty).kind,
						hir::TypeKind::Float(_)
							| hir::TypeKind::Int(..)
							| hir::TypeKind::ArchInt(_)
							| hir::TypeKind::Bool
							| hir::TypeKind::Char
							| hir::TypeKind::Str
					) && ctx.get(type_ty).kind == ctx.get(this_unwrapped).kind)
					|| TypeMatch::same_instance(ctx, type_ty, this_unwrapped);
				if !same_ty {
					continue;
				}
				let Some(method) = ctx
					.extra_get(methods)
					.find(|&m| ctx.get(m).name == Some(sid))
				else {
					continue;
				};
				let hir::ItemKind::Function { kind, .. } = ctx.get(method).kind else {
					continue;
				};

				let callee = hir::Expr {
					kind: hir::ExprKind::GlobalRef(method),
					category: ExprCategory::RValue,
					ety: kind,
					pos: ctx.cre.get(current_id).pos,
				}
				.push(ctx.cre);

				return hir::Expr {
					kind: hir::ExprKind::BoundSelfMethod {
						callee,
						this: current_id,
					},
					category: ExprCategory::RValue,
					ety: ctx.prims.ty_unit,
					pos: ctx.cre.get(current_id).pos,
				}
				.push_ok(ctx.cre);
			}
		}

		Status::Fail
	}

	/// `V::Case`: the value of a case without payload, or the constructor of one with a payload.
	fn variant_case(ctx: &mut Ctx, ty: hir::TypeId, sid: Sid, pos: Span) -> Option<hir::ExprId> {
		let (case, payload) = {
			let krate = ctx.get_krate(ty.cid());
			let hir::TypeKind::ItemVariant { cases, .. } = krate.get(ty).kind else {
				return None;
			};
			krate
				.extra_get(cases)
				.enumerate()
				.find_map(|(idx, id)| match *krate.get(id) {
					hir::Thing::Case(name, payload, _) if name == sid => Some((idx as u32, payload)),
					_ => None,
				})?
		};

		let kind = if payload == ctx.prims.ty_unit {
			let payload = hir::Expr {
				kind: hir::ExprKind::Const(hir::Const::Unit),
				category: ExprCategory::RValue,
				pos,
				ety: payload,
			}
			.push(ctx.cre);
			hir::ExprKind::VariantNew { case, payload }
		} else {
			hir::ExprKind::VariantCtor { case }
		};

		Some(
			hir::Expr {
				kind,
				category: ExprCategory::RValue,
				pos,
				ety: ty,
			}
			.push(ctx.cre),
		)
	}

	pub fn lookup_static_method(
		ctx: &mut Ctx,
		sum: &mut Summary,
		target_ty: hir::TypeId,
		sid: Sid,
		pos: Span,
	) -> Status<hir::ExprId> {
		let target_unraw_ty = match ctx.get(target_ty).kind {
			hir::TypeKind::GenericRaw { kind, .. } => kind,
			_ => target_ty,
		};

		let found_const = {
			let krate = ctx.get_krate(target_unraw_ty.cid());
			if let hir::TypeKind::ItemEnum { values, .. } | hir::TypeKind::ItemFlag { values, .. } =
				krate.get(target_unraw_ty).kind
			{
				krate.extra_get(values).find_map(|field_id| {
					if let hir::Thing::NamedConst(name, cons) = *krate.get(field_id)
						&& name == sid
					{
						return Some(cons);
					}
					None
				})
			} else {
				None
			}
		};

		if let Some(expr) = Self::variant_case(ctx, target_unraw_ty, sid, pos) {
			return Success(expr);
		}

		if let Some(cons) = found_const {
			return hir::Expr {
				kind: hir::ExprKind::Const(cons),
				category: ExprCategory::RValue,
				pos,
				ety: target_unraw_ty,
			}
			.push_ok(ctx.cre);
		}

		let methods = if let Some(m) = ctx.type_impls.get(&target_ty) {
			Some(m)
		} else if let hir::TypeKind::GenericRaw {
			generic: g1,
			kind: k1,
		} = ctx.get(target_ty).kind
		{
			if let Some(m) = ctx.type_impls.get(&k1) {
				Some(m)
			} else {
				ctx.type_impls.iter().find_map(|(&impl_ty, m)| {
					if let hir::TypeKind::GenericRaw {
						generic: g2,
						kind: k2,
					} = ctx.get(impl_ty).kind
						&& g1 == g2
						&& k1 == k2
					{
						return Some(m);
					}
					None
				})
			}
		} else if let Some(crate::SpecInfo {
			origin: hir::SpecOrigin::Type(template),
			..
		}) = ctx.spec_of_type(target_ty)
		{
			ctx.type_impls.get(&template)
		} else {
			ctx.type_impls.iter().find_map(|(&impl_ty, m)| {
				if let hir::TypeKind::GenericRaw { kind, .. } = ctx.get(impl_ty).kind
					&& kind == target_ty
				{
					return Some(m);
				}
				None
			})
		};

		if let Some(methods) = methods
			&& let Some(items) = methods.methods.get(&sid)
		{
			let mut ordered_items: Vec<ast::ItemId> = items.clone();
			if methods.inherent_methods.contains(&sid) {
				ordered_items.sort_by_key(|&item| {
					if let ast::ItemKind::Impl { trait_ty: None, .. } = ctx.src.get(item).kind {
						0
					} else {
						1
					}
				});
			}

			for item in ordered_items {
				if let Success(Some(impl_id)) = ItemLow::low(ctx, sum, item) {
					let hir::ItemKind::Impl { methods, .. } = ctx.cre.get(impl_id).kind else {
						unreachable!()
					};
					let Some(method) = ctx
						.cre
						.extra_get(methods)
						.find(|&m| ctx.cre.get(m).name.unwrap() == sid)
					else {
						continue;
					};
					let method = GenericImpl::instance(ctx, sum, impl_id, sid, target_ty).unwrap_or(method);
					let hir::ItemKind::Function { kind, .. } = ctx.cre.get(method).kind else {
						unreachable!()
					};

					return hir::Expr {
						kind: hir::ExprKind::GlobalRef(method),
						category: ExprCategory::RValue,
						ety: kind,
						pos,
					}
					.push_ok(ctx.cre);
				}
			}
		}

		let impl_lists = std::iter::once(ctx.cmap.derived_impls.clone())
			.chain(ctx.imods.iter().map(|&cid| ctx.ideps.get(cid).impl_items()))
			.collect::<Vec<_>>();
		for impls in impl_lists {
			for impl_id in impls {
				let hir::ItemKind::Impl {
					type_ty, methods, ..
				} = ctx.get(impl_id).kind
				else {
					continue;
				};
				if type_ty != target_ty
					&& type_ty != target_unraw_ty
					&& !TypeMatch::same_instance(ctx, type_ty, target_ty)
				{
					continue;
				}
				let Some(method) = ctx
					.extra_get(methods)
					.find(|&m| ctx.get(m).name == Some(sid))
				else {
					continue;
				};
				let hir::ItemKind::Function { kind, .. } = ctx.get(method).kind else {
					continue;
				};

				return hir::Expr {
					kind: hir::ExprKind::GlobalRef(method),
					category: ExprCategory::RValue,
					ety: kind,
					pos,
				}
				.push_ok(ctx.cre);
			}
		}

		if let Some(&method) = GenericImpl::find(ctx, sum, target_ty, sid, None)?.first() {
			let hir::ItemKind::Function { kind, .. } = ctx.get(method).kind else {
				unreachable!()
			};
			return hir::Expr {
				kind: hir::ExprKind::GlobalRef(method),
				category: ExprCategory::RValue,
				ety: kind,
				pos,
			}
			.push_ok(ctx.cre);
		}

		ret_err!(
			sum,
			Message::error(
				HAS_NO_FIELD_NAMED_X.args(&[ctx.sin.str(sid)]),
				Label::new_pos(pos)
			)
		)
	}

	pub fn lookup_method_with_trait(
		ctx: &mut Ctx,
		sum: &mut Summary,
		target_trait: hir::TypeId,
		current_id: hir::ExprId,
		rhs_id: hir::ExprId,
		sid: Sid,
		pos: impl Into<Span>,
	) -> Status<(hir::ExprId, hir::TypeId)> {
		let this_ty = ctx.resolve_infer(ctx.cre.get(current_id).ety);
		let rhs_ty = ctx.resolve_infer(ctx.cre.get(rhs_id).ety);
		let pos_span = pos.into();

		let target_path = ctx.type_path(target_trait);

		if let Some(methods) = ctx.type_impls.get(&this_ty)
			&& let Some(items) = methods.methods.get(&sid)
		{
			for &item in items {
				if let Success(Some(impl_id)) = ItemLow::low(ctx, sum, item) {
					let hir::ItemKind::Impl {
						methods, trait_ty, ..
					} = ctx.cre.get(impl_id).kind
					else {
						continue;
					};

					let Some(trait_ty) = trait_ty else {
						continue;
					};

					let Some(impl_path) = ctx.type_path(trait_ty) else {
						continue;
					};
					let impl_path = ctx.base_path(impl_path);

					if Some(impl_path) != target_path {
						continue;
					}

					let Some(method) = ctx
						.cre
						.extra_get(methods)
						.find(|&m| ctx.cre.get(m).name.unwrap() == sid)
					else {
						continue;
					};
					let Some((fn_ty, ret)) = Self::binary_ret(ctx, method, rhs_ty, pos_span) else {
						continue;
					};

					return Success((
						hir::Expr {
							kind: hir::ExprKind::GlobalRef(method),
							category: ExprCategory::RValue,
							ety: fn_ty,
							pos: pos_span,
						}
						.push(ctx.cre),
						ret,
					));
				}
			}
		}

		let impl_lists = std::iter::once(ctx.cmap.derived_impls.clone())
			.chain(ctx.imods.iter().map(|&cid| ctx.ideps.get(cid).impl_items()))
			.collect::<Vec<_>>();
		for impls in impl_lists {
			for impl_id in impls {
				let hir::ItemKind::Impl {
					type_ty,
					trait_ty,
					methods,
				} = ctx.get(impl_id).kind
				else {
					continue;
				};
				if type_ty != this_ty && !TypeMatch::same_instance(ctx, type_ty, this_ty) {
					continue;
				}
				let Some(trait_ty) = trait_ty else {
					continue;
				};

				let Some(impl_path) = ctx.type_path(trait_ty) else {
					continue;
				};
				let impl_path = ctx.base_path(impl_path);

				if Some(impl_path) != target_path {
					continue;
				}

				let Some(method) = ctx
					.extra_get(methods)
					.find(|&m| ctx.get(m).name == Some(sid))
				else {
					continue;
				};
				let Some((fn_ty, ret)) = Self::binary_ret(ctx, method, rhs_ty, pos_span) else {
					continue;
				};

				return Success((
					hir::Expr {
						kind: hir::ExprKind::GlobalRef(method),
						category: ExprCategory::RValue,
						ety: fn_ty,
						pos: pos_span,
					}
					.push(ctx.cre),
					ret,
				));
			}
		}

		for method in GenericImpl::find(ctx, sum, this_ty, sid, target_path)? {
			if let Some((fn_ty, ret)) = Self::binary_ret(ctx, method, rhs_ty, pos_span) {
				return Success((
					hir::Expr {
						kind: hir::ExprKind::GlobalRef(method),
						category: ExprCategory::RValue,
						ety: fn_ty,
						pos: pos_span,
					}
					.push(ctx.cre),
					ret,
				));
			}
		}

		Fail
	}

	/// The type and return type of `method` if it takes one argument that `rhs_ty` fits.
	fn binary_ret(
		ctx: &mut Ctx,
		method: hir::ItemId,
		rhs_ty: hir::TypeId,
		pos: Span,
	) -> Option<(hir::TypeId, hir::TypeId)> {
		let hir::ItemKind::Function { kind: fn_ty, .. } = ctx.get(method).kind else {
			return None;
		};
		let hir::TypeKind::Fun { args, ret, .. } = ctx.get(fn_ty).kind else {
			return None;
		};
		if args.count() != 1 {
			return None;
		}
		let hir::Thing::NamedType(_, param_ty) = *ctx.get(ctx.extra_get(args).next().unwrap()) else {
			return None;
		};
		let unref = |ctx: &Ctx, ty: hir::TypeId| match ctx.get(ty).kind {
			hir::TypeKind::Ref { kind, .. } => kind,
			_ => ty,
		};
		let (param_unref, rhs_unref) = (unref(ctx, param_ty), unref(ctx, rhs_ty));

		let matched = param_ty == rhs_ty
			|| param_unref == rhs_unref
			|| TypeMatch::matches(ctx, &mut Summary::new(), param_ty, rhs_ty, pos, None).is_success()
			|| TypeMatch::matches(ctx, &mut Summary::new(), param_unref, rhs_unref, pos, None)
				.is_success();
		matched.then_some((fn_ty, ret))
	}

	pub fn lookup_method_with_trait_unary(
		ctx: &mut Ctx,
		sum: &mut Summary,
		target_trait: hir::TypeId,
		current_id: hir::ExprId,
		sid: Sid,
		pos: impl Into<Span>,
	) -> Status<(hir::ExprId, hir::TypeId)> {
		let this_ty = ctx.resolve_infer(ctx.cre.get(current_id).ety);
		let pos_span = pos.into();

		let target_path = ctx.type_path(target_trait);

		if let Some(methods) = ctx.type_impls.get(&this_ty)
			&& let Some(items) = methods.methods.get(&sid)
		{
			for &item in items {
				if let Success(Some(impl_id)) = ItemLow::low(ctx, sum, item) {
					let hir::ItemKind::Impl {
						methods, trait_ty, ..
					} = ctx.cre.get(impl_id).kind
					else {
						continue;
					};

					let Some(trait_ty) = trait_ty else {
						continue;
					};

					let Some(impl_path) = ctx.type_path(trait_ty) else {
						continue;
					};
					let impl_path = ctx.base_path(impl_path);

					if Some(impl_path) != target_path {
						continue;
					}

					let Some(method) = ctx
						.cre
						.extra_get(methods)
						.find(|&m| ctx.cre.get(m).name.unwrap() == sid)
					else {
						continue;
					};
					let hir::ItemKind::Function { kind: fn_ty, .. } = ctx.cre.get(method).kind else {
						continue;
					};
					let hir::TypeKind::Fun { args, ret, .. } = ctx.get(fn_ty).kind else {
						continue;
					};

					if args.count() != 0 {
						continue;
					}

					return Success((
						hir::Expr {
							kind: hir::ExprKind::GlobalRef(method),
							category: ExprCategory::RValue,
							ety: fn_ty,
							pos: pos_span,
						}
						.push(ctx.cre),
						ret,
					));
				}
			}
		}

		let impl_lists = std::iter::once(ctx.cmap.derived_impls.clone())
			.chain(ctx.imods.iter().map(|&cid| ctx.ideps.get(cid).impl_items()))
			.collect::<Vec<_>>();
		for impls in impl_lists {
			for impl_id in impls {
				let hir::ItemKind::Impl {
					type_ty,
					trait_ty,
					methods,
				} = ctx.get(impl_id).kind
				else {
					continue;
				};
				if type_ty != this_ty && !TypeMatch::same_instance(ctx, type_ty, this_ty) {
					continue;
				}
				let Some(trait_ty) = trait_ty else {
					continue;
				};

				let Some(impl_path) = ctx.type_path(trait_ty) else {
					continue;
				};
				let impl_path = ctx.base_path(impl_path);

				if Some(impl_path) != target_path {
					continue;
				}

				let Some(method) = ctx
					.extra_get(methods)
					.find(|&m| ctx.get(m).name == Some(sid))
				else {
					continue;
				};
				let hir::ItemKind::Function { kind: fn_ty, .. } = ctx.get(method).kind else {
					continue;
				};
				let hir::TypeKind::Fun { args, ret, .. } = ctx.get(fn_ty).kind else {
					continue;
				};

				if args.count() != 0 {
					continue;
				}

				return Success((
					hir::Expr {
						kind: hir::ExprKind::GlobalRef(method),
						category: ExprCategory::RValue,
						ety: fn_ty,
						pos: pos_span,
					}
					.push(ctx.cre),
					ret,
				));
			}
		}

		for method in GenericImpl::find(ctx, sum, this_ty, sid, target_path)? {
			let hir::ItemKind::Function { kind: fn_ty, .. } = ctx.get(method).kind else {
				continue;
			};
			if let hir::TypeKind::Fun { args, ret, .. } = ctx.get(fn_ty).kind
				&& args.count() == 0
			{
				return Success((
					hir::Expr {
						kind: hir::ExprKind::GlobalRef(method),
						category: ExprCategory::RValue,
						ety: fn_ty,
						pos: pos_span,
					}
					.push(ctx.cre),
					ret,
				));
			}
		}

		Fail
	}
}
