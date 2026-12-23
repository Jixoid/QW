// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_hir::{self as hir, ExprId, ExprKind, ItemAttr, ItemId, ItemKind, TypeKind};
use qwc_mir::{
	AggregateKind, BorrowKind, LocalDecl, LocalId, MergeInfo, Operand, Place, Projection, Rvalue,
	TerminatorKind,
};
use qwc_string_interner::StrInterner;

use crate::{
	builder::{LoopTarget, MirBuilder},
	ty_info::{TypeInfo, krate_of},
};


pub fn lower_item(
	cre: &hir::Krate,
	deps: &hir::Deps,
	ty_info: &TypeInfo,
	sin: &StrInterner,
	out: &mut qwc_mir::Krate,
	id: ItemId,
	in_generic: bool,
) {
	let item = cre.get(id);
	if item.attr.contains(ItemAttr::Template) {
		return;
	}

	match item.kind {
		ItemKind::RootNS { rng } | ItemKind::NameSpace { rng } => {
			for sub in cre.extra_get(rng) {
				lower_item(cre, deps, ty_info, sin, out, sub, in_generic);
			}
		}
		// A template is lowered to be checked; code comes from its instances.
		ItemKind::GenericNS { rng, .. } => {
			for sub in cre.extra_get(rng) {
				lower_item(cre, deps, ty_info, sin, out, sub, in_generic);
			}
		}
		ItemKind::Impl {
			type_ty,
			trait_ty,
			methods,
			..
		} => {
			if !in_generic {
				let linear_impl_self = if trait_ty.is_none()
					&& krate_of(cre, deps, type_ty.cid())
						.get(type_ty)
						.attr
						.contains(hir::TypeAttr::Linear)
				{
					Some(type_ty)
				} else {
					None
				};
				for mid in cre.extra_get(methods) {
					lower_item_with_impl(cre, deps, ty_info, sin, out, mid, false, linear_impl_self);
				}
			}
		}
		ItemKind::Function {
			kind: fn_ty,
			expr: Some(body_expr),
		} => {
			if !in_generic {
				let body = lower_fn(cre, deps, ty_info, id, item.name, fn_ty, body_expr, false);
				out.push_body(body);
			}
		}
		ItemKind::Task {
			kind: fn_ty,
			expr: body_expr,
		} => {
			if !in_generic {
				let body = lower_fn(cre, deps, ty_info, id, item.name, fn_ty, body_expr, false);
				out.push_body(body);
			}
		}
		ItemKind::Using { .. } | ItemKind::Variable { .. } | ItemKind::Function { expr: None, .. } => {}
	}
}

/// Lowers the instances of generic items whose arguments are all known.
pub fn lower_instances(
	cre: &hir::Krate,
	deps: &hir::Deps,
	ty_info: &TypeInfo,
	sin: &StrInterner,
	out: &mut qwc_mir::Krate,
) {
	let mut linear_methods = rustc_hash::FxHashMap::default();
	for krate in deps.iter().chain([cre]) {
		for id in krate.impl_items() {
			if let ItemKind::Impl {
				type_ty,
				trait_ty: None,
				methods,
				..
			} = krate.get(id).kind
				&& krate_of(cre, deps, type_ty.cid())
					.get(type_ty)
					.attr
					.contains(hir::TypeAttr::Linear)
			{
				linear_methods.extend(krate.extra_get(methods).map(|m| (m, type_ty)));
			}
		}
	}

	for id in cre.ids::<hir::Item>() {
		let path = cre.get(id).path;
		if matches!(cre.get(id).kind, ItemKind::Function { .. })
			&& matches!(cre.get(path), hir::DefPath::Spec { .. })
			&& !crate::ty_info::mentions_param(cre, deps, path)
		{
			let linear_self = linear_methods.get(&origin_item(cre, id)).copied();
			lower_item_with_impl(cre, deps, ty_info, sin, out, id, false, linear_self);
		}
	}
}

/// The function written in the source that `id` is an instance of.
fn origin_item(cre: &hir::Krate, mut id: ItemId) -> ItemId {
	while id.cid() == cre.cid()
		&& let hir::DefPath::Spec {
			origin: hir::SpecOrigin::Item(origin),
			..
		} = *cre.get(cre.get(id).path)
	{
		id = origin;
	}
	id
}

#[allow(clippy::too_many_arguments)]
fn lower_item_with_impl(
	cre: &hir::Krate,
	deps: &hir::Deps,
	ty_info: &TypeInfo,
	sin: &StrInterner,
	out: &mut qwc_mir::Krate,
	id: ItemId,
	in_generic: bool,
	linear_impl_self: Option<hir::TypeId>,
) {
	let item = cre.get(id);
	if item.attr.contains(ItemAttr::Template) {
		return;
	}
	if let ItemKind::Function {
		kind: fn_ty,
		expr: Some(body_expr),
	} = item.kind
	{
		let discharges_linear_self = linear_impl_self.is_some()
			&& match krate_of(cre, deps, fn_ty.cid()).get(fn_ty).kind {
				TypeKind::Fun {
					self_kind: Some(sty),
					..
				} => !matches!(
					krate_of(cre, deps, sty.cid()).get(sty).kind,
					TypeKind::Ref { .. } | TypeKind::Ptr { .. }
				),
				_ => false,
			};
		let body = lower_fn(
			cre,
			deps,
			ty_info,
			id,
			item.name,
			fn_ty,
			body_expr,
			discharges_linear_self,
		);
		out.push_body(body);
	} else {
		lower_item(cre, deps, ty_info, sin, out, id, in_generic);
	}
}

#[allow(clippy::too_many_arguments)]
fn lower_fn(
	cre: &hir::Krate,
	deps: &hir::Deps,
	ty_info: &TypeInfo,
	item_id: ItemId,
	name: Option<qwc_string_interner::Sid>,
	fn_ty: hir::TypeId,
	body_expr: ExprId,
	discharges_linear_self: bool,
) -> qwc_mir::Body {
	let body_span = cre.get(body_expr).pos;

	let fn_ty_owner = krate_of(cre, deps, fn_ty.cid());
	let (param_count, ret_lifetime) = match fn_ty_owner.get(fn_ty).kind {
		TypeKind::Fun {
			self_kind,
			args,
			ret,
			..
		} => (
			(self_kind.is_some() as u32) + (fn_ty_owner.extra_get(args).count() as u32),
			extract_return_lifetime(cre, deps, ret),
		),
		_ => (0, hir::Lifetime::Elided),
	};

	let mut locals = Vec::new();
	if let Some(lt) = cre.locals(item_id) {
		for (idx, v) in lt.vars.iter().enumerate() {
			locals.push(LocalDecl {
				name: if v.hidden { None } else { Some(v.name) },
				ty: v.ty,
				ism: v.ism,
				span: v.span,
				is_param: (idx as u32) < param_count,
				is_temp: v.hidden,
				global: None,
			});
		}
	} else {
		// Fallback when LocalTable wasn't populated (e.g. synthesized functions):
		if let TypeKind::Fun {
			self_kind, args, ..
		} = fn_ty_owner.get(fn_ty).kind
		{
			if let Some(sty) = self_kind {
				locals.push(LocalDecl {
					name: None,
					ty: sty,
					ism: false,
					span: body_span,
					is_param: true,
					is_temp: false,
					global: None,
				});
			}
			for arg_id in fn_ty_owner.extra_get(args) {
				let ty = match *krate_of(cre, deps, arg_id.cid()).get(arg_id) {
					hir::Thing::NamedType(_, t) => t,
					_ => fn_ty,
				};
				locals.push(LocalDecl {
					name: None,
					ty,
					ism: false,
					span: body_span,
					is_param: true,
					is_temp: false,
					global: None,
				});
			}
		}
	}

	let is_drop_fn = ty_info.is_drop_fn(origin_item(cre, item_id));
	let mut bld = MirBuilder::new(
		item_id,
		name,
		param_count,
		body_span,
		is_drop_fn,
		discharges_linear_self,
		ret_lifetime,
		locals,
	);

	let tail_op = lower_expr(cre, deps, ty_info, &mut bld, body_expr);
	let tail_ret = if !bld.is_terminated() {
		let body_ty = ty_kind(cre, deps, cre.get(body_expr).ety);
		if matches!(body_ty, TypeKind::Never) {
			bld.terminate(TerminatorKind::Unreachable, body_span);
			None
		} else if matches!(body_ty, TypeKind::Unit) {
			None
		} else {
			match &tail_op {
				Operand::Copy(p) | Operand::Move(p) if p.is_local() => {
					bld.set_return_local(p.local);
					Some(tail_op)
				}
				_ => {
					let tmp = bld.new_temp(cre.get(body_expr).ety, body_span);
					bld.push_assign(Place::from_local(tmp), Rvalue::Use(tail_op), body_span);
					bld.set_return_local(tmp);
					Some(Operand::Move(Place::from_local(tmp)))
				}
			}
		}
	} else {
		None
	};

	bld.finish(tail_ret)
}

/// Attempts to lower `expr` as a `Place` (for assignments, borrows, moves, and copies).
fn lower_place(
	cre: &hir::Krate,
	deps: &hir::Deps,
	ty_info: &TypeInfo,
	bld: &mut MirBuilder,
	id: ExprId,
) -> Option<Place> {
	let e = cre.get(id);
	match e.kind {
		ExprKind::LocalRef(idx) => {
			if (idx as usize) < bld_local_count(bld, idx) {
				Some(Place::from_local(LocalId(idx)))
			} else {
				None
			}
		}
		ExprKind::GlobalRef(item)
			if matches!(
				krate_of(cre, deps, item.cid()).get(item).kind,
				ItemKind::Variable { .. }
			) =>
		{
			Some(Place::from_local(bld.global_local(item, e.ety, e.pos)))
		}
		ExprKind::Field { target, idx } => {
			let mut base = if let Some(p) = lower_place(cre, deps, ty_info, bld, target) {
				p
			} else {
				let op = lower_expr(cre, deps, ty_info, bld, target);
				let tmp = bld.new_temp(cre.get(target).ety, cre.get(target).pos);
				bld.push_assign(Place::from_local(tmp), Rvalue::Use(op), cre.get(target).pos);
				Place::from_local(tmp)
			};
			if matches!(
				ty_kind(cre, deps, cre.get(target).ety),
				TypeKind::Ref { .. } | TypeKind::Ptr { .. }
			) {
				base = base.project(Projection::Deref);
			}
			Some(base.project(Projection::Field(idx)))
		}
		ExprKind::Deref(inner, volatile) => {
			let base = if let Some(p) = lower_place(cre, deps, ty_info, bld, inner) {
				p
			} else {
				let op = lower_expr(cre, deps, ty_info, bld, inner);
				let tmp = bld.new_temp(cre.get(inner).ety, cre.get(inner).pos);
				bld.push_assign(Place::from_local(tmp), Rvalue::Use(op), cre.get(inner).pos);
				Place::from_local(tmp)
			};
			let mut place = base.project(Projection::Deref);
			place.volatile |= volatile;
			Some(place)
		}
		ExprKind::Index {
			target,
			index,
			volatile,
		} => {
			let mut base = if let Some(p) = lower_place(cre, deps, ty_info, bld, target) {
				p
			} else {
				let op = lower_expr(cre, deps, ty_info, bld, target);
				let tmp = bld.new_temp(cre.get(target).ety, cre.get(target).pos);
				bld.push_assign(Place::from_local(tmp), Rvalue::Use(op), cre.get(target).pos);
				Place::from_local(tmp)
			};
			if matches!(
				ty_kind(cre, deps, cre.get(target).ety),
				TypeKind::Ref { .. } | TypeKind::Ptr { .. }
			) {
				base = base.project(Projection::Deref);
				base.volatile |= volatile;
			}
			let idx_op = lower_expr(cre, deps, ty_info, bld, index);
			let idx_local = match idx_op {
				Operand::Copy(p) | Operand::Move(p) if p.is_local() => p.local,
				other => {
					let tmp = bld.new_temp(cre.get(index).ety, cre.get(index).pos);
					bld.push_assign(Place::from_local(tmp), Rvalue::Use(other), cre.get(index).pos);
					tmp
				}
			};
			Some(base.project(Projection::Index(idx_local)))
		}
		ExprKind::VariantPayload { val, case } => {
			let base = if let Some(p) = lower_place(cre, deps, ty_info, bld, val) {
				p
			} else {
				let op = lower_expr(cre, deps, ty_info, bld, val);
				let tmp = bld.new_temp(cre.get(val).ety, cre.get(val).pos);
				bld.push_assign(Place::from_local(tmp), Rvalue::Use(op), cre.get(val).pos);
				Place::from_local(tmp)
			};
			Some(base.project(Projection::VariantPayload(case)))
		}
		_ => None,
	}
}

fn bld_local_count(_bld: &MirBuilder, _idx: u32) -> usize {
	usize::MAX
}

fn place_to_operand(
	cre: &hir::Krate,
	deps: &hir::Deps,
	ty_info: &TypeInfo,
	bld: &mut MirBuilder,
	place: Place,
	ty: hir::TypeId,
	span: qwc_diagnostic::Span,
) -> Operand {
	if ty_info.is_copy(cre, deps, ty) {
		Operand::Copy(place)
	} else if let TypeKind::Ref {
		ism: true, view, ..
	} = krate_of(cre, deps, ty.cid()).get(ty).kind
	{
		// Implicit reborrow of `&uniq T` (or partial `&{..., uniq f} T`) so passing to calls
		// does not consume the binding.
		let tmp = bld.new_temp(ty, span);
		bld.push_assign(
			Place::from_local(tmp),
			Rvalue::Reborrow {
				kind: BorrowKind::Unique,
				place,
				view,
			},
			span,
		);
		Operand::Move(Place::from_local(tmp))
	} else {
		Operand::Move(place)
	}
}

fn ty_kind(cre: &hir::Krate, deps: &hir::Deps, ty: hir::TypeId) -> TypeKind {
	krate_of(cre, deps, ty.cid()).get(ty).kind
}

fn extract_return_lifetime(cre: &hir::Krate, deps: &hir::Deps, ty: hir::TypeId) -> hir::Lifetime {
	match ty_kind(cre, deps, ty) {
		TypeKind::Ref { lifetime, .. } => lifetime,
		_ => hir::Lifetime::Elided,
	}
}

fn callee_ret_lifetime(cre: &hir::Krate, deps: &hir::Deps, callee: ExprId) -> hir::Lifetime {
	let fn_ty = match cre.get(callee).kind {
		ExprKind::BoundSelfMethod {
			callee: inner_callee,
			..
		} => cre.get(inner_callee).ety,
		_ => cre.get(callee).ety,
	};
	match ty_kind(cre, deps, fn_ty) {
		TypeKind::Fun { ret, .. } => extract_return_lifetime(cre, deps, ret),
		_ => hir::Lifetime::Elided,
	}
}

fn callee_param_types(cre: &hir::Krate, deps: &hir::Deps, fn_ty: hir::TypeId) -> Vec<hir::TypeId> {
	let owner = krate_of(cre, deps, fn_ty.cid());
	let mut out = Vec::new();
	if let TypeKind::Fun {
		self_kind, args, ..
	} = owner.get(fn_ty).kind
	{
		if let Some(sty) = self_kind {
			out.push(sty);
		}
		for arg_id in owner.extra_get(args) {
			if let hir::Thing::NamedType(_, t) = *krate_of(cre, deps, arg_id.cid()).get(arg_id) {
				out.push(t);
			}
		}
	}
	out
}

#[allow(clippy::too_many_arguments)]
fn lower_call_arg(
	cre: &hir::Krate,
	deps: &hir::Deps,
	ty_info: &TypeInfo,
	bld: &mut MirBuilder,
	id: ExprId,
	expected_ty: Option<hir::TypeId>,
	allow_two_phase: bool,
) -> Operand {
	let e = cre.get(id);
	if let Some(exp) = expected_ty
		&& let TypeKind::Ref {
			ism: exp_ism,
			poly_mut: exp_poly,
			view: exp_view,
			..
		} = ty_kind(cre, deps, exp)
		&& let TypeKind::Ref {
			ism: have_ism, ..
		} = ty_kind(cre, deps, e.ety)
	{
		// Coercing `&uniq T` -> `&T` (shared) or narrowing `&uniq T`/`&T`/`&{...} T` -> `&{...} T`:
		let needs_shared_reborrow = !exp_ism && !exp_poly && !exp_view.is_partial() && have_ism;
		let needs_partial_reborrow = exp_view.is_partial();
		if (needs_shared_reborrow || needs_partial_reborrow)
			&& let Some(place) = lower_place(cre, deps, ty_info, bld, id)
		{
			let kind = if needs_partial_reborrow {
				if exp_view.uniq != 0 {
					BorrowKind::Unique
				} else {
					BorrowKind::Shared
				}
			} else {
				BorrowKind::Shared
			};
			let tmp = bld.new_temp(exp, e.pos);
			bld.push_assign(
				Place::from_local(tmp),
				Rvalue::Reborrow {
					kind,
					place,
					view: exp_view,
				},
				e.pos,
			);
			return Operand::Move(Place::from_local(tmp));
		}
	}
	if allow_two_phase {
		lower_two_phase_receiver(cre, deps, ty_info, bld, id)
	} else {
		lower_expr(cre, deps, ty_info, bld, id)
	}
}

fn lower_two_phase_receiver(
	cre: &hir::Krate,
	deps: &hir::Deps,
	ty_info: &TypeInfo,
	bld: &mut MirBuilder,
	id: ExprId,
) -> Operand {
	let e = cre.get(id);
	if let ExprKind::Ref(inner, true) = e.kind {
		let view = match ty_kind(cre, deps, e.ety) {
			TypeKind::Ref { view, .. } => view,
			_ => hir::ViewMask::NONE,
		};
		let place = if let Some(p) = lower_place(cre, deps, ty_info, bld, inner) {
			p
		} else {
			let op = lower_expr(cre, deps, ty_info, bld, inner);
			let tmp = bld.new_scoped_temp(cre.get(inner).ety, cre.get(inner).pos);
			bld.push_assign(Place::from_local(tmp), Rvalue::Use(op), cre.get(inner).pos);
			Place::from_local(tmp)
		};
		let tmp = bld.new_temp(e.ety, e.pos);
		bld.push_assign(
			Place::from_local(tmp),
			Rvalue::Ref {
				kind: BorrowKind::UniqueTwoPhase,
				place,
				view,
			},
			e.pos,
		);
		Operand::Move(Place::from_local(tmp))
	} else {
		lower_expr(cre, deps, ty_info, bld, id)
	}
}

fn lower_expr(
	cre: &hir::Krate,
	deps: &hir::Deps,
	ty_info: &TypeInfo,
	bld: &mut MirBuilder,
	id: ExprId,
) -> Operand {
	if bld.is_terminated() {
		return Operand::Const(None);
	}
	let e = cre.get(id);
	let span = e.pos;
	let ty = e.ety;

	match e.kind {
		ExprKind::Error | ExprKind::GenericExpr { .. } | ExprKind::Const(hir::Const::Unit) => {
			Operand::Const(None)
		}
		ExprKind::Const(hir::Const::Bool(..))
		| ExprKind::Const(hir::Const::Str(..))
		| ExprKind::Const(hir::Const::Char(..))
		| ExprKind::Const(hir::Const::U8(..))
		| ExprKind::Const(hir::Const::U16(..))
		| ExprKind::Const(hir::Const::U32(..))
		| ExprKind::Const(hir::Const::U64(..))
		| ExprKind::Const(hir::Const::U128(..))
		| ExprKind::Const(hir::Const::I8(..))
		| ExprKind::Const(hir::Const::I16(..))
		| ExprKind::Const(hir::Const::I32(..))
		| ExprKind::Const(hir::Const::I64(..))
		| ExprKind::Const(hir::Const::I128(..))
		| ExprKind::Const(hir::Const::Int { .. })
		| ExprKind::Const(hir::Const::F16(..))
		| ExprKind::Const(hir::Const::F32(..))
		| ExprKind::Const(hir::Const::F64(..))
		| ExprKind::Const(hir::Const::F128(..))
		| ExprKind::GlobalRef(..)
		| ExprKind::TraitMethod { .. }
		| ExprKind::TypeOf { .. }
		| ExprKind::SizeOf(..)
		| ExprKind::AlignOf(..)
		| ExprKind::VariantCtor { .. }
		| ExprKind::GpuBuiltin(..)
		| ExprKind::GpuBarrier(..) => Operand::Const(Some(id)),

		ExprKind::Const(hir::Const::Array(_, items)) => {
			let ops: Vec<Operand> = cre
				.extra_get(items)
				.map(|item| lower_expr(cre, deps, ty_info, bld, item))
				.collect();
			let tmp = bld.new_temp(ty, span);
			bld.push_assign(
				Place::from_local(tmp),
				Rvalue::Aggregate {
					ty,
					kind: AggregateKind::Array,
					operands: ops,
				},
				span,
			);
			Operand::Move(Place::from_local(tmp))
		}

		ExprKind::Repeat { items, count } => {
			let mut ops = vec![];
			for item in cre.extra_get(items) {
				let op = lower_expr(cre, deps, ty_info, bld, item);
				ops.push(match op {
					Operand::Move(p) if ty_info.is_copy(cre, deps, cre.get(item).ety) => Operand::Copy(p),
					op => op,
				});
			}
			// Nothing takes the elements, so they end here.
			if cre.get(count).kind == ExprKind::Const(hir::Const::U64(0)) {
				for op in ops.drain(..) {
					if let Operand::Move(p) = op
						&& p.is_local()
					{
						bld.push_stmt(qwc_mir::StatementKind::StorageDead(p.local), span);
					}
				}
			}
			let tmp = bld.new_temp(ty, span);
			bld.push_assign(
				Place::from_local(tmp),
				Rvalue::Op { expr: id, ops },
				span,
			);
			Operand::Move(Place::from_local(tmp))
		}

		ExprKind::GenericRaw { kind, .. } => lower_expr(cre, deps, ty_info, bld, kind),

		ExprKind::LocalRef(_)
		| ExprKind::Field { .. }
		| ExprKind::Deref(..)
		| ExprKind::Index { .. }
		| ExprKind::VariantPayload { .. } => {
			if let Some(p) = lower_place(cre, deps, ty_info, bld, id) {
				let volatile = p.volatile;
				let op = place_to_operand(cre, deps, ty_info, bld, p, ty, span);
				if !volatile {
					return op;
				}
				// The access happens here, once, whatever becomes of the value.
				let tmp = Place::from_local(bld.new_temp(ty, span));
				bld.push_assign(tmp.clone(), Rvalue::Use(op), span);
				if ty_info.is_copy(cre, deps, ty) {
					Operand::Copy(tmp)
				} else {
					Operand::Move(tmp)
				}
			} else {
				// Fallback: evaluate inner sub-expressions.
				let mut ops = Vec::new();
				e.kind.for_each_child(cre, |child| {
					ops.push(lower_expr(cre, deps, ty_info, bld, child));
				});
				if ops.is_empty() {
					Operand::Const(None)
				} else {
					let tmp = bld.new_temp(ty, span);
					bld.push_assign(
						Place::from_local(tmp),
						Rvalue::Op { expr: id, ops },
						span,
					);
					Operand::Move(Place::from_local(tmp))
				}
			}
		}

		ExprKind::Ref(inner, ism) => {
			let view = match ty_kind(cre, deps, ty) {
				TypeKind::Ref { view, .. } => view,
				_ => hir::ViewMask::NONE,
			};
			let kind = if ism {
				BorrowKind::Unique
			} else {
				BorrowKind::Shared
			};
			let place = if let Some(p) = lower_place(cre, deps, ty_info, bld, inner) {
				p
			} else {
				let op = lower_expr(cre, deps, ty_info, bld, inner);
				let tmp = bld.new_scoped_temp(cre.get(inner).ety, cre.get(inner).pos);
				bld.push_assign(Place::from_local(tmp), Rvalue::Use(op), cre.get(inner).pos);
				Place::from_local(tmp)
			};
			let tmp = bld.new_temp(ty, span);
			bld.push_assign(
				Place::from_local(tmp),
				Rvalue::Ref { kind, place, view },
				span,
			);
			Operand::Move(Place::from_local(tmp))
		}

		ExprKind::Let { local, init } => {
			let init_op = lower_expr(cre, deps, ty_info, bld, init);
			let loc = LocalId(local);
			bld.register_local_in_scope(loc, span);
			bld.push_assign(Place::from_local(loc), Rvalue::Use(init_op), span);
			Operand::Const(None)
		}

		ExprKind::Assign { lhs, rhs } => {
			let mut rhs_op = lower_expr(cre, deps, ty_info, bld, rhs);
			if let Operand::Copy(p) | Operand::Move(p) = &rhs_op
				&& p.proj.iter().any(|pr| matches!(pr, Projection::Deref))
			{
				let tmp = bld.new_temp(cre.get(rhs).ety, cre.get(rhs).pos);
				bld.push_assign(Place::from_local(tmp), Rvalue::Use(rhs_op), cre.get(rhs).pos);
				rhs_op = Operand::Move(Place::from_local(tmp));
			}
			if let Some(lhs_place) = lower_place(cre, deps, ty_info, bld, lhs) {
				bld.push_assign(lhs_place, Rvalue::Use(rhs_op), span);
			} else {
				let _ = lower_expr(cre, deps, ty_info, bld, lhs);
			}
			Operand::Const(None)
		}

		ExprKind::AssignIntArithmetic { lhs, rhs, .. }
		| ExprKind::AssignIntLogic { lhs, rhs, .. }
		| ExprKind::AssignFloatArithmetic { lhs, rhs, .. } => {
			let rhs_op = lower_expr(cre, deps, ty_info, bld, rhs);
			if let Some(lhs_place) = lower_place(cre, deps, ty_info, bld, lhs) {
				let lhs_op = Operand::Copy(lhs_place.clone());
				bld.push_assign(
					lhs_place,
					Rvalue::Binary {
						expr: id,
						lhs: lhs_op,
						rhs: rhs_op,
					},
					span,
				);
			} else {
				let _ = lower_expr(cre, deps, ty_info, bld, lhs);
			}
			Operand::Const(None)
		}

		ExprKind::Block { stmt, expr } => {
			bld.push_scope();
			for s in cre.extra_get(stmt) {
				if bld.is_terminated() {
					break;
				}
				let ignored = lower_expr(cre, deps, ty_info, bld, s);
				if let Operand::Move(p) = ignored
					&& p.is_local()
				{
					bld.push_stmt(qwc_mir::StatementKind::StorageDead(p.local), cre.get(s).pos);
				}
			}
			let res = if !bld.is_terminated()
				&& let Some(tail) = expr
			{
				let op = lower_expr(cre, deps, ty_info, bld, tail);
				if matches!(cre.get(tail).ety, t if ty_kind(cre, deps, t) == TypeKind::Unit) {
					Operand::Const(None)
				} else {
					let tmp = bld.new_temp(ty, span);
					bld.push_assign(Place::from_local(tmp), Rvalue::Use(op), span);
					Operand::Move(Place::from_local(tmp))
				}
			} else {
				Operand::Const(None)
			};
			bld.pop_scope(span);
			res
		}

		ExprKind::If { cond, then, elsb } => {
			let cond_op = lower_expr(cre, deps, ty_info, bld, cond);
			let then_bb = bld.new_block(span);
			let else_bb = bld.new_block(span);
			let join_bb = bld.new_block(span);

			let has_val = !matches!(ty_kind(cre, deps, ty), TypeKind::Unit | TypeKind::Never);
			let dest = if has_val {
				Some(Place::from_local(bld.new_temp(ty, span)))
			} else {
				None
			};

			bld.set_merge(MergeInfo::Selection { merge_bb: join_bb });
			bld.terminate(
				TerminatorKind::Switch {
					discr: cond_op,
					then_bb,
					else_bb,
				},
				span,
			);

			// Then branch
			let mut any_reaches_join = false;
			bld.switch_to(then_bb);
			let then_op = lower_expr(cre, deps, ty_info, bld, then);
			if !bld.is_terminated() {
				if let Some(d) = &dest {
					bld.push_assign(d.clone(), Rvalue::Use(then_op), span);
				}
				bld.terminate(TerminatorKind::Goto(join_bb), span);
				any_reaches_join = true;
			}

			// Else branch
			bld.switch_to(else_bb);
			if let Some(el) = elsb {
				let else_op = lower_expr(cre, deps, ty_info, bld, el);
				if !bld.is_terminated() {
					if let Some(d) = &dest {
						bld.push_assign(d.clone(), Rvalue::Use(else_op), span);
					}
					bld.terminate(TerminatorKind::Goto(join_bb), span);
					any_reaches_join = true;
				}
			} else if !bld.is_terminated() {
				if let Some(d) = &dest {
					bld.push_assign(d.clone(), Rvalue::Use(Operand::Const(None)), span);
				}
				bld.terminate(TerminatorKind::Goto(join_bb), span);
				any_reaches_join = true;
			}

			bld.switch_to(join_bb);
			if !any_reaches_join {
				bld.terminate(TerminatorKind::Unreachable, span);
				return Operand::Const(None);
			}
			if let Some(d) = dest {
				Operand::Move(d)
			} else {
				Operand::Const(None)
			}
		}

		ExprKind::Loop {
			id: loop_id,
			blok,
			elsb,
		} => {
			let head_bb = bld.new_block(span);
			let exit_bb = bld.new_block(span);
			let has_val = !matches!(ty_kind(cre, deps, ty), TypeKind::Unit | TypeKind::Never);
			let dest = if has_val {
				Some(Place::from_local(bld.new_temp(ty, span)))
			} else {
				None
			};

			bld.terminate(TerminatorKind::Goto(head_bb), span);
			bld.switch_to(head_bb);
			bld.set_merge(MergeInfo::Loop {
				merge_bb: exit_bb,
				continue_bb: head_bb,
			});

			let scope_depth = bld.scope_depth();
			bld.push_loop(
				loop_id,
				LoopTarget {
					continue_bb: head_bb,
					break_bb: exit_bb,
					break_dest: dest.clone(),
					scope_depth,
				},
			);

			let _ = lower_expr(cre, deps, ty_info, bld, blok);
			if !bld.is_terminated() {
				bld.terminate(TerminatorKind::Goto(head_bb), span);
			}

			bld.pop_loop(loop_id);
			bld.switch_to(exit_bb);

			if let Some(el) = elsb {
				let el_op = lower_expr(cre, deps, ty_info, bld, el);
				if let Some(d) = &dest {
					bld.push_assign(d.clone(), Rvalue::Use(el_op), span);
				}
			}

			if let Some(d) = dest {
				Operand::Move(d)
			} else {
				Operand::Const(None)
			}
		}

		ExprKind::Break { target, val } => {
			let val_op = val.map(|v| lower_expr(cre, deps, ty_info, bld, v));
			if let Some(lt) = bld.get_loop(target) {
				if let (Some(d), Some(op)) = (lt.break_dest, val_op) {
					bld.push_assign(d, Rvalue::Use(op), span);
				}
				bld.emit_unwind_scopes(lt.scope_depth, span);
				bld.terminate(TerminatorKind::Goto(lt.break_bb), span);
			} else {
				bld.terminate(TerminatorKind::Unreachable, span);
			}
			Operand::Const(None)
		}

		ExprKind::Continue { target } => {
			if let Some(lt) = bld.get_loop(target) {
				bld.emit_unwind_scopes(lt.scope_depth, span);
				bld.terminate(TerminatorKind::Goto(lt.continue_bb), span);
			} else {
				bld.terminate(TerminatorKind::Unreachable, span);
			}
			Operand::Const(None)
		}

		ExprKind::Return(val) => {
			let ret_op = lower_expr(cre, deps, ty_info, bld, val);
			// Record return value in a dedicated temp before unwinding so borrowck checks
			// whether the returned reference borrows any local variable, and drops run after.
			let ret_val = if matches!(
				ty_kind(cre, deps, cre.get(val).ety),
				TypeKind::Unit | TypeKind::Never
			) {
				None
			} else {
				let tmp = bld.new_temp(cre.get(val).ety, span);
				bld.push_assign(Place::from_local(tmp), Rvalue::Use(ret_op), span);
				bld.set_return_local(tmp);
				Some(Operand::Move(Place::from_local(tmp)))
			};
			bld.emit_unwind_scopes(0, span);
			bld.terminate(TerminatorKind::Return(ret_val), span);
			Operand::Const(None)
		}

		ExprKind::Trap => {
			bld.terminate(TerminatorKind::Trap, span);
			Operand::Const(None)
		}

		ExprKind::GpuDiscard => {
			bld.terminate(TerminatorKind::GpuDiscard, span);
			Operand::Const(None)
		}

		ExprKind::Call { callee, args } => {
			let fn_ty = match cre.get(callee).kind {
				ExprKind::BoundSelfMethod {
					callee: inner_callee,
					..
				} => cre.get(inner_callee).ety,
				_ => cre.get(callee).ety,
			};
			let param_tys = callee_param_types(cre, deps, fn_ty);

			// Handle `BoundSelfMethod` so receiver is evaluated left-to-right before args,
			// using Two-Phase Borrow when auto-referencing `&uniq self`.
			let (callee_op, mut arg_ops) = match cre.get(callee).kind {
				ExprKind::BoundSelfMethod {
					callee: inner_callee,
					this,
				} => {
					let this_op = lower_call_arg(
						cre,
						deps,
						ty_info,
						bld,
						this,
						param_tys.first().copied(),
						true,
					);
					let c_op = lower_expr(cre, deps, ty_info, bld, inner_callee);
					(c_op, vec![this_op])
				}
				_ => (lower_expr(cre, deps, ty_info, bld, callee), Vec::new()),
			};
			let arg_list: Vec<ExprId> = cre.extra_get(args).collect();
			for (i, arg) in arg_list.iter().enumerate() {
				let param_idx = arg_ops.len();
				let allow_tp = i == 0 && arg_ops.is_empty() && arg_list.len() > 1;
				arg_ops.push(lower_call_arg(
					cre,
					deps,
					ty_info,
					bld,
					*arg,
					param_tys.get(param_idx).copied(),
					allow_tp,
				));
			}

			let is_never = matches!(ty_kind(cre, deps, ty), TypeKind::Never);
			let dest = if matches!(ty_kind(cre, deps, ty), TypeKind::Unit | TypeKind::Never) {
				None
			} else {
				Some(Place::from_local(bld.new_temp(ty, span)))
			};
			let next_bb = if is_never {
				None
			} else {
				Some(bld.new_block(span))
			};

			let ret_lifetime = callee_ret_lifetime(cre, deps, callee);
			bld.terminate(
				TerminatorKind::Call {
					callee: callee_op,
					args: arg_ops,
					dest: dest.clone(),
					target: next_bb,
					ret_lifetime,
					call_expr: id,
				},
				span,
			);

			if let Some(nb) = next_bb {
				bld.switch_to(nb);
			}
			if let Some(d) = dest {
				Operand::Move(d)
			} else {
				Operand::Const(None)
			}
		}

		ExprKind::IfaceCall {
			this, args, fn_ty, ..
		} => {
			let ret_lifetime = match ty_kind(cre, deps, fn_ty) {
				TypeKind::Fun { ret, .. } => extract_return_lifetime(cre, deps, ret),
				_ => hir::Lifetime::Elided,
			};
			let param_tys = callee_param_types(cre, deps, fn_ty);
			let mut arg_ops = vec![lower_call_arg(
				cre,
				deps,
				ty_info,
				bld,
				this,
				param_tys.first().copied(),
				false,
			)];
			let arg_list: Vec<ExprId> = cre.extra_get(args).collect();
			for arg in arg_list {
				let param_idx = arg_ops.len();
				arg_ops.push(lower_call_arg(
					cre,
					deps,
					ty_info,
					bld,
					arg,
					param_tys.get(param_idx).copied(),
					false,
				));
			}
			let is_never = matches!(ty_kind(cre, deps, ty), TypeKind::Never);
			let dest = if matches!(ty_kind(cre, deps, ty), TypeKind::Unit | TypeKind::Never) {
				None
			} else {
				Some(Place::from_local(bld.new_temp(ty, span)))
			};
			let next_bb = if is_never {
				None
			} else {
				Some(bld.new_block(span))
			};

			bld.terminate(
				TerminatorKind::Call {
					callee: Operand::Const(None),
					args: arg_ops,
					dest: dest.clone(),
					target: next_bb,
					ret_lifetime,
					call_expr: id,
				},
				span,
			);

			if let Some(nb) = next_bb {
				bld.switch_to(nb);
			}
			if let Some(d) = dest {
				Operand::Move(d)
			} else {
				Operand::Const(None)
			}
		}

		ExprKind::BoundSelfMethod { callee, this } => {
			let _ = lower_expr(cre, deps, ty_info, bld, this);
			let _ = lower_expr(cre, deps, ty_info, bld, callee);
			Operand::Const(None)
		}

		ExprKind::BoundIfaceMethod { this, .. } => {
			let _ = lower_expr(cre, deps, ty_info, bld, this);
			Operand::Const(None)
		}

		ExprKind::CombinatedInit { fields, .. } => {
			let ops: Vec<Operand> = cre
				.extra_get(fields)
				.map(|f| lower_expr(cre, deps, ty_info, bld, f))
				.collect();
			let kind = match ty_kind(cre, deps, ty) {
				TypeKind::Tuple(_) | TypeKind::ItemTuple { .. } => AggregateKind::Tuple,
				_ => AggregateKind::Struct,
			};
			let tmp = bld.new_temp(ty, span);
			bld.push_assign(
				Place::from_local(tmp),
				Rvalue::Aggregate {
					ty,
					kind,
					operands: ops,
				},
				span,
			);
			Operand::Move(Place::from_local(tmp))
		}

		ExprKind::VariantNew { case, payload, .. } => {
			let op = lower_expr(cre, deps, ty_info, bld, payload);
			let tmp = bld.new_temp(ty, span);
			bld.push_assign(
				Place::from_local(tmp),
				Rvalue::Aggregate {
					ty,
					kind: AggregateKind::Variant(case),
					operands: vec![op],
				},
				span,
			);
			Operand::Move(Place::from_local(tmp))
		}

		ExprKind::VariantIs { val, .. } => {
			// Inspecting the discriminant only reads/borrows `val`, does NOT move it!
			if let Some(p) = lower_place(cre, deps, ty_info, bld, val) {
				let tmp = bld.new_temp(ty, span);
				bld.push_assign(
					Place::from_local(tmp),
					Rvalue::Unary {
						expr: id,
						op: Operand::Copy(p),
					},
					span,
				);
				Operand::Move(Place::from_local(tmp))
			} else {
				let op = lower_expr(cre, deps, ty_info, bld, val);
				let tmp = bld.new_temp(ty, span);
				bld.push_assign(
					Place::from_local(tmp),
					Rvalue::Unary { expr: id, op },
					span,
				);
				Operand::Move(Place::from_local(tmp))
			}
		}

		ExprKind::IntNeg(x)
		| ExprKind::IntNot(x)
		| ExprKind::IntSwapBytes(x)
		| ExprKind::IntAbs(x)
		| ExprKind::FloatNeg(x)
		| ExprKind::FloatAbs(x)
		| ExprKind::FloatSqrt(x)
		| ExprKind::FloatFn(_, x)
		| ExprKind::BoolNot(x)
		| ExprKind::FatPtrLen(x)
		| ExprKind::FatPtrData(x)
		| ExprKind::StrAsBytes(x)
		| ExprKind::GpuNonUniform(x) => {
			let op = lower_expr(cre, deps, ty_info, bld, x);
			let tmp = bld.new_temp(ty, span);
			bld.push_assign(
				Place::from_local(tmp),
				Rvalue::Unary { expr: id, op },
				span,
			);
			Operand::Move(Place::from_local(tmp))
		}

		ExprKind::IntCast(x)
		| ExprKind::FloatCast(x)
		| ExprKind::IntToFloatCast(x)
		| ExprKind::FloatToIntCast(x)
		| ExprKind::CastToIfaceRef { ref_of_expr: x, .. }
		| ExprKind::CastToTrait { expr: x, .. }
		| ExprKind::CastToPtr { expr: x } => {
			let op = lower_expr(cre, deps, ty_info, bld, x);
			let tmp = bld.new_temp(ty, span);
			bld.push_assign(Place::from_local(tmp), Rvalue::Cast { expr: id, op }, span);
			Operand::Move(Place::from_local(tmp))
		}

		ExprKind::IntArithmetic { lhs, rhs, .. }
		| ExprKind::IntCondition { lhs, rhs, .. }
		| ExprKind::IntLogic { lhs, rhs, .. }
		| ExprKind::IntMin(lhs, rhs)
		| ExprKind::IntMax(lhs, rhs)
		| ExprKind::FloatArithmetic { lhs, rhs, .. }
		| ExprKind::FloatCondition { lhs, rhs, .. }
		| ExprKind::FloatMin(lhs, rhs)
		| ExprKind::FloatMax(lhs, rhs)
		| ExprKind::BoolCondition { lhs, rhs, .. }
		| ExprKind::BoolLogic { lhs, rhs, .. }
		| ExprKind::SliceFromRaw { ptr: lhs, len: rhs } => {
			let a = lower_expr(cre, deps, ty_info, bld, lhs);
			let b = lower_expr(cre, deps, ty_info, bld, rhs);
			let tmp = bld.new_temp(ty, span);
			bld.push_assign(
				Place::from_local(tmp),
				Rvalue::Binary {
					expr: id,
					lhs: a,
					rhs: b,
				},
				span,
			);
			Operand::Move(Place::from_local(tmp))
		}

		ExprKind::AtomicFence(_) => {
			let tmp = bld.new_temp(ty, span);
			let ops = vec![];
			bld.push_assign(Place::from_local(tmp), Rvalue::Op { expr: id, ops }, span);
			Operand::Const(None)
		}

		ExprKind::Syscall { args }
		| ExprKind::VecMath { args, .. }
		| ExprKind::Atomic { args, .. }
		| ExprKind::Simd { args, .. }
		| ExprKind::Subgroup { args, .. }
		| ExprKind::Texture { args, .. } => {
			let ops: Vec<Operand> = cre
				.extra_get(args)
				.map(|a| lower_expr(cre, deps, ty_info, bld, a))
				.collect();
			let tmp = bld.new_temp(ty, span);
			bld.push_assign(
				Place::from_local(tmp),
				Rvalue::Op { expr: id, ops },
				span,
			);
			Operand::Move(Place::from_local(tmp))
		}
	}
}
