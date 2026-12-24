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
	Status::{self, Fail, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir::{self as hir, ExprCategory, PushOkApi};
use qwc_string_interner::Sid;

use qwc_ast as ast;
use crate::{Bounds, Ctx, GenericImpl, ItemLow, TypeMatch, expr_p::Coerce};


pub struct Infer;

/// What an operator does with its left operand.
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum OpUse {
	/// Its value: `a + b`.
	Value,
	/// A place in it that is read: `a[i]`.
	Read,
	/// A place in it that is written or borrowed `&uniq`: `a[i] = x`.
	Write,
}

impl OpUse {
	pub fn place(want_mut: bool) -> Self {
		if want_mut { Self::Write } else { Self::Read }
	}

	/// The order in which the receivers are tried.
	fn rank(self, recv: Receiver) -> Option<u8> {
		match (self, recv) {
			(Self::Value, Receiver::Value) => Some(0),
			(Self::Value, Receiver::Shared) => Some(1),
			(Self::Value, Receiver::Uniq) => Some(2),
			(Self::Read, Receiver::Shared) => Some(0),
			(Self::Read, Receiver::Uniq) => Some(1),
			(Self::Read, Receiver::Value) => Some(2),
			(Self::Write, Receiver::Uniq) => Some(0),
			(Self::Write, _) => None,
		}
	}
}

/// How a method takes `self`.
#[derive(Copy, Clone, PartialEq, Eq)]
enum Receiver {
	Value,
	Shared,
	Uniq,
}

impl Receiver {
	fn of_fun(ctx: &Ctx, fn_ty: hir::TypeId) -> Option<Self> {
		let hir::TypeKind::Fun {
			self_kind: Some(this),
			..
		} = ctx.get(fn_ty).kind
		else {
			return None;
		};
		Some(match ctx.get(this).kind {
			hir::TypeKind::Ref { ism: true, .. } => Self::Uniq,
			hir::TypeKind::Ref { .. } => Self::Shared,
			_ => Self::Value,
		})
	}

	/// How well `this.method()` fits: as it is, then borrowed, then borrowed `&uniq`.
	fn rank_for(self, ctx: &Ctx, this: hir::TypeId) -> Option<u8> {
		match (ctx.get(this).kind, self) {
			(hir::TypeKind::Ref { ism: true, .. }, Self::Uniq) => Some(0),
			(hir::TypeKind::Ref { ism: true, .. }, Self::Shared) => Some(1),
			(hir::TypeKind::Ref { ism: false, .. }, Self::Shared) => Some(0),
			(hir::TypeKind::Ref { .. }, _) => None,
			(_, Self::Value) => Some(0),
			(_, Self::Shared) => Some(1),
			(_, Self::Uniq) => Some(2),
		}
	}
}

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
		let target_ty = match ctx.get(this_ty).kind {
			hir::TypeKind::Ref { kind, .. } => kind,
			_ => this_ty,
		};
		let Some(type_methods) = ctx.type_impls.get(&target_ty) else {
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
				let hir::ItemKind::Impl {
					methods, trait_ty, ..
				} = ctx.cre.get(impl_hir_id).kind
				else {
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
					args: cand_params, ..
				} = ctx.get(cand_fn_ty).kind
				else {
					continue;
				};

				let Some(rank) = Receiver::of_fun(ctx, cand_fn_ty).and_then(|r| r.rank_for(ctx, this_ty))
				else {
					continue;
				};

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
						&mut Summary::new(),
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
					matched.push(((trait_ty.is_some(), rank), cand_method, cand_fn_ty));
				}
			}
		}

		// The methods of the type itself go before those of its traits.
		if let Some(best) = matched.iter().map(|m| m.0).min() {
			matched.retain(|m| m.0 == best);
		}
		if matched.len() == 1 {
			let (_, matched_method, matched_fn_ty) = matched[0];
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
		// What a parameter has by its requirements goes before an impl for every type.
		if !Bounds::is_param(ctx, this_unwrapped)
			&& let Some(methods) = ctx
				.type_impls
				.get(&this_ty)
				.or_else(|| ctx.type_impls.get(&this_unwrapped))
			&& let Some(items) = methods.methods.get(&sid)
		{
			for &item in items {
				if let Success(Some(impl_id)) = ItemLow::low(ctx, sum, item) {
					let hir::ItemKind::Impl {
						type_ty, methods, ..
					} = ctx.cre.get(impl_id).kind
					else {
						unreachable!()
					};
					let Some(method) = ctx
						.cre
						.extra_get(methods)
						.find(|&m| ctx.cre.get(m).name.unwrap() == sid)
					else {
						continue;
					};
					if GenericImpl::generic_of_method(ctx, type_ty, method).is_some() {
						continue;
					}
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

		let pos = ctx.cre.get(current_id).pos;
		let mut methods = Bounds::param_methods(ctx, sum, recv, sid, None, pos);
		methods.retain(|&callee| Self::takes_self(ctx, callee));
		Self::best_for(ctx, this_ty, &mut methods);
		if methods.len() > 1 {
			ret_err!(
				sum,
				Message::error(AMBIGUOUS_METHOD_CALL, Label::new_pos(pos))
			);
		}
		if let Some(&callee) = methods.first() {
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

		let mut methods: Vec<_> = GenericImpl::find(ctx, sum, recv, sid, None)?
			.into_iter()
			.map(|method| Self::method_ref(ctx, method, pos))
			.collect();
		Self::best_for(ctx, this_ty, &mut methods);
		if let Some(&callee) = methods.first() {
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
			&& let hir::TypeKind::DynTrait(iface_ty, _) = ctx.get(dyn_ty).kind
		{
			let methods = Bounds::dyn_methods(ctx, iface_ty);
			let found = methods
				.iter()
				.enumerate()
				.filter(|(_, method)| method.name == sid)
				.map(|(idx, &method)| (idx as u32, method))
				.collect_vec();
			if let Some(&(method_idx, method)) = found.first() {
				let ambiguous = found
					.iter()
					.any(|(_, other)| !Bounds::same(ctx, other.trait_ty, method.trait_ty));
				if ambiguous {
					ret_err!(
						sum,
						Message::error(AMBIGUOUS_METHOD_CALL, Label::new_pos(pos))
					);
				}
				let fn_ty = Bounds::dyn_fun(ctx, sum, dyn_ty, method);
				return hir::Expr {
					kind: hir::ExprKind::BoundIfaceMethod {
						this: current_id,
						iface_ty,
						method_idx,
						fn_ty,
						held: Bounds::returns_held(ctx, method.trait_ty, method.fun),
					},
					category: ExprCategory::RValue,
					ety: ctx.prims.ty_unit,
					pos,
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
				if GenericImpl::generic_of_method(ctx, type_ty, method).is_some() {
					continue;
				}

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

		if let Some((generic, method)) = GenericImpl::find_partial(ctx, sum, recv, sid) {
			let callee = Self::method_ref(ctx, method, pos);
			if Self::takes_self(ctx, callee) {
				let mut bound = hir::Expr {
					kind: hir::ExprKind::BoundSelfMethod {
						callee,
						this: current_id,
					},
					category: ExprCategory::RValue,
					ety: ctx.prims.ty_unit,
					pos,
				};
				let kind = bound.push(ctx.cre);
				bound.kind = hir::ExprKind::GenericRaw { generic, kind };
				return bound.push_ok(ctx.cre);
			}
		}

		// An array has the methods of its slice.
		if let Some(slice) = Coerce::slice_ty(ctx, current_id) {
			let probe = hir::Expr {
				ety: slice,
				..*ctx.cre.get(current_id)
			}
			.push(ctx.cre);
			let bound = Self::lookup_method(ctx, sum, probe, sid)?;
			let method = match ctx.cre.get(bound).kind {
				hir::ExprKind::GenericRaw { kind, .. } => kind,
				_ => bound,
			};
			if let hir::ExprKind::BoundSelfMethod { this, .. } = &mut ctx.cre.get_mut(method).kind {
				*this = current_id;
			}
			return Success(bound);
		}

		Status::Fail
	}

	fn takes_self(ctx: &Ctx, callee: hir::ExprId) -> bool {
		matches!(
			ctx.get(ctx.cre.get(callee).ety).kind,
			hir::TypeKind::Fun {
				self_kind: Some(_),
				..
			}
		)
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

		let methods = Bounds::param_methods(ctx, sum, target_ty, sid, None, pos);
		if methods.len() > 1 {
			ret_err!(
				sum,
				Message::error(AMBIGUOUS_METHOD_CALL, Label::new_pos(pos))
			);
		}
		if let Some(&callee) = methods.first() {
			return Success(callee);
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
					let hir::ItemKind::Impl { type_ty: pat, .. } = ctx.cre.get(impl_id).kind else {
						unreachable!()
					};
					if !GenericImpl::applies(ctx, sum, pat, target_ty) {
						continue;
					}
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

		let method = match GenericImpl::find(ctx, sum, target_ty, sid, None)?.first() {
			Some(&method) => Some(method),
			None => GenericImpl::find_open(ctx, sum, target_unraw_ty, sid),
		};
		if let Some(method) = method {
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

	/// The method `sid` of the operator trait `target_trait` for `this`, and what it returns. Of
	/// impls that differ in the receiver, `want` chooses; a reference also has the ones its target
	/// has for such a reference.
	#[allow(clippy::too_many_arguments)]
	pub fn lookup_op(
		ctx: &mut Ctx,
		sum: &mut Summary,
		target_trait: hir::TypeId,
		this: hir::ExprId,
		rhs: Option<hir::ExprId>,
		sid: Sid,
		want: OpUse,
		pos: Span,
	) -> Status<(hir::ExprId, hir::TypeId)> {
		let this_ty = ctx.resolve_infer(ctx.cre.get(this).ety);
		let rhs_ty = rhs.map(|rhs| ctx.resolve_infer(ctx.cre.get(rhs).ety));

		let rank = |recv| want.rank(recv);
		if let Some(found) = Self::op_method(ctx, sum, target_trait, this_ty, rhs_ty, sid, &rank, pos)?
		{
			return Success(found);
		}
		let hir::TypeKind::Ref { kind, ism, .. } = ctx.get(this_ty).kind else {
			return Fail;
		};
		let write = ism && want == OpUse::Write;
		let rank = |recv| match recv {
			Receiver::Shared => Some(write as u8),
			Receiver::Uniq if ism => Some(!write as u8),
			_ => None,
		};
		match Self::op_method(ctx, sum, target_trait, kind, rhs_ty, sid, &rank, pos)? {
			Some(found) => Success(found),
			None => Fail,
		}
	}

	#[allow(clippy::too_many_arguments)]
	fn op_method(
		ctx: &mut Ctx,
		sum: &mut Summary,
		target_trait: hir::TypeId,
		this_ty: hir::TypeId,
		rhs_ty: Option<hir::TypeId>,
		sid: Sid,
		rank: &dyn Fn(Receiver) -> Option<u8>,
		pos: Span,
	) -> Status<Option<(hir::ExprId, hir::TypeId)>> {
		let target_path = ctx.type_path(target_trait);
		let mut best: Option<(u8, hir::ExprId, hir::TypeId)> = None;

		// Keeps the best so far; true when nothing can be better.
		let mut offer = |ctx: &Ctx, callee: hir::ExprId| {
			let fn_ty = ctx.cre.get(callee).ety;
			let Some(ret) = Self::op_ret(ctx, fn_ty, rhs_ty, pos) else {
				return false;
			};
			let Some(rank) = Receiver::of_fun(ctx, fn_ty).and_then(rank) else {
				return false;
			};
			if best.is_none_or(|(prev, ..)| rank < prev) {
				best = Some((rank, callee, ret));
			}
			rank == 0
		};

		'found: {
			for callee in Bounds::param_methods(ctx, sum, this_ty, sid, target_path, pos) {
				if offer(ctx, callee) {
					break 'found;
				}
			}

			for callee in Bounds::dyn_op_methods(ctx, sum, this_ty, sid, target_path, pos) {
				if offer(ctx, callee) {
					break 'found;
				}
			}

			let local = ctx
				.type_impls
				.get(&this_ty)
				.and_then(|methods| methods.methods.get(&sid))
				.cloned();
			for item in local.into_iter().flatten() {
				if let Success(Some(impl_id)) = ItemLow::low(ctx, sum, item)
					&& let Some(callee) = Self::method_of(ctx, impl_id, target_path, sid, pos)
					&& offer(ctx, callee)
				{
					break 'found;
				}
			}

			let impl_lists = std::iter::once(ctx.cmap.derived_impls.clone())
				.chain(ctx.imods.iter().map(|&cid| ctx.ideps.get(cid).impl_items()))
				.collect::<Vec<_>>();
			for impl_id in impl_lists.into_iter().flatten() {
				let hir::ItemKind::Impl { type_ty, .. } = ctx.get(impl_id).kind else {
					continue;
				};
				if type_ty != this_ty && !TypeMatch::same_instance(ctx, type_ty, this_ty) {
					continue;
				}
				if let Some(callee) = Self::method_of(ctx, impl_id, target_path, sid, pos)
					&& offer(ctx, callee)
				{
					break 'found;
				}
			}

			for method in GenericImpl::find(ctx, sum, this_ty, sid, target_path)? {
				let callee = Self::method_ref(ctx, method, pos);
				if offer(ctx, callee) {
					break 'found;
				}
			}
		}

		Success(best.map(|(_, callee, ret)| (callee, ret)))
	}

	/// The method `sid` of `impl_id` if it is an impl of the trait `of_trait`.
	fn method_of(
		ctx: &mut Ctx,
		impl_id: hir::ItemId,
		of_trait: Option<hir::DefPathId>,
		sid: Sid,
		pos: Span,
	) -> Option<hir::ExprId> {
		let hir::ItemKind::Impl {
			trait_ty: Some(trait_ty),
			methods,
			..
		} = ctx.get(impl_id).kind
		else {
			return None;
		};
		if Some(ctx.base_path(ctx.type_path(trait_ty)?)) != of_trait {
			return None;
		}
		let method = ctx
			.extra_get(methods)
			.find(|&m| ctx.get(m).name == Some(sid))?;
		Some(Self::method_ref(ctx, method, pos))
	}

	fn method_ref(ctx: &mut Ctx, method: hir::ItemId, pos: Span) -> hir::ExprId {
		let hir::ItemKind::Function { kind, .. } = ctx.get(method).kind else {
			unreachable!()
		};
		hir::Expr {
			kind: hir::ExprKind::GlobalRef(method),
			category: ExprCategory::RValue,
			ety: kind,
			pos,
		}
		.push(ctx.cre)
	}

	/// Of the methods `callees`, those whose receiver fits `this` best.
	fn best_for(ctx: &Ctx, this: hir::TypeId, callees: &mut Vec<hir::ExprId>) {
		let rank = |callee: hir::ExprId| {
			let recv = Receiver::of_fun(ctx, ctx.cre.get(callee).ety)?;
			recv.rank_for(ctx, this)
		};
		let Some(best) = callees.iter().filter_map(|&c| rank(c)).min() else {
			return;
		};
		callees.retain(|&c| rank(c) == Some(best));
	}

	/// What a function of type `fn_ty` returns, if it takes the operand `rhs_ty` besides `self`.
	fn op_ret(
		ctx: &Ctx,
		fn_ty: hir::TypeId,
		rhs_ty: Option<hir::TypeId>,
		pos: Span,
	) -> Option<hir::TypeId> {
		let hir::TypeKind::Fun { args, ret, .. } = ctx.get(fn_ty).kind else {
			return None;
		};
		let Some(rhs_ty) = rhs_ty else {
			return (args.count() == 0).then_some(ret);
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
		matched.then_some(ret)
	}
}
