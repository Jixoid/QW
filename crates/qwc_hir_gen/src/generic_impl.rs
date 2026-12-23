// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{
	Status::{self, Success},
	Summary,
};
use qwc_hir as hir;
use qwc_string_interner::Sid;

use crate::{Bounds, Ctx, ItemLow, Specialization};


/// Impls written in a `generic<...>` block: their type is a pattern over the block's parameters,
/// and a method found through one is the instance for the arguments the receiver fixes.
pub struct GenericImpl;

impl GenericImpl {
	/// The methods `sid` of the generic impls whose type matches `ty`, specialized for it; with
	/// `of_trait`, only those of the impls of that trait.
	pub fn find(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ty: hir::TypeId,
		sid: Sid,
		of_trait: Option<hir::DefPathId>,
	) -> Status<Vec<hir::ItemId>> {
		let mut found = vec![];
		let local: Vec<_> = ctx
			.type_impls
			.iter()
			.filter_map(|(&pat, methods)| methods.methods.get(&sid).map(|items| (pat, items.clone())))
			.collect();
		for (pat, items) in local {
			if Self::args(ctx, pat, ty).is_none() {
				continue;
			}
			for item in items {
				if let Success(Some(impl_id)) = ItemLow::low(ctx, sum, item)
					&& Self::is_of(ctx, impl_id, of_trait)
					&& let Some(method) = Self::instance(ctx, sum, impl_id, sid, ty)
				{
					found.push(method);
				}
			}
		}

		let deps: Vec<_> = ctx
			.imods
			.iter()
			.flat_map(|&cid| ctx.ideps.get(cid).impl_items())
			.collect();
		for impl_id in deps {
			if Self::is_of(ctx, impl_id, of_trait)
				&& let Some(method) = Self::instance(ctx, sum, impl_id, sid, ty)
			{
				found.push(method);
			}
		}

		Success(found)
	}

	fn is_of(ctx: &Ctx, impl_id: hir::ItemId, of_trait: Option<hir::DefPathId>) -> bool {
		let Some(of_trait) = of_trait else {
			return true;
		};
		let hir::ItemKind::Impl {
			trait_ty: Some(trait_ty),
			..
		} = ctx.get(impl_id).kind
		else {
			return false;
		};
		ctx.type_path(trait_ty).map(|path| ctx.base_path(path)) == Some(of_trait)
	}

	/// The method `sid` of `impl_id`, for the receiver type `ty`. A method of an impl that is not
	/// generic is returned as is when the types are the same.
	pub fn instance(
		ctx: &mut Ctx,
		sum: &mut Summary,
		impl_id: hir::ItemId,
		sid: Sid,
		ty: hir::TypeId,
	) -> Option<hir::ItemId> {
		let hir::ItemKind::Impl {
			type_ty, methods, ..
		} = ctx.get(impl_id).kind
		else {
			return None;
		};
		let method = ctx
			.extra_get(methods)
			.find(|&m| ctx.get(m).name == Some(sid))?;
		let (generic, args) = Self::args(ctx, type_ty, ty)?;
		if !Bounds::satisfied(ctx, sum, generic, &args) {
			return None;
		}
		Some(Specialization::spec_item(ctx, sum, generic, &args, method))
	}

	/// The arguments that make the impl `pat: pat_trait` one of `ty: trait_ty`, and the generic
	/// they are for; none for an impl outside a generic block.
	pub fn bind_impl(
		ctx: &Ctx,
		(pat, pat_trait): (hir::TypeId, hir::TypeId),
		(ty, trait_ty): (hir::TypeId, hir::TypeId),
	) -> Option<(Option<hir::ItemId>, Vec<hir::AnyId>)> {
		let generic =
			Self::generic_of_pattern(ctx, pat, ty).or_else(|| Self::generic_in(ctx, pat_trait));
		let Some(generic) = generic else {
			let fits = Bounds::same(ctx, pat, ty) && Bounds::same(ctx, pat_trait, trait_ty);
			return fits.then_some((None, vec![]));
		};
		let args = Self::bind_all(ctx, generic, &[(pat, ty), (pat_trait, trait_ty)])?;
		Some((Some(generic), args))
	}

	fn generic_of_pattern(ctx: &Ctx, pat: hir::TypeId, ty: hir::TypeId) -> Option<hir::ItemId> {
		Self::generic_in(ctx, pat)
			.or_else(|| ctx.cmap.generic_types.get(&pat).copied())
			.or_else(|| {
				let spec = ctx.spec_of_type(ty)?;
				(spec.origin == hir::SpecOrigin::Type(pat)).then_some(spec.generic)
			})
	}

	/// The generic and its arguments that make the pattern `pat` the type `ty`.
	fn args(ctx: &Ctx, pat: hir::TypeId, ty: hir::TypeId) -> Option<(hir::ItemId, Vec<hir::AnyId>)> {
		let generic = Self::generic_of_pattern(ctx, pat, ty)?;
		Some((generic, Self::bind_all(ctx, generic, &[(pat, ty)])?))
	}

	fn bind_all(
		ctx: &Ctx,
		generic: hir::ItemId,
		pairs: &[(hir::TypeId, hir::TypeId)],
	) -> Option<Vec<hir::AnyId>> {
		let hir::ItemKind::GenericNS { args, .. } = ctx.get(generic).kind else {
			return None;
		};
		let mut binds = vec![None; args.count() as usize];
		for &(pat, ty) in pairs {
			if !Self::unify(ctx, generic, pat, ty, &mut binds) {
				return None;
			}
		}
		binds.into_iter().collect()
	}

	/// The arguments of `generic` that the values given for its parameters fix, as far as they
	/// do. What does not fit is left to the check of the call.
	pub fn bind_values(
		ctx: &Ctx,
		generic: hir::ItemId,
		pairs: &[(hir::TypeId, hir::TypeId)],
		binds: &mut [Option<hir::AnyId>],
	) {
		use hir::TypeKind as K;

		for &(pat, ty) in pairs {
			let (pat, ty) = match (ctx.get(pat).kind, ctx.get(ty).kind) {
				// `&uniq T` is taken as `&T`, and a reference to an array as one to a slice.
				(K::Ref { kind: a, .. }, K::Ref { kind: b, .. }) => {
					match (ctx.get(a).kind, ctx.get(b).kind) {
						(K::Slice(a), K::Array(b, _)) => (a, b),
						_ => (a, b),
					}
				}
				_ => (pat, ty),
			};
			Self::unify(ctx, generic, pat, ty, binds);
		}
	}

	/// Whether the requirements of the block of an impl of `pat` hold for `ty`.
	pub fn applies(ctx: &mut Ctx, sum: &mut Summary, pat: hir::TypeId, ty: hir::TypeId) -> bool {
		match Self::args(ctx, pat, ty) {
			Some((generic, args)) => Bounds::satisfied(ctx, sum, generic, &args),
			None => true,
		}
	}

	/// The generic whose parameter `ty` names.
	pub(crate) fn generic_in(ctx: &Ctx, ty: hir::TypeId) -> Option<hir::ItemId> {
		use hir::TypeKind as K;

		match ctx.get(ty).kind {
			K::GenericType { generic, .. } => Some(generic),
			K::Ref { kind, .. }
			| K::Ptr { kind, .. }
			| K::Slice(kind)
			| K::VScale(kind)
			| K::Meta(kind) => Self::generic_in(ctx, kind),
			K::Array(kind, len) | K::Vector(kind, len) => {
				Self::generic_in(ctx, kind).or_else(|| Self::generic_in_expr(ctx, len))
			}
			K::Tuple(items) => ctx.extra_get(items).find_map(|t| Self::generic_in(ctx, t)),
			_ => ctx.spec_of_type(ty).and_then(|spec| {
				spec.args.iter().find_map(|&arg| match arg.kind() {
					hir::id::NodeKind::Type => Self::generic_in(ctx, hir::TypeId::from_any(arg)),
					_ => Self::generic_in_expr(ctx, hir::ExprId::from_any(arg)),
				})
			}),
		}
	}

	/// The generic whose parameter the count `id` depends on.
	pub(crate) fn generic_in_expr(ctx: &Ctx, id: hir::ExprId) -> Option<hir::ItemId> {
		let kind = ctx.get(id).kind;
		if let hir::ExprKind::GenericExpr { generic, .. } = kind {
			return Some(generic);
		}
		let mut found = None;
		kind.for_each_child(ctx.get_krate(id.cid()), |child| {
			found = found.or_else(|| Self::generic_in_expr(ctx, child));
		});
		found
	}

	fn bind(ctx: &Ctx, binds: &mut [Option<hir::AnyId>], idx: u32, arg: hir::AnyId) -> bool {
		match binds.get_mut(idx as usize) {
			Some(slot @ None) => {
				*slot = Some(arg);
				true
			}
			Some(Some(prev)) => Bounds::same_arg(ctx, *prev, arg),
			None => false,
		}
	}

	fn unify(
		ctx: &Ctx,
		generic: hir::ItemId,
		pat: hir::TypeId,
		ty: hir::TypeId,
		binds: &mut [Option<hir::AnyId>],
	) -> bool {
		use hir::TypeKind as K;

		match (ctx.get(pat).kind, ctx.get(ty).kind) {
			(K::GenericType { generic: g, idx }, _) if g == generic => {
				Self::bind(ctx, binds, idx, ty.to_any())
			}

			(
				K::Ref {
					kind: a, ism: m1, ..
				},
				K::Ref {
					kind: b, ism: m2, ..
				},
			)
			| (
				K::Ptr {
					kind: a, ism: m1, ..
				},
				K::Ptr {
					kind: b, ism: m2, ..
				},
			) => m1 == m2 && Self::unify(ctx, generic, a, b, binds),

			(K::Slice(a), K::Slice(b)) | (K::Meta(a), K::Meta(b)) | (K::VScale(a), K::VScale(b)) => {
				Self::unify(ctx, generic, a, b, binds)
			}

			(K::Array(a, n1), K::Array(b, n2)) | (K::Vector(a, n1), K::Vector(b, n2)) => {
				Self::unify_expr(ctx, generic, n1, n2, binds) && Self::unify(ctx, generic, a, b, binds)
			}

			(K::Tuple(a), K::Tuple(b)) => {
				a.count() == b.count()
					&& ctx
						.extra_get(a)
						.zip(ctx.extra_get(b))
						.collect::<Vec<_>>()
						.into_iter()
						.all(|(a, b)| Self::unify(ctx, generic, a, b, binds))
			}

			_ => {
				let Some((origin, args)) = Bounds::instance_of(ctx, ty) else {
					return Bounds::same(ctx, pat, ty);
				};

				let Some((pat_origin, pat_args)) = Bounds::instance_of(ctx, pat) else {
					// The template itself, written in a block of another crate.
					return origin == hir::SpecOrigin::Type(pat)
						&& args
							.iter()
							.enumerate()
							.all(|(idx, &arg)| Self::bind(ctx, binds, idx as u32, arg));
				};

				// An instance of the same template whose arguments name the parameters.
				pat_origin == origin
					&& pat_args.len() == args.len()
					&& pat_args.iter().zip(&args).all(|(&a, &b)| match a.kind() {
						hir::id::NodeKind::Type if b.kind() == a.kind() => Self::unify(
							ctx,
							generic,
							hir::TypeId::from_any(a),
							hir::TypeId::from_any(b),
							binds,
						),
						hir::id::NodeKind::Expr if b.kind() == a.kind() => Self::unify_expr(
							ctx,
							generic,
							hir::ExprId::from_any(a),
							hir::ExprId::from_any(b),
							binds,
						),
						_ => a == b,
					})
			}
		}
	}

	fn unify_expr(
		ctx: &Ctx,
		generic: hir::ItemId,
		pat: hir::ExprId,
		expr: hir::ExprId,
		binds: &mut [Option<hir::AnyId>],
	) -> bool {
		if let hir::ExprKind::GenericExpr { generic: g, idx } = ctx.get(pat).kind
			&& g == generic
		{
			return Self::bind(ctx, binds, idx, expr.to_any());
		}
		Bounds::same_arg(ctx, pat.to_any(), expr.to_any())
	}
}
