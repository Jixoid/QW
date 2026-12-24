// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use itertools::{Itertools, izip};
use qwc_diagnostic::{Label, Message, Span, Status, Summary, msg::*, ret_err};
use qwc_comptime::{Evaluator, GetConst};
use qwc_hir::{self as hir, Layout, PushOkApi, TypeAttr};
use qwc_ast as ast;
use rustc_hash::FxHashMap;

use crate::{
	VariantLow, Bounds, Ctx, ExprLow, FunCtx, HiddenSpace, ReqCheck, TypeLow,
	expr_p::Coerce,
	infer_lit::{PendingFloatLit, PendingIntLit},
	generic_impl::GenericImpl,
	type_p::TypeMatch,
};


macro_rules! convert {
	($ctx:ident, $rng:ident, $i:expr, $o:expr $(,)?) => {{
		let vec = $ctx.extra_get($rng).map($i).collect_vec();

		let vec = vec.iter().map($o).collect_vec();

		$ctx.cre.extra(&vec)
	}};
}


/// An instance made while its template had no parts yet.
pub struct OpenInst {
	template: hir::TypeId,
	generic: hir::ItemId,
	args: Vec<hir::AnyId>,
	inst: hir::TypeId,
}

/// An instance of a function whose body was not lowered yet.
pub struct OpenFn {
	template: hir::ItemId,
	generic: hir::ItemId,
	args: Vec<hir::AnyId>,
	inst: hir::ItemId,
}

pub struct Specialization<'a> {
	generic: hir::ItemId,
	args: &'a [hir::AnyId],
}

impl<'a> Specialization<'a> {
	/// How deep instances may be made inside each other.
	const MAX_DEPTH: u32 = 64;
	/// How deep the bodies of function instances may need each other.
	const MAX_FN_DEPTH: u32 = 256;

	pub fn params(ctx: &Ctx, generic: hir::ItemId) -> Vec<hir::Thing> {
		let hir::ItemKind::GenericNS { args, .. } = ctx.get(generic).kind else {
			unreachable!()
		};
		ctx.extra_get(args).map(|id| *ctx.get(id)).collect()
	}

	/// The parameter `N` of a braced argument `{N}`, which a pattern can bind.
	fn unbraced(ctx: &Ctx, expr: hir::ExprId) -> hir::ExprId {
		if let hir::ExprKind::Block {
			stmt,
			expr: Some(inner),
		} = ctx.cre.get(expr).kind
			&& stmt.count() == 0
			&& matches!(ctx.cre.get(inner).kind, hir::ExprKind::GenericExpr { .. })
		{
			return inner;
		}
		expr
	}

	/// Whether `args` are the parameters of `generic` themselves, in order.
	pub fn is_identity(ctx: &Ctx, generic: hir::ItemId, args: &[hir::AnyId]) -> bool {
		args.iter().enumerate().all(|(n, &arg)| match arg.kind() {
			hir::id::NodeKind::Type => matches!(
				ctx.get(hir::TypeId::from_any(arg)).kind,
				hir::TypeKind::GenericType { generic: g, idx } if g == generic && idx as usize == n
			),
			hir::id::NodeKind::Expr => matches!(
				ctx.get(hir::ExprId::from_any(arg)).kind,
				hir::ExprKind::GenericExpr { generic: g, idx } if g == generic && idx as usize == n
			),
			_ => false,
		})
	}

	/// Whether the first parameter is `self`: the receiver of the traits of the block, given as
	/// `Self`, `&Self` or `&uniq Self`.
	pub fn has_receiver(ctx: &Ctx, generic: hir::ItemId) -> bool {
		matches!(
			Self::params(ctx, generic).first(),
			Some(hir::Thing::DefaultType(name, _)) if *name == ctx.sin.sid_self()
		)
	}

	pub fn all_defaulted(ctx: &Ctx, generic: hir::ItemId) -> bool {
		let params = Self::params(ctx, generic);
		!params.is_empty()
			&& params
				.iter()
				.all(|p| matches!(p, hir::Thing::DefaultType(..)))
	}

	pub fn low_args(
		ctx: &mut Ctx,
		sum: &mut Summary,
		fctx: &FunCtx,
		generic: hir::ItemId,
		received: &[ast::AnyId],
		pos: Span,
	) -> Status<Vec<hir::AnyId>> {
		let all_params = Self::params(ctx, generic);
		let args = Self::low_args_for(ctx, sum, fctx, generic, &all_params, received, pos)?;
		Self::check_later(ctx, generic, &args, pos);
		Status::Success(args)
	}

	/// The arguments of the block of a method, given those that the value it is called on does not
	/// fix.
	pub fn low_method_args(
		ctx: &mut Ctx,
		sum: &mut Summary,
		fctx: &FunCtx,
		generic: hir::ItemId,
		receiver: (hir::TypeId, hir::ExprId),
		received: &[ast::AnyId],
		pos: Span,
	) -> Status<Vec<hir::AnyId>> {
		let binds = Self::infer_binds(ctx, sum, generic, &[receiver], None);
		let open: Vec<_> = Self::params(ctx, generic)
			.into_iter()
			.zip(&binds)
			.filter_map(|(param, bind)| bind.is_none().then_some(param))
			.collect();
		let mut written =
			Self::low_args_for(ctx, sum, fctx, generic, &open, received, pos)?.into_iter();
		let args: Vec<_> = binds
			.into_iter()
			.map(|bind| bind.or_else(|| written.next()).unwrap())
			.collect();
		Self::check_later(ctx, generic, &args, pos);
		Status::Success(args)
	}

	/// The arguments for the parameters `all_params` of `generic`.
	fn low_args_for(
		ctx: &mut Ctx,
		sum: &mut Summary,
		fctx: &FunCtx,
		generic: hir::ItemId,
		all_params: &[hir::Thing],
		received: &[ast::AnyId],
		pos: Span,
	) -> Status<Vec<hir::AnyId>> {
		let mut args = Vec::with_capacity(all_params.len());
		// The receiver is not written between `<` and `>`; `Trait(&self, ...)` gives another one.
		let params = if Self::has_receiver(ctx, generic) {
			args.push(ctx.prims.ty_generic_self_type.to_any());
			&all_params[1..]
		} else {
			all_params
		};
		let required = params
			.iter()
			.filter(|p| !matches!(p, hir::Thing::DefaultType(..)))
			.count();

		if received.len() < required || received.len() > params.len() {
			let msg = if required == params.len() {
				FUNCTION_TAKES_X_ARGUMENTS_BUT_X_WERE_SUPPLIED
					.args(&[&params.len().to_string(), &received.len().to_string()])
			} else {
				GENERIC_TAKES_X_TO_X_ARGUMENTS_BUT_X_WERE_SUPPLIED.args(&[
					&required.to_string(),
					&params.len().to_string(),
					&received.len().to_string(),
				])
			};
			ret_err!(sum, Message::error(msg, Label::new_pos(pos)));
		}

		for (&param, &rec_id) in izip!(params, received) {
			let value_ty = match param {
				hir::Thing::Name(_) | hir::Thing::DefaultType(..) => None,
				hir::Thing::NamedType(_, ty) if ty == ctx.prims.ty_type => None,
				hir::Thing::NamedType(_, ty) => Some(ty),
				_ => unreachable!(),
			};

			match (value_ty, rec_id.kind()) {
				(None, ast::id::NodeKind::Type) => {
					let ty = TypeLow::low(ctx, sum, ast::TypeId::from_any(rec_id))?;
					args.push(ty.to_any());
				}

				(Some(expected_ty), ast::id::NodeKind::Expr) => {
					let expr = ExprLow::low(ctx, fctx, sum, ast::ExprId::from_any(rec_id))?;
					let expr_ty = ctx.cre.get(expr).ety;
					TypeMatch::matches(ctx, sum, expected_ty, expr_ty, ctx.cre.get(expr).pos, None)?;
					args.push(Self::unbraced(ctx, expr).to_any());
				}

				(None, ast::id::NodeKind::Expr) => {
					let pos = ctx.src.get(ast::ExprId::from_any(rec_id)).pos;
					ret_err!(
						sum,
						Message::error(
							EXPECTED_BUT_FOUND.args(&["type", "expr"]),
							Label::new_pos(pos)
						)
					);
				}

				(Some(expected_ty), ast::id::NodeKind::Type) => {
					let id = ast::TypeId::from_any(rec_id);
					let pos = ctx.src.get(id).pos;
					if let Some(expr) = TypeLow::low_value_param(ctx, sum, id)? {
						let expr_ty = ctx.cre.get(expr).ety;
						TypeMatch::matches(ctx, sum, expected_ty, expr_ty, pos, None)?;
						args.push(expr.to_any());
						continue;
					}
					ret_err!(
						sum,
						Message::error(
							EXPECTED_BUT_FOUND.args(&["expr", "type"]),
							Label::new_pos(pos)
						)
					);
				}

				_ => unreachable!(),
			}
		}

		for &param in &params[received.len()..] {
			let hir::Thing::DefaultType(_, default) = param else {
				unreachable!()
			};
			let ty = Specialization {
				generic,
				args: &args,
			}
			.sub_spec_type(ctx, sum, default);
			args.push(ty.to_any());
		}
		Status::Success(args)
	}

	/// The callee `kind` of `generic` with the arguments `args`; the value a method is called on
	/// stays as it is.
	pub fn spec_callee(
		ctx: &mut Ctx,
		sum: &mut Summary,
		generic: hir::ItemId,
		args: &[hir::AnyId],
		kind: hir::ExprId,
	) -> hir::ExprId {
		let it = *ctx.cre.get(kind);
		let hir::ExprKind::BoundSelfMethod { callee, this } = it.kind else {
			return Self::spec_expr(ctx, sum, generic, args, kind);
		};
		let callee = Self::spec_expr(ctx, sum, generic, args, callee);
		hir::Expr {
			kind: hir::ExprKind::BoundSelfMethod { callee, this },
			..it
		}
		.push(ctx.cre)
	}

	fn check_later(ctx: &mut Ctx, generic: hir::ItemId, args: &[hir::AnyId], pos: Span) {
		if !Self::is_identity(ctx, generic, args) {
			ctx.cmap.req_checks.push(ReqCheck {
				generic,
				args: args.to_vec(),
				pos,
			});
		}
	}

	/// The arguments of `generic` that a call fixes, given each parameter type with its value; none
	/// if one stays open.
	pub fn infer_args(
		ctx: &mut Ctx,
		sum: &mut Summary,
		generic: hir::ItemId,
		values: &[(hir::TypeId, hir::ExprId)],
		want: Option<(hir::TypeId, hir::TypeId)>,
		pos: Span,
	) -> Option<Vec<hir::AnyId>> {
		let params = Self::params(ctx, generic);
		let binds = Self::infer_binds(ctx, sum, generic, values, want);

		let mut args = vec![];
		for (param, bind) in izip!(params, binds) {
			let arg = match (bind, param) {
				(Some(arg), _) => arg,
				(None, hir::Thing::DefaultType(_, default)) => {
					Self::spec_type(ctx, sum, generic, &args, default).to_any()
				}
				_ => return None,
			};
			args.push(arg);
		}
		Self::check_later(ctx, generic, &args, pos);
		Some(args)
	}

	/// The arguments of `generic` with which `pat` is the type `want`.
	pub fn args_toward(
		ctx: &mut Ctx,
		sum: &mut Summary,
		generic: hir::ItemId,
		pat: hir::TypeId,
		want: hir::TypeId,
	) -> Option<Vec<hir::AnyId>> {
		let binds = Self::infer_binds(ctx, sum, generic, &[], Some((pat, want)));
		binds.into_iter().collect()
	}

	/// The arguments of `generic` that the values fix, each given with its parameter type, and
	/// then the type of the result with the one expected of it.
	pub fn infer_binds(
		ctx: &mut Ctx,
		sum: &mut Summary,
		generic: hir::ItemId,
		values: &[(hir::TypeId, hir::ExprId)],
		want: Option<(hir::TypeId, hir::TypeId)>,
	) -> Vec<Option<hir::AnyId>> {
		let mut binds = vec![None; Self::params(ctx, generic).len()];

		// A number takes the type of the other arguments: `max(x, 5)`.
		let (open, known): (Vec<_>, Vec<_>) = values
			.iter()
			.copied()
			.partition(|&(_, value)| Coerce::is_open(ctx, value));
		let known: Vec<_> = known
			.into_iter()
			.map(|(pat, value)| (pat, ctx.resolve_infer(ctx.cre.get(value).ety)))
			.collect();
		GenericImpl::bind_values(ctx, generic, &known, &mut binds);
		if let Some((pat, want)) = want {
			let want = ctx.resolve_infer(want);
			let is_trait = matches!(ctx.get(want).kind, hir::TypeKind::ItemTrait { .. });
			let inner = VariantLow::option_inner(ctx, want);
			for want in [(!is_trait).then_some(want), inner].into_iter().flatten() {
				if GenericImpl::bind_result(ctx, generic, pat, want, &mut binds) {
					break;
				}
			}
		}
		for (pat, value) in open {
			if let hir::TypeKind::GenericType { idx, .. } = ctx.get(pat).kind
				&& matches!(binds.get(idx as usize), Some(Some(_)))
			{
				continue;
			}
			let ty = Coerce::settled_ty(ctx, value);
			GenericImpl::bind_values(ctx, generic, &[(pat, ty)], &mut binds);
		}

		GenericImpl::bind_reqs(ctx, sum, generic, &mut binds);
		binds
	}

	pub fn spec_type(
		ctx: &mut Ctx,
		sum: &mut Summary,
		generic: hir::ItemId,
		args: &[hir::AnyId],
		kind: hir::TypeId,
	) -> hir::TypeId {
		Specialization { generic, args }.sub_spec_type(ctx, sum, kind)
	}

	pub fn spec_item(
		ctx: &mut Ctx,
		sum: &mut Summary,
		generic: hir::ItemId,
		args: &[hir::AnyId],
		item: hir::ItemId,
	) -> hir::ItemId {
		Specialization { generic, args }.sub_spec_item(ctx, sum, item)
	}

	pub fn spec_expr(
		ctx: &mut Ctx,
		sum: &mut Summary,
		generic: hir::ItemId,
		args: &[hir::AnyId],
		expr: hir::ExprId,
	) -> hir::ExprId {
		Specialization { generic, args }.sub_spec_expr(ctx, sum, expr)
	}


	fn sub_spec_type(&self, ctx: &mut Ctx, sum: &mut Summary, id: hir::TypeId) -> hir::TypeId {
		// Literal types resolved so far are used directly; unresolved ones stay shared with the
		// generic body and are fixed in place by zonking.
		let id = ctx.resolve_infer(id);
		let it = *ctx.get(id);

		match it.kind {
			hir::TypeKind::GenericType { generic, idx } => {
				if generic == self.generic {
					return hir::TypeId::from_any(self.args[idx as usize]);
				} else {
					return id;
				}
			}

			hir::TypeKind::GenericSelfType
			| hir::TypeKind::Unit
			| hir::TypeKind::Never
			| hir::TypeKind::Bool
			| hir::TypeKind::Char
			| hir::TypeKind::Str
			| hir::TypeKind::Int(..)
			| hir::TypeKind::ArchInt(..)
			| hir::TypeKind::Float(..)
			| hir::TypeKind::InferInt(..)
			| hir::TypeKind::InferFloat(..)
			| hir::TypeKind::GenericRaw { .. }
			| hir::TypeKind::Error => return id,

			_ => {}
		}

		let key = (id, self.args.to_vec());
		if let Some(&cached) = ctx.cmap.cache_generic_type.get(&key) {
			return cached;
		}

		// Nominal types are identified by their declaration, not their structure.
		if let Some(path) = it.kind.path() {
			let res = self.sub_spec_nominal(ctx, sum, id, path);
			ctx.cmap.cache_generic_type.insert(key, res);
			return res;
		}

		let id = match it.kind {
			hir::TypeKind::Struct(rng) => {
				let rng = convert!(
					ctx,
					rng,
					|id| {
						if let hir::Thing::NamedType(name, kind) = *ctx.get(id) {
							(name, kind)
						} else {
							unreachable!()
						}
					},
					|&(name, kind)| {
						hir::Thing::NamedType(name, self.sub_spec_type(ctx, sum, kind)).push(ctx.cre)
					},
				);

				hir::Type {
					kind: hir::TypeKind::Struct(rng),
					layout: hir::Layout::STATIC,
					attr: TypeAttr::empty(),
				}
				.push(ctx.cre)
			}

			hir::TypeKind::Tuple(rng) => {
				let rng = convert!(ctx, rng, |id| id, |&id| self.sub_spec_type(ctx, sum, id));

				hir::Type {
					kind: hir::TypeKind::Tuple(rng),
					layout: hir::Layout::STATIC,
					attr: TypeAttr::empty(),
				}
				.push(ctx.cre)
			}

			hir::TypeKind::Ref {
				kind,
				ism,
				poly_mut,
				addrspace,
				lifetime,
				view,
			} => {
				let kind = self.sub_spec_type(ctx, sum, kind);
				let addr = addrspace.map(|id| self.sub_spec_expr(ctx, sum, id));

				ctx
					.tin
					.ty_ref_full(ctx.cre, kind, ism, poly_mut, addr, lifetime, view)
			}

			hir::TypeKind::Ptr {
				kind,
				ism,
				addrspace,
			} => {
				let kind = self.sub_spec_type(ctx, sum, kind);
				let addr = addrspace.map(|id| self.sub_spec_expr(ctx, sum, id));

				ctx.tin.ty_ptr(ctx.cre, kind, ism, addr)
			}

			hir::TypeKind::Meta(kind) => {
				let kind = self.sub_spec_type(ctx, sum, kind);

				ctx.tin.ty_meta(ctx.cre, kind)
			}

			hir::TypeKind::Vector(kind, ext) => {
				let kind = self.sub_spec_type(ctx, sum, kind);
				let ext = self.sub_spec_expr(ctx, sum, ext);

				hir::Type {
					kind: hir::TypeKind::Vector(kind, ext),
					layout: it.layout,
					attr: it.attr,
				}
				.push(ctx.cre)
			}

			hir::TypeKind::VScale(kind) => {
				let kind = self.sub_spec_type(ctx, sum, kind);

				ctx.tin.ty_vscale(ctx.cre, kind)
			}

			hir::TypeKind::Range(kind) => {
				let kind = self.sub_spec_type(ctx, sum, kind);

				ctx.tin.ty_range(ctx.cre, kind)
			}

			hir::TypeKind::TraitFrom { trait_ty, hidden } => {
				let trait_ty = self.sub_spec_type(ctx, sum, trait_ty);
				let hidden = self.sub_spec_type(ctx, sum, hidden);

				ctx.tin.ty_trait_from(ctx.cre, hidden, trait_ty)
			}

			hir::TypeKind::DynTrait(trait_ty, types) => {
				let trait_ty = self.sub_spec_type(ctx, sum, trait_ty);
				let types = convert!(ctx, types, |id| *ctx.get(id), |&thing| {
					let hir::Thing::NamedType(name, ty) = thing else {
						unreachable!()
					};
					hir::Thing::NamedType(name, self.sub_spec_type(ctx, sum, ty)).push(ctx.cre)
				});
				TypeLow::dyn_trait(ctx, trait_ty, types)
			}

			hir::TypeKind::Slice(kind) => {
				let kind = self.sub_spec_type(ctx, sum, kind);

				ctx.tin.ty_slice(ctx.cre, kind)
			}

			hir::TypeKind::Array(kind, ext) => {
				let kind = self.sub_spec_type(ctx, sum, kind);
				let ext = self.sub_spec_expr(ctx, sum, ext);

				hir::Type {
					kind: hir::TypeKind::Array(kind, ext),
					layout: Layout::STATIC,
					attr: TypeAttr::empty(),
				}
				.push(ctx.cre)
			}

			hir::TypeKind::Fun {
				self_kind,
				args,
				ret,
				named,
			} => {
				let args = convert!(
					ctx,
					args,
					|id| {
						if let hir::Thing::NamedType(name, kind) = *ctx.get(id) {
							(name, kind)
						} else {
							unreachable!()
						}
					},
					|&(name, kind)| {
						hir::Thing::NamedType(name, self.sub_spec_type(ctx, sum, kind)).push(ctx.cre)
					},
				);

				let self_kind = self_kind.map(|ty| self.sub_spec_type(ctx, sum, ty));
				hir::Type {
					kind: hir::TypeKind::Fun {
						self_kind,
						args,
						ret: self.sub_spec_type(ctx, sum, ret),
						named,
					},
					layout: Layout::STATIC,
					attr: TypeAttr::empty(),
				}
				.push(ctx.cre)
			}

			hir::TypeKind::AssociatedType { trait_ty, idx } => {
				let trait_ty = self.sub_spec_type(ctx, sum, trait_ty);
				if let hir::TypeKind::TraitFrom {
					hidden,
					trait_ty: of,
				} = ctx.get(trait_ty).kind
					&& let Some(ty) = Bounds::assoc(ctx, sum, hidden, of, idx)
				{
					ctx.cmap.cache_generic_type.insert(key, ty);
					return ty;
				}
				hir::Type {
					kind: hir::TypeKind::AssociatedType { trait_ty, idx },
					layout: it.layout,
					attr: it.attr,
				}
				.push(ctx.cre)
			}

			_ => todo!("{it:#?}"),
		};

		ctx.cmap.cache_generic_type.insert(key, id);
		id
	}

	fn sub_spec_nominal(
		&self,
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: hir::TypeId,
		path: hir::DefPathId,
	) -> hir::TypeId {
		if let Some(spec) = ctx.spec_of_path(path) {
			let hir::SpecOrigin::Type(template) = spec.origin else {
				unreachable!("a type's specialization path must originate from a type")
			};

			let args = self.sub_spec_args(ctx, sum, &spec.args);
			if args == spec.args {
				return id;
			}

			return Specialization {
				generic: spec.generic,
				args: &args,
			}
			.sub_spec_type(ctx, sum, template);
		}

		if self.owns_type(ctx, id) {
			return self.instantiate_nominal(ctx, sum, id, path);
		}

		id
	}

	fn owns_type(&self, ctx: &Ctx, ty: hir::TypeId) -> bool {
		if ctx.cmap.generic_types.get(&ty) == Some(&self.generic) {
			return true;
		}
		let hir::ItemKind::GenericNS { rng, .. } = ctx.get(self.generic).kind else {
			return false;
		};

		ctx.extra_get(rng).any(|item| {
			let hir::ItemKind::Using { kind } = ctx.get(item).kind else {
				return false;
			};
			match ctx.get(kind).kind {
				hir::TypeKind::GenericRaw { kind, .. } => kind == ty,
				_ => kind == ty,
			}
		})
	}

	fn instantiate_nominal(
		&self,
		ctx: &mut Ctx,
		sum: &mut Summary,
		template: hir::TypeId,
		path: hir::DefPathId,
	) -> hir::TypeId {
		let it = *ctx.get(template);
		let spec_path = self.spec_path(ctx, sum, path, hir::SpecOrigin::Type(template));
		let inst = hir::Type {
			kind: it.kind.with_path(spec_path).unwrap(),
			layout: it.layout,
			attr: it.attr,
		}
		.push(ctx.cre);
		ctx
			.cmap
			.cache_generic_type
			.insert((template, self.args.to_vec()), inst);

		if ctx.cmap.open_types.values().any(|&open| open == template) {
			ctx.cmap.open_insts.push(OpenInst {
				template,
				generic: self.generic,
				args: self.args.to_vec(),
				inst,
			});
		} else {
			self.fill_nominal(ctx, sum, template, inst);
		}
		inst
	}

	/// Gives the instances made of `template` while it was open their parts.
	pub fn fill_open(ctx: &mut Ctx, sum: &mut Summary, template: hir::TypeId) {
		while let Some(at) = ctx
			.cmap
			.open_insts
			.iter()
			.position(|open| open.template == template)
		{
			let open = ctx.cmap.open_insts.swap_remove(at);
			let spec = Specialization {
				generic: open.generic,
				args: &open.args,
			};
			spec.fill_nominal(ctx, sum, template, open.inst);
		}
	}

	fn fill_nominal(
		&self,
		ctx: &mut Ctx,
		sum: &mut Summary,
		template: hir::TypeId,
		inst: hir::TypeId,
	) {
		let it = *ctx.get(template);
		let Some(path) = ctx.get(inst).kind.path() else {
			unreachable!()
		};
		if it.kind == hir::TypeKind::Error {
			ctx.cre.get_mut(inst).kind = it.kind;
			return;
		}
		// `struct A { next: ^A<A<T>>; }` has no end.
		if ctx.cmap.spec_depth >= Self::MAX_DEPTH {
			ctx.cre.get_mut(inst).kind = hir::TypeKind::Error;
			let msg = INVALID_VALUE.args(&["cyclic type definition"]);
			let pos = ctx.get_krate(template.cid()).pos(template.to_any());
			sum.add(match pos {
				Some(pos) => Message::error(msg, Label::new_pos(pos)),
				None => Message::error_nopos(msg),
			});
			return;
		}
		ctx.cmap.spec_depth += 1;

		let things = |this: &Self, ctx: &mut Ctx, sum: &mut Summary, rng: hir::ThingRng| {
			let ids = ctx.extra_get(rng).collect_vec();
			let ids = ids
				.into_iter()
				.map(|id| {
					match *ctx.get(id) {
						hir::Thing::NamedType(name, kind) => {
							hir::Thing::NamedType(name, this.sub_spec_type(ctx, sum, kind))
						}
						hir::Thing::Case(name, kind, lang) => {
							hir::Thing::Case(name, this.sub_spec_type(ctx, sum, kind), lang)
						}
						thing => thing,
					}
					.push(ctx.cre)
				})
				.collect_vec();
			ctx.cre.extra(&ids)
		};

		use hir::TypeKind as K;
		let kind = match it.kind {
			K::ItemStruct { fields, path } => K::ItemStruct {
				fields: things(self, ctx, sum, fields),
				path,
			},
			K::ItemTuple { fields, path } => K::ItemTuple {
				fields: convert!(ctx, fields, |id| id, |&id| self.sub_spec_type(ctx, sum, id)),
				path,
			},
			K::ItemTrait {
				methods,
				types,
				reqs,
				defaults,
				path,
			} => K::ItemTrait {
				methods: things(self, ctx, sum, methods),
				types: things(self, ctx, sum, types),
				reqs: convert!(ctx, reqs, |id| id, |&id| self.sub_spec_type(ctx, sum, id)),
				defaults,
				path,
			},
			K::ItemEnum { repr, values, path } => K::ItemEnum {
				repr: self.sub_spec_type(ctx, sum, repr),
				values,
				path,
			},
			K::ItemVariant { cases, path } => K::ItemVariant {
				cases: things(self, ctx, sum, cases),
				path,
			},
			K::ItemFlag { repr, values, path } => K::ItemFlag {
				repr: self.sub_spec_type(ctx, sum, repr),
				values,
				path,
			},
			_ => unreachable!("not a nominal type: {it:#?}"),
		};

		ctx.cre.get_mut(inst).kind = kind.with_path(path).unwrap();
		ctx.cmap.spec_depth -= 1;
	}

	fn spec_path(
		&self,
		ctx: &mut Ctx,
		sum: &mut Summary,
		base: hir::DefPathId,
		origin: hir::SpecOrigin,
	) -> hir::DefPathId {
		let key = self.args_hash(ctx, sum);
		let args = ctx.cre.extra_any(self.args);
		hir::DefPath::Spec {
			base,
			generic: self.generic,
			origin,
			args,
			key,
		}
		.push(ctx.cre)
	}

	fn sub_spec_exprs(&self, ctx: &mut Ctx, sum: &mut Summary, rng: hir::ExprRng) -> hir::ExprRng {
		let ids = ctx.extra_get(rng).collect_vec();
		let ids = ids
			.into_iter()
			.map(|id| self.sub_spec_expr(ctx, sum, id))
			.collect_vec();
		ctx.cre.extra(&ids)
	}

	fn sub_spec_expr(&self, ctx: &mut Ctx, sum: &mut Summary, id: hir::ExprId) -> hir::ExprId {
		let key = (id, self.args.to_vec());
		if let Some(&cached) = ctx.cmap.cache_generic_expr.get(&key) {
			return cached;
		}

		let it = *ctx.get(id);

		if let hir::ExprKind::GenericExpr { generic, idx } = it.kind
			&& generic == self.generic
		{
			return hir::ExprId::from_any(self.args[idx as usize]);
		}

		macro_rules! e {
			($id:expr) => {
				self.sub_spec_expr(ctx, sum, $id)
			};
		}
		macro_rules! t {
			($id:expr) => {
				self.sub_spec_type(ctx, sum, $id)
			};
		}
		macro_rules! r {
			($rng:expr) => {
				self.sub_spec_exprs(ctx, sum, $rng)
			};
		}

		use hir::ExprKind as K;

		let kind = match it.kind {
			K::GenericExpr { generic, idx } => K::GenericExpr { generic, idx },
			K::GenericRaw { generic, kind } => K::GenericRaw {
				generic,
				kind: e!(kind),
			},
			K::Error => K::Error,
			K::Trap => K::Trap,
			K::GpuBuiltin(b) => K::GpuBuiltin(b),
			K::GpuDiscard => K::GpuDiscard,
			K::GpuNonUniform(x) => K::GpuNonUniform(e!(x)),
			K::GpuBarrier(b) => K::GpuBarrier(b),
			K::VariantNew { case, payload } => K::VariantNew {
				case,
				payload: e!(payload),
			},
			K::VariantCtor { case } => K::VariantCtor { case },
			K::VariantIs { val, case } => K::VariantIs { val: e!(val), case },
			K::VariantPayload { val, case } => K::VariantPayload { val: e!(val), case },

			K::Const(hir::Const::Array(ty, rng)) => {
				let ety = t!(it.ety);
				Self::check_vector(ctx, sum, ety, it.pos);
				K::Const(hir::Const::Array(t!(ty), r!(rng)))
			}
			K::Const(c) => K::Const(c),
			K::Repeat { items, count } => {
				let ety = t!(it.ety);
				Self::check_vector(ctx, sum, ety, it.pos);
				let mut count = e!(count);
				if let Some(val) = const_count(ctx, count) {
					count = hir::Expr {
						kind: K::Const(hir::Const::U64(val)),
						..*ctx.get(count)
					}
					.push(ctx.cre);
				}
				K::Repeat {
					items: r!(items),
					count,
				}
			}

			K::Ref(x, ism) => K::Ref(e!(x), ism),
			K::Deref(x, vol) => K::Deref(e!(x), vol),

			K::GlobalRef(item) => K::GlobalRef(self.sub_spec_item(ctx, sum, item)),
			K::LocalRef(idx) => K::LocalRef(idx),

			K::Let { local, init } => K::Let {
				local,
				init: e!(init),
			},
			K::Block { stmt, expr } => K::Block {
				stmt: r!(stmt),
				expr: expr.map(|x| e!(x)),
			},

			K::TypeOf { kind } => K::TypeOf { kind: t!(kind) },
			K::SizeOf(ty) => K::SizeOf(t!(ty)),
			K::AlignOf(ty) => K::AlignOf(t!(ty)),

			K::Assign { lhs, rhs } => K::Assign {
				lhs: e!(lhs),
				rhs: e!(rhs),
			},

			K::Loop { id, blok, elsb } => K::Loop {
				id,
				blok: e!(blok),
				elsb: elsb.map(|x| e!(x)),
			},
			K::Return(x) => K::Return(e!(x)),
			K::Break { target, val } => K::Break {
				target,
				val: val.map(|x| e!(x)),
			},
			K::Continue { target } => K::Continue { target },

			K::If { cond, then, elsb } => K::If {
				cond: e!(cond),
				then: e!(then),
				elsb: elsb.map(|x| e!(x)),
			},

			K::Call { callee, args } => {
				let callee = e!(callee);
				let orig_args: Vec<_> = ctx.extra_get(args).collect();
				let args_vec: Vec<_> = orig_args
					.into_iter()
					.map(|x| self.sub_spec_expr(ctx, sum, x))
					.collect();
				let mut ety = t!(it.ety);
				if let Status::Success(Some(inlined)) =
					crate::LangOp::inline_call(ctx, sum, callee, &args_vec, ety, it.pos)
				{
					return inlined;
				}
				// The method of an impl may leave spaces open that the trait does not mention.
				let callee = match HiddenSpace::op_call(ctx, sum, callee, ety, &args_vec, it.pos) {
					Status::Success((callee, ret)) => {
						ety = ret;
						callee
					}
					Status::Fail => callee,
				};
				let new_id = hir::Expr {
					kind: K::Call {
						callee,
						args: ctx.cre.extra(&args_vec),
					},
					category: it.category,
					pos: it.pos,
					ety,
				}
				.push(ctx.cre);
				ctx.cmap.cache_generic_expr.insert(key, new_id);
				return new_id;
			}
			K::Syscall { args } => K::Syscall { args: r!(args) },
			K::Simd { op, vec_ty, args } => {
				let vec_ty = t!(vec_ty);
				Self::check_vector(ctx, sum, vec_ty, it.pos);
				K::Simd {
					op,
					vec_ty,
					args: r!(args),
				}
			}
			K::TraitMethod {
				self_ty,
				trait_ty,
				idx,
				held,
			} => {
				let (self_ty, trait_ty) = (t!(self_ty), t!(trait_ty));
				match Bounds::method(ctx, sum, self_ty, trait_ty, idx) {
					Some(method) => {
						let hir::ItemKind::Function { kind: ety, .. } = ctx.get(method).kind else {
							unreachable!()
						};
						let new_id = hir::Expr {
							kind: K::GlobalRef(method),
							category: it.category,
							pos: it.pos,
							ety,
						}
						.push(ctx.cre);
						ctx.cmap.cache_generic_expr.insert(key, new_id);
						return new_id;
					}
					None => {
						if GenericImpl::generic_in(ctx, self_ty).is_none() {
							ctx.cmap.missing_methods.push((self_ty, trait_ty, it.pos));
						}
						K::TraitMethod {
							self_ty,
							trait_ty,
							idx,
							held,
						}
					}
				}
			}
			K::BoundSelfMethod { callee, this } => K::BoundSelfMethod {
				callee: e!(callee),
				this: e!(this),
			},
			K::BoundIfaceMethod {
				this,
				iface_ty,
				method_idx,
				fn_ty,
				held,
			} => K::BoundIfaceMethod {
				held,
				this: e!(this),
				iface_ty: t!(iface_ty),
				method_idx,
				fn_ty: t!(fn_ty),
			},
			K::IfaceCall {
				this,
				iface_ty,
				method_idx,
				fn_ty,
				args,
				held,
			} => K::IfaceCall {
				held,
				this: e!(this),
				iface_ty: t!(iface_ty),
				method_idx,
				fn_ty: t!(fn_ty),
				args: r!(args),
			},
			K::FatPtrLen(x) => K::FatPtrLen(e!(x)),
			K::FatPtrData(x) => K::FatPtrData(e!(x)),
			K::StrAsBytes(x) => K::StrAsBytes(e!(x)),
			K::SliceFromRaw { ptr, len } => K::SliceFromRaw {
				ptr: e!(ptr),
				len: e!(len),
			},

			K::Field { target, idx } => K::Field {
				target: e!(target),
				idx,
			},
			K::Index {
				target,
				index,
				volatile,
				checked,
			} => K::Index {
				target: e!(target),
				index: e!(index),
				volatile,
				checked,
			},
			K::CombinatedInit { kind, fields } => K::CombinatedInit {
				kind: t!(kind),
				fields: r!(fields),
			},
			K::VecMath { op, args } => K::VecMath { op, args: r!(args) },
			K::Texture { op, args } => K::Texture { op, args: r!(args) },
			K::Atomic {
				op,
				order,
				fail_order,
				args,
			} => K::Atomic {
				op,
				order,
				fail_order,
				args: r!(args),
			},
			K::AtomicFence(order) => K::AtomicFence(order),
			K::Subgroup { op, args } => K::Subgroup { op, args: r!(args) },

			K::IntArithmetic { op, flg, lhs, rhs } => K::IntArithmetic {
				op,
				flg,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::AssignIntArithmetic { op, flg, lhs, rhs } => K::AssignIntArithmetic {
				op,
				flg,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::IntCondition { op, lhs, rhs } => K::IntCondition {
				op,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::IntLogic { op, lhs, rhs } => K::IntLogic {
				op,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::AssignIntLogic { op, lhs, rhs } => K::AssignIntLogic {
				op,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::IntNeg(x) => K::IntNeg(e!(x)),
			K::IntNot(x) => K::IntNot(e!(x)),
			K::IntSwapBytes(x) => K::IntSwapBytes(e!(x)),
			K::IntAbs(x) => K::IntAbs(e!(x)),
			K::IntMin(a, b) => K::IntMin(e!(a), e!(b)),
			K::IntMax(a, b) => K::IntMax(e!(a), e!(b)),

			K::FloatArithmetic { op, lhs, rhs } => K::FloatArithmetic {
				op,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::AssignFloatArithmetic { op, lhs, rhs } => K::AssignFloatArithmetic {
				op,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::FloatCondition { op, lhs, rhs } => K::FloatCondition {
				op,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::FloatNeg(x) => K::FloatNeg(e!(x)),
			K::FloatAbs(x) => K::FloatAbs(e!(x)),
			K::FloatSqrt(x) => K::FloatSqrt(e!(x)),
			K::FloatFn(op, x) => K::FloatFn(op, e!(x)),
			K::FloatMin(a, b) => K::FloatMin(e!(a), e!(b)),
			K::FloatMax(a, b) => K::FloatMax(e!(a), e!(b)),

			K::BoolCondition { op, lhs, rhs } => K::BoolCondition {
				op,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::BoolLogic { op, lhs, rhs } => K::BoolLogic {
				op,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::BoolNot(x) => K::BoolNot(e!(x)),

			K::IntCast(x) => K::IntCast(e!(x)),
			K::FloatCast(x) => K::FloatCast(e!(x)),
			K::IntToFloatCast(x) => K::IntToFloatCast(e!(x)),
			K::FloatToIntCast(x) => K::FloatToIntCast(e!(x)),

			K::CastToIfaceRef {
				ref_of_expr,
				ref_of_type,
				target_iface,
			} => {
				let (ref_of_type, target_iface) = (t!(ref_of_type), t!(target_iface));
				if GenericImpl::generic_in(ctx, ref_of_type).is_none() {
					Bounds::materialize_dyn(ctx, sum, ref_of_type, target_iface);
				}
				K::CastToIfaceRef {
					ref_of_expr: e!(ref_of_expr),
					ref_of_type,
					target_iface,
				}
			}
			K::CastToTrait { expr, target_trait } => K::CastToTrait {
				expr: e!(expr),
				target_trait: t!(target_trait),
			},
			K::CastToSlice(x) => K::CastToSlice(e!(x)),
			K::CastToPtr { expr } => K::CastToPtr { expr: e!(expr) },
		};

		let new_id = hir::Expr {
			kind,
			category: it.category,
			pos: it.pos,
			ety: t!(it.ety),
		}
		.push(ctx.cre);

		if let hir::ExprKind::Const(_) = it.kind {
			match ctx.get(it.ety).kind {
				hir::TypeKind::InferInt(_) => {
					let mut lits = ctx.cmap.lit_infer.borrow_mut();
					lits.int_lits.push(PendingIntLit {
						expr_id: new_id,
						span: it.pos,
					});
					if lits.negated.contains(&id) {
						lits.negated.insert(new_id);
					}
				}
				hir::TypeKind::InferFloat(_) => {
					ctx
						.cmap
						.lit_infer
						.borrow_mut()
						.float_lits
						.push(PendingFloatLit {
							expr_id: new_id,
							span: it.pos,
						})
				}
				_ => {}
			}
		}

		ctx.cmap.cache_generic_expr.insert(key, new_id);
		new_id
	}

	/// The arguments may give a vector an element or a length it cannot have.
	fn check_vector(ctx: &Ctx, sum: &mut Summary, ty: hir::TypeId, pos: Span) {
		let hir::TypeKind::Vector(elem, len) = ctx.get(ty).kind else {
			return;
		};
		if const_count(ctx, len) == Some(0) {
			sum.add(Message::error(
				INVALID_VALUE.args(&["a vector of 0 lanes"]),
				Label::new_pos(pos),
			));
		}
		if !TypeLow::is_simd_scalar(ctx, elem) {
			let name = ctx.type_name(sum, elem);
			sum.add(Message::error(
				SIMD_REQUIRES_SCALAR_ELEMENT.args(&[&name]),
				Label::new_pos(pos),
			));
		}
	}

	fn owns(&self, ctx: &Ctx, item: hir::ItemId) -> bool {
		if ctx.cmap.generic_items.get(&item) == Some(&self.generic)
			|| HiddenSpace::hidden_of(ctx, item) == Some(self.generic)
		{
			return true;
		}
		let hir::ItemKind::GenericNS { rng, .. } = ctx.get(self.generic).kind else {
			return false;
		};
		ctx.extra_get(rng).any(|id| {
			id == item
				|| matches!(ctx.get(id).kind, hir::ItemKind::Impl { methods, .. }
					if ctx.extra_get(methods).any(|m| m == item))
		})
	}

	fn sub_spec_item(&self, ctx: &mut Ctx, sum: &mut Summary, id: hir::ItemId) -> hir::ItemId {
		let key = (self.generic, id, self.args.to_vec());
		if let Some(&cached) = ctx.cmap.cache_generic_item.get(&key) {
			return cached;
		}

		if !self.owns(ctx, id) {
			if let Some(spec) = ctx.spec_of_path(ctx.get(id).path) {
				let hir::SpecOrigin::Item(origin) = spec.origin else {
					unreachable!("an item's specialization path must originate from an item")
				};

				let args = self.sub_spec_args(ctx, sum, &spec.args);
				// An instance for some spaces is one of an instance for some types.
				let of = if spec.generic == self.generic {
					origin
				} else {
					self.sub_spec_item(ctx, sum, origin)
				};
				if args != spec.args || of != origin {
					return Specialization {
						generic: spec.generic,
						args: &args,
					}
					.sub_spec_item(ctx, sum, of);
				}
			}

			return id;
		}

		let it = *ctx.get(id);

		let new_id = match it.kind {
			hir::ItemKind::Function { .. } => {
				let new_id = self.declare_fn(ctx, sum, id);
				if ctx.cmap.open_fns.contains(&id) {
					self.fill_later(ctx, id, new_id);
				} else {
					self.fill_fn(ctx, sum, id, new_id);
				}
				return new_id;
			}

			hir::ItemKind::Impl {
				type_ty,
				trait_ty,
				methods,
				types,
			} => {
				let path = self.spec_path(ctx, sum, it.path, hir::SpecOrigin::Item(id));
				let type_ty = self.sub_spec_type(ctx, sum, type_ty);
				let trait_ty = trait_ty.map(|ty| self.sub_spec_type(ctx, sum, ty));
				let methods = convert!(ctx, methods, |id| id, |&id| self
					.sub_spec_item(ctx, sum, id));
				let types = convert!(ctx, types, |id| *ctx.get(id), |&thing| {
					let hir::Thing::NamedType(name, ty) = thing else {
						unreachable!()
					};
					hir::Thing::NamedType(name, self.sub_spec_type(ctx, sum, ty)).push(ctx.cre)
				});
				hir::Item {
					kind: hir::ItemKind::Impl {
						type_ty,
						trait_ty,
						methods,
						types,
					},
					path,
					..it
				}
				.push(ctx.cre)
			}

			_ => todo!("{it:#?}"),
		};

		#[allow(unreachable_code)]
		{
			ctx.cmap.cache_generic_item.insert(key, new_id);
			new_id
		}
	}

	/// The instance of the function `id`, still without its body.
	fn declare_fn(&self, ctx: &mut Ctx, sum: &mut Summary, id: hir::ItemId) -> hir::ItemId {
		let it = *ctx.get(id);
		let hir::ItemKind::Function { kind, .. } = it.kind else {
			unreachable!()
		};
		let path = self.spec_path(ctx, sum, it.path, hir::SpecOrigin::Item(id));
		let kind = self.sub_spec_type(ctx, sum, kind);

		// Every crate emits its own private copy of an instance; one that fills only the type
		// parameters still leaves the hidden spaces open.
		let mut attr = it.attr;
		attr.remove(hir::ItemAttr::Entry);
		if HiddenSpace::hidden_of(ctx, id).is_none_or(|hidden| hidden == self.generic) {
			attr.remove(hir::ItemAttr::Template);
		}

		let new_id = hir::Item {
			kind: hir::ItemKind::Function { kind, expr: None },
			name: it.name,
			path,
			vis: hir::ItemVis::Private,
			attr,
		}
		.push(ctx.cre);
		ctx
			.cmap
			.cache_generic_item
			.insert((self.generic, id, self.args.to_vec()), new_id);
		new_id
	}

	fn fill_later(&self, ctx: &mut Ctx, template: hir::ItemId, inst: hir::ItemId) {
		ctx.cmap.open_fns.insert(inst);
		ctx.cmap.open_fn_insts.push(OpenFn {
			template,
			generic: self.generic,
			args: self.args.to_vec(),
			inst,
		});
	}

	fn fill_fn(&self, ctx: &mut Ctx, sum: &mut Summary, template: hir::ItemId, inst: hir::ItemId) {
		let hir::ItemKind::Function { expr, .. } = ctx.get(template).kind else {
			unreachable!()
		};
		if ctx.cmap.fn_depth >= Self::MAX_FN_DEPTH {
			let pos = ctx
				.get_krate(template.cid())
				.pos(template.to_any())
				.unwrap_or(Span::BUILTIN);
			let name = ctx.get(template).name.map_or("_", |name| ctx.sin.str(name));
			sum.add(Message::error(
				X_NEEDS_INSTANCES_WITHOUT_END.args(&[name]),
				Label::new_pos(pos),
			));
			return;
		}
		ctx.cmap.fn_depth += 1;
		ctx.cmap.open_fns.insert(inst);

		let expr = expr.map(|x| self.sub_spec_expr(ctx, sum, x));
		if let hir::ItemKind::Function { expr: slot, .. } = &mut ctx.cre.get_mut(inst).kind {
			*slot = expr;
		}
		if let Some(mut table) = ctx.get_krate(template.cid()).locals(template).cloned() {
			for var in &mut table.vars {
				var.ty = self.sub_spec_type(ctx, sum, var.ty);
			}
			ctx.cre.set_locals(inst, table);
		}
		ctx.cmap.fn_depth -= 1;
		Self::close_fn(ctx, sum, inst);
	}

	/// The function `template` has its body: its instances get theirs.
	pub fn close_fn(ctx: &mut Ctx, sum: &mut Summary, template: hir::ItemId) {
		ctx.cmap.open_fns.remove(&template);
		while let Some(at) = ctx
			.cmap
			.open_fn_insts
			.iter()
			.position(|open| open.template == template)
		{
			let open = ctx.cmap.open_fn_insts.swap_remove(at);
			let spec = Specialization {
				generic: open.generic,
				args: &open.args,
			};
			spec.fill_fn(ctx, sum, template, open.inst);
		}
	}

	/// The instance of the function `item`, which gets its body from `close_fn` or, if `item` has
	/// its own already, from `fill_declared`.
	pub fn declare(
		ctx: &mut Ctx,
		sum: &mut Summary,
		generic: hir::ItemId,
		args: &[hir::AnyId],
		item: hir::ItemId,
	) -> hir::ItemId {
		let spec = Specialization { generic, args };
		let inst = spec.declare_fn(ctx, sum, item);
		spec.fill_later(ctx, item, inst);
		inst
	}

	pub fn fill_declared(ctx: &mut Ctx, sum: &mut Summary, item: hir::ItemId) {
		if !ctx.cmap.open_fns.contains(&item) {
			Self::close_fn(ctx, sum, item);
		}
	}

	fn sub_spec_args(
		&self,
		ctx: &mut Ctx,
		sum: &mut Summary,
		args: &[hir::AnyId],
	) -> Vec<hir::AnyId> {
		args
			.iter()
			.map(|&arg| match arg.kind() {
				hir::id::NodeKind::Type => self
					.sub_spec_type(ctx, sum, hir::TypeId::from_any(arg))
					.to_any(),
				hir::id::NodeKind::Expr => self
					.sub_spec_expr(ctx, sum, hir::ExprId::from_any(arg))
					.to_any(),
				_ => arg,
			})
			.collect()
	}

	fn args_hash(&self, ctx: &mut Ctx, sum: &mut Summary) -> u64 {
		let key = args_key(ctx, sum, self.args);

		key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
			(h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3)
		})
	}
}


fn type_key(ctx: &mut Ctx, sum: &mut Summary, ty: hir::TypeId) -> String {
	let ty = ctx.resolve_infer(ty);

	if let Some(spec) = ctx.spec_of_type(ty) {
		let path = ctx.get(ty).kind.path().unwrap();
		let base = ctx.base_path(path);
		return format!(
			"{}<{}>",
			ctx.poit_path(base),
			args_key(ctx, sum, &spec.args)
		);
	}

	use hir::TypeKind as K;
	match ctx.get(ty).kind {
		K::Ref { kind, ism, .. } => {
			format!(
				"&{}{}",
				if ism { "uniq " } else { "" },
				type_key(ctx, sum, kind)
			)
		}
		K::Ptr { kind, ism, .. } => {
			format!(
				"^{}{}",
				if ism { "mut " } else { "" },
				type_key(ctx, sum, kind)
			)
		}
		K::Slice(kind) => format!("[{}]", type_key(ctx, sum, kind)),
		K::Array(kind, ext) => format!("[{};{}]", type_key(ctx, sum, kind), expr_key(ctx, ext)),
		K::Vector(kind, ext) => format!("[{}*{}]", type_key(ctx, sum, kind), expr_key(ctx, ext)),
		K::VScale(kind) => format!("[{}*]", type_key(ctx, sum, kind)),
		K::Tuple(rng) => {
			let parts = ctx.extra_get(rng).collect_vec();
			let parts = parts.into_iter().map(|t| type_key(ctx, sum, t)).join(",");
			format!("({parts})")
		}
		K::Fun { .. } => {
			let (params, ret) = ctx.sign_of(ty).unwrap();
			let params = params.into_iter().map(|t| type_key(ctx, sum, t)).join(",");
			format!("fun({params})->{}", type_key(ctx, sum, ret))
		}
		kind => match kind.path() {
			Some(path) => ctx.poit_path(path).to_string(),
			None => ctx.type_name(sum, ty),
		},
	}
}

fn args_key(ctx: &mut Ctx, sum: &mut Summary, args: &[hir::AnyId]) -> String {
	args
		.iter()
		.map(|&arg| match arg.kind() {
			hir::id::NodeKind::Type => type_key(ctx, sum, hir::TypeId::from_any(arg)),
			hir::id::NodeKind::Expr => expr_key(ctx, hir::ExprId::from_any(arg)),
			_ => unreachable!(),
		})
		.join(",")
}

fn expr_key(ctx: &Ctx, id: hir::ExprId) -> String {
	match const_arg(ctx, id) {
		Some(c) => format!("{c:?}"),
		None => format!("{id:?}"),
	}
}

pub(crate) fn const_count(ctx: &Ctx, id: hir::ExprId) -> Option<u64> {
	const_arg(ctx, id)?.get_u64(&mut Summary::new()).ok()
}

pub(crate) fn const_arg(ctx: &Ctx, id: hir::ExprId) -> Option<hir::Const> {
	let mut scratch = Summary::new();
	match Evaluator::new(ctx.cre, ctx.ideps).eval(&mut scratch, id) {
		Status::Success(c) => Some(c),
		Status::Fail => None,
	}
}


/// A count as a sum of products of value parameters, so that `N * 2` is `N + N`.
#[derive(PartialEq, Eq)]
pub struct Count(FxHashMap<Vec<(u32, hir::ItemId)>, i128>);

impl Count {
	pub fn of(ctx: &Ctx, id: hir::ExprId) -> Option<Self> {
		use hir::{ExprKind::*, IntArithmeticOp as Op};

		let terms = match ctx.get(id).kind {
			GenericExpr { generic, idx } => FxHashMap::from_iter([(vec![(idx, generic)], 1)]),
			IntArithmetic {
				op: op @ (Op::Add | Op::Sub | Op::Mul),
				lhs,
				rhs,
				..
			} => {
				let (Self(lhs), Self(rhs)) = (Self::of(ctx, lhs)?, Self::of(ctx, rhs)?);
				let mut terms = FxHashMap::default();
				let mut add = |key, val: i128| {
					let sum = terms.entry(key).or_insert(0i128);
					*sum = sum.checked_add(val)?;
					Some(())
				};
				if op == Op::Mul {
					for (a, x) in &lhs {
						for (b, y) in &rhs {
							let mut key = [&a[..], &b[..]].concat();
							key.sort_by_key(|&(idx, _)| idx);
							add(key, x.checked_mul(*y)?)?;
						}
					}
				} else {
					for (key, val) in lhs {
						add(key, val)?;
					}
					for (key, val) in rhs {
						add(key, if op == Op::Sub { -val } else { val })?;
					}
				}
				terms
			}
			_ => FxHashMap::from_iter([(vec![], const_count(ctx, id)? as i128)]),
		};
		Some(Self(terms.into_iter().filter(|&(_, n)| n != 0).collect()))
	}
}
