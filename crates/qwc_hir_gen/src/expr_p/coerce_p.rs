// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{Span, Status, Status::*, Summary};
use qwc_hir::{self as hir, ExprCategory, PushOkApi};

use super::variant_p::VariantLow;
use crate::{Bounds, TypeMatch, hgen::Ctx};


/// A value where a type is expected.
pub struct Coerce;

impl Coerce {
	/// `expr` as a value of the type `want`: a reference to an array becomes one to a slice, any
	/// other type has to match.
	pub fn to(
		ctx: &mut Ctx,
		sum: &mut Summary,
		want: hir::TypeId,
		expr: hir::ExprId,
		pos: Span,
	) -> Status<hir::ExprId> {
		let expr = Self::toward_param(ctx, want, expr);
		let pos = Self::value_pos(ctx, expr).unwrap_or(pos);
		TypeMatch::matches(ctx, sum, want, ctx.cre.get(expr).ety, pos, None)?;
		Success(expr)
	}

	/// Where the value of the block or branches `expr` is written.
	fn value_pos(ctx: &Ctx, expr: hir::ExprId) -> Option<Span> {
		let value = match ctx.cre.get(expr).kind {
			hir::ExprKind::Block { expr, .. } => expr?,
			hir::ExprKind::If {
				then,
				elsb: Some(elsb),
				..
			} => match ctx.cre.get(then).ety == ctx.prims.ty_never {
				true => elsb,
				false => then,
			},
			_ => return None,
		};
		Self::value_pos(ctx, value).or(Some(ctx.cre.get(value).pos))
	}

	/// `expr` turned into what the parameter type `want` takes, which is matched later.
	pub fn toward_param(ctx: &mut Ctx, want: hir::TypeId, expr: hir::ExprId) -> hir::ExprId {
		let expr = Self::present(ctx, want, expr);
		let expr = Self::fill_empty(ctx, want, expr);
		Self::toward(ctx, want, expr)
	}

	/// `expr` as the present value of `want`, if that is `?T` and `expr` a `T`.
	fn present(ctx: &mut Ctx, want: hir::TypeId, expr: hir::ExprId) -> hir::ExprId {
		let want = ctx.resolve_infer(want);
		let Some(inner) = VariantLow::option_inner(ctx, want) else {
			return expr;
		};
		let have = ctx.resolve_infer(ctx.cre.get(expr).ety);
		let is_option = |ty| VariantLow::option_inner(ctx, ty).is_some();
		if [ctx.prims.ty_never, ctx.prims.ty_error].contains(&have)
			|| Bounds::same(ctx, want, have)
			|| is_option(have) && !is_option(inner)
		{
			return expr;
		}
		let val = Self::toward_param(ctx, inner, expr);
		let (ty, pos) = (ctx.cre.get(val).ety, ctx.cre.get(val).pos);
		match TypeMatch::matches(ctx, &mut Summary::new(), inner, ty, pos, None) {
			Success(()) => VariantLow::some(ctx, want, val),
			Fail => expr,
		}
	}

	/// `[]`, or a reference to it, with the elements `want` has.
	fn fill_empty(ctx: &mut Ctx, want: hir::TypeId, expr: hir::ExprId) -> hir::ExprId {
		let it = *ctx.cre.get(expr);
		match (it.kind, ctx.get(want).kind) {
			(
				hir::ExprKind::Const(hir::Const::Array(_, items)),
				hir::TypeKind::Array(elem, _) | hir::TypeKind::Slice(elem),
			) if items.count() == 0 => {
				let ty = *ctx.get(it.ety);
				let hir::TypeKind::Array(_, len) = ty.kind else {
					return expr;
				};
				let ety = hir::Type {
					kind: hir::TypeKind::Array(elem, len),
					..ty
				}
				.push(ctx.cre);
				let kind = hir::ExprKind::Const(hir::Const::Array(elem, items));
				hir::Expr { kind, ety, ..it }.push(ctx.cre)
			}
			(hir::ExprKind::Ref(inner, ism), hir::TypeKind::Ref { kind, .. }) => {
				let filled = Self::fill_empty(ctx, kind, inner);
				if filled == inner {
					return expr;
				}
				let ty = ctx.cre.get(filled).ety;
				let ety = ctx.tin.ty_ref(ctx.cre, ty, ism, None);
				let kind = hir::ExprKind::Ref(filled, ism);
				hir::Expr { kind, ety, ..it }.push(ctx.cre)
			}
			_ => expr,
		}
	}

	/// `expr` as a reference to a slice if `want` is one and it refers to an array.
	pub fn toward(ctx: &mut Ctx, want: hir::TypeId, expr: hir::ExprId) -> hir::ExprId {
		let hir::TypeKind::Ref { kind, .. } = ctx.get(ctx.resolve_infer(want)).kind else {
			return expr;
		};
		let hir::TypeKind::Slice(want) = ctx.get(kind).kind else {
			return expr;
		};
		if let Some(elem) = Self::array_elem(ctx, expr) {
			let pos = ctx.cre.get(expr).pos;
			let _ = TypeMatch::matches(ctx, &mut Summary::new(), want, elem, pos, None);
		}
		Self::slice_of(ctx, expr).unwrap_or(expr)
	}

	/// Whether the type of `expr` has numbers whose type is not known yet.
	pub fn is_open(ctx: &Ctx, expr: hir::ExprId) -> bool {
		Self::is_open_ty(ctx, ctx.cre.get(expr).ety)
	}

	fn is_open_ty(ctx: &Ctx, ty: hir::TypeId) -> bool {
		use hir::TypeKind as K;

		match ctx.get(ctx.resolve_infer(ty)).kind {
			K::InferInt(..) | K::InferFloat(..) => true,
			K::Array(kind, _) | K::Ref { kind, .. } => Self::is_open_ty(ctx, kind),
			K::Tuple(items) => ctx.extra_get(items).any(|item| Self::is_open_ty(ctx, item)),
			_ => false,
		}
	}

	/// The type of `expr` with its open numbers given their default type.
	pub fn settled_ty(ctx: &mut Ctx, expr: hir::ExprId) -> hir::TypeId {
		let it = *ctx.cre.get(expr);
		Self::settle_ty(ctx, it.ety, it.pos)
	}

	fn settle_ty(ctx: &mut Ctx, ty: hir::TypeId, pos: Span) -> hir::TypeId {
		use hir::TypeKind as K;

		let ty = ctx.resolve_infer(ty);
		let it = *ctx.get(ty);
		let kind = match it.kind {
			K::InferInt(..) | K::InferFloat(..) => {
				let default = match it.kind {
					K::InferInt(..) => ctx.prims.ty_i32,
					_ => ctx.prims.ty_f32,
				};
				let _ = TypeMatch::matches(ctx, &mut Summary::new(), default, ty, pos, None);
				return default;
			}
			K::Array(elem, len) => {
				let settled = Self::settle_ty(ctx, elem, pos);
				if settled == elem {
					return ty;
				}
				K::Array(settled, len)
			}
			K::Tuple(items) => {
				let items = ctx.extra_get(items).collect::<Vec<_>>();
				let settled: Vec<_> = items
					.iter()
					.map(|&item| Self::settle_ty(ctx, item, pos))
					.collect();
				if settled == items {
					return ty;
				}
				K::Tuple(ctx.cre.extra(&settled))
			}
			K::Ref {
				kind,
				ism,
				poly_mut,
				addrspace,
				lifetime,
				view,
			} => {
				let settled = Self::settle_ty(ctx, kind, pos);
				if settled == kind {
					return ty;
				}
				return ctx
					.tin
					.ty_ref_full(ctx.cre, settled, ism, poly_mut, addrspace, lifetime, view);
			}
			_ => return ty,
		};
		hir::Type { kind, ..it }.push(ctx.cre)
	}

	/// Gives the numbers of the array `expr` refers to their default type if they have none yet.
	pub fn settle(ctx: &mut Ctx, expr: hir::ExprId) {
		let Some(elem) = Self::array_elem(ctx, expr) else {
			return;
		};
		let elem = ctx.resolve_infer(elem);
		let default = match ctx.get(elem).kind {
			hir::TypeKind::InferInt(..) => ctx.prims.ty_i32,
			hir::TypeKind::InferFloat(..) => ctx.prims.ty_f32,
			_ => return,
		};
		let pos = ctx.cre.get(expr).pos;
		let _ = TypeMatch::matches(ctx, &mut Summary::new(), default, elem, pos, None);
	}

	/// Whether a value of the type `have` is an array where a slice is expected.
	pub fn is_array_for(ctx: &Ctx, want: hir::TypeId, have: hir::TypeId) -> bool {
		ctx.dialect.is_empty()
			&& matches!(ctx.get(want).kind, hir::TypeKind::Slice(_))
			&& matches!(
				ctx.get(ctx.resolve_infer(have)).kind,
				hir::TypeKind::Array(..)
			)
	}

	/// The array `target`, or the one it refers to, as the slice whose `Index` is used.
	pub fn index_target(
		ctx: &mut Ctx,
		sum: &mut Summary,
		target: hir::ExprId,
		want_mut: bool,
		pos: Span,
	) -> Status<Option<hir::ExprId>> {
		if Self::array_elem(ctx, target).is_none() || !ctx.dialect.is_empty() {
			return Success(None);
		}
		Self::settle(ctx, target);
		let ty = ctx.resolve_infer(ctx.cre.get(target).ety);
		if matches!(ctx.get(ty).kind, hir::TypeKind::Ref { .. }) {
			return Success(Self::slice_of(ctx, target));
		}
		if want_mut {
			super::operator_p::check_mut(ctx, sum, target, pos)?;
		}
		let ety = ctx.tin.ty_ref(ctx.cre, ty, want_mut, None);
		let target = hir::Expr {
			kind: hir::ExprKind::Ref(target, want_mut),
			category: ExprCategory::RValue,
			pos,
			ety,
		}
		.push(ctx.cre);
		Success(Self::slice_of(ctx, target))
	}

	/// The type of the elements of the array `expr` is or refers to.
	fn array_elem(ctx: &Ctx, expr: hir::ExprId) -> Option<hir::TypeId> {
		let ty = ctx.resolve_infer(ctx.cre.get(expr).ety);
		let of = match ctx.get(ty).kind {
			hir::TypeKind::Ref { kind, .. } => ctx.resolve_infer(kind),
			_ => ty,
		};
		match ctx.get(of).kind {
			hir::TypeKind::Array(elem, _) => Some(elem),
			_ => None,
		}
	}

	/// `[T]` for an array `[T; N]`, `&[T]` for a reference to one.
	pub fn slice_ty(ctx: &mut Ctx, expr: hir::ExprId) -> Option<hir::TypeId> {
		if !ctx.dialect.is_empty() {
			return None;
		}
		Self::array_elem(ctx, expr)?;
		Self::settle(ctx, expr);
		let elem = Self::array_elem(ctx, expr)?;
		let elem = ctx.resolve_infer(elem);
		let slice = ctx.tin.ty_slice(ctx.cre, elem);
		Some(match ctx.get(ctx.cre.get(expr).ety).kind {
			hir::TypeKind::Ref { ism, .. } => ctx.tin.ty_ref(ctx.cre, slice, ism, None),
			_ => slice,
		})
	}

	/// The slice of the whole array `expr` refers to.
	pub fn slice_of(ctx: &mut Ctx, expr: hir::ExprId) -> Option<hir::ExprId> {
		// The memory of a shader is not reached through slices.
		if !ctx.dialect.is_empty() {
			return None;
		}
		let it = *ctx.cre.get(expr);
		let hir::TypeKind::Ref {
			kind,
			ism,
			poly_mut,
			addrspace,
			lifetime,
			view,
		} = ctx.get(ctx.resolve_infer(it.ety)).kind
		else {
			return None;
		};
		let hir::TypeKind::Array(elem, _) = ctx.get(ctx.resolve_infer(kind)).kind else {
			return None;
		};
		let elem = ctx.resolve_infer(elem);
		let slice = ctx.tin.ty_slice(ctx.cre, elem);
		let ety = ctx
			.tin
			.ty_ref_full(ctx.cre, slice, ism, poly_mut, addrspace, lifetime, view);
		Some(
			hir::Expr {
				kind: hir::ExprKind::CastToSlice(expr),
				category: ExprCategory::RValue,
				pos: it.pos,
				ety,
			}
			.push(ctx.cre),
		)
	}
}
