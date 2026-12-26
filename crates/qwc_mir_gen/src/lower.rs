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
	StatementKind, TerminatorKind,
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
	let defaults: rustc_hash::FxHashSet<_> = cre
		.ids::<hir::Type>()
		.filter_map(|id| match cre.get(id).kind {
			TypeKind::ItemTrait { defaults, .. } => defaults.filter(|id| id.cid() == cre.cid()),
			_ => None,
		})
		.collect();
	for id in defaults {
		lower_item(cre, deps, ty_info, sin, out, id, false);
	}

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

	let templates: rustc_hash::FxHashSet<_> = cre
		.ids::<hir::Item>()
		.filter_map(|id| match cre.get(id).kind {
			ItemKind::GenericNS { rng, .. } => Some(rng),
			_ => None,
		})
		.flat_map(|rng| cre.extra_get(rng))
		.filter_map(|id| match cre.get(id).kind {
			ItemKind::Using { kind } => match ty_kind(cre, deps, kind) {
				TypeKind::GenericRaw { kind, .. } => Some(kind),
				_ => Some(kind),
			},
			_ => None,
		})
		.collect();

	for id in cre.ids::<hir::Item>() {
		let path = cre.get(id).path;
		if matches!(cre.get(id).kind, ItemKind::Function { .. })
			&& matches!(cre.get(path), hir::DefPath::Spec { .. })
			&& !crate::ty_info::mentions_param(cre, deps, &templates, path)
		{
			if cre.get(id).attr.contains(ItemAttr::Reached) {
				out.reached.push(id);
			}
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
			if cre.get(item_id).attr.contains(ItemAttr::ReturnsHeld) {
				hir::Lifetime::Held
			} else {
				extract_return_lifetime(cre, deps, ret)
			},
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
		cre,
		deps,
		ty_info,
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
			let pos = tail_pos(cre, body_expr);
			let tmp = bld.raw_temp(cre.get(body_expr).ety, pos);
			bld.push_assign(Place::from_local(tmp), Rvalue::Use(tail_op), pos);
			bld.set_return_local(tmp);
			Some(Operand::Move(Place::from_local(tmp)))
		}
	} else {
		None
	};

	bld.finish(tail_ret)
}

/// The index checks a place needs, in the order its indices are written.
type Checks = Vec<(StatementKind, qwc_diagnostic::Span)>;

/// The place that `id` names; `None` if it is a value.
fn lower_place(
	cre: &hir::Krate,
	deps: &hir::Deps,
	ty_info: &TypeInfo,
	bld: &mut MirBuilder,
	id: ExprId,
) -> Option<Place> {
	let mut checks = vec![];
	let place = place_parts(cre, deps, ty_info, bld, id, &mut checks);
	push_checks(bld, checks);
	place
}

/// The checks come once everything in the place is evaluated: a later index may change the slice
/// an earlier one is for.
fn push_checks(bld: &mut MirBuilder, checks: Checks) {
	for (check, span) in checks {
		bld.push_stmt(check, span);
	}
}

fn place_parts(
	cre: &hir::Krate,
	deps: &hir::Deps,
	ty_info: &TypeInfo,
	bld: &mut MirBuilder,
	id: ExprId,
	checks: &mut Checks,
) -> Option<Place> {
	let e = cre.get(id);
	match e.kind {
		ExprKind::LocalRef(idx) => Some(Place::from_local(LocalId(idx))),
		ExprKind::GlobalRef(item) if is_variable(cre, deps, item) => {
			Some(Place::from_local(bld.global_local(item, e.ety, e.pos)))
		}
		ExprKind::Field { target, idx } => {
			let mut base = base_parts(cre, deps, ty_info, bld, target, checks);
			if matches!(
				ty_kind(cre, deps, cre.get(target).ety),
				TypeKind::Ref { .. } | TypeKind::Ptr { .. }
			) {
				base = base.project(Projection::Deref);
			}
			Some(base.project(Projection::Field(idx)))
		}
		ExprKind::Deref(inner, volatile) => {
			let base = base_parts(cre, deps, ty_info, bld, inner, checks);
			let mut place = base.project(Projection::Deref);
			place.volatile |= volatile;
			Some(place)
		}
		ExprKind::Index {
			target,
			index,
			volatile,
			checked,
		} => {
			let mut base = base_parts(cre, deps, ty_info, bld, target, checks);
			if matches!(
				ty_kind(cre, deps, cre.get(target).ety),
				TypeKind::Ref { .. } | TypeKind::Ptr { .. }
			) {
				base = base.project(Projection::Deref);
				base.volatile |= volatile;
			}
			if let ExprKind::Const(idx) = cre.get(index).kind
				&& let Some(idx) = idx.int_bits()
			{
				if checked {
					let place = base.clone();
					let index = Operand::Const(Some(index));
					checks.push((StatementKind::CheckIndex { place, index }, e.pos));
				}
				return Some(base.project(Projection::ConstIndex(idx as u64)));
			}
			let idx_op = lower_expr(cre, deps, ty_info, bld, index);
			let idx_local = match idx_op {
				Operand::Copy(p) | Operand::Move(p) if p.is_local() && bld.is_temp(p.local) => p.local,
				other => {
					let tmp = bld.new_temp(cre.get(index).ety, cre.get(index).pos);
					bld.push_assign(
						Place::from_local(tmp),
						Rvalue::Use(other),
						cre.get(index).pos,
					);
					tmp
				}
			};
			if checked {
				let place = base.clone();
				let index = Operand::Copy(Place::from_local(idx_local));
				checks.push((StatementKind::CheckIndex { place, index }, e.pos));
			}
			Some(base.project(Projection::Index(idx_local)))
		}
		ExprKind::VariantPayload { val, case } => {
			let base = base_parts(cre, deps, ty_info, bld, val, checks);
			Some(base.project(Projection::VariantPayload(case)))
		}
		_ => None,
	}
}

fn is_variable(cre: &hir::Krate, deps: &hir::Deps, item: hir::ItemId) -> bool {
	matches!(
		krate_of(cre, deps, item.cid()).get(item).kind,
		ItemKind::Variable { .. }
	)
}

/// The place of `id`; a value that has none is kept in a temporary.
fn base_place(
	cre: &hir::Krate,
	deps: &hir::Deps,
	ty_info: &TypeInfo,
	bld: &mut MirBuilder,
	id: ExprId,
) -> Place {
	let mut checks = vec![];
	let place = base_parts(cre, deps, ty_info, bld, id, &mut checks);
	push_checks(bld, checks);
	place
}

fn base_parts(
	cre: &hir::Krate,
	deps: &hir::Deps,
	ty_info: &TypeInfo,
	bld: &mut MirBuilder,
	id: ExprId,
	checks: &mut Checks,
) -> Place {
	if let Some(place) = place_parts(cre, deps, ty_info, bld, id, checks) {
		return place;
	}
	let op = lower_expr(cre, deps, ty_info, bld, id);
	let pos = cre.get(id).pos;
	let tmp = Place::from_local(bld.place_temp(id, pos));
	bld.push_assign(tmp.clone(), Rvalue::Use(op), pos);
	tmp
}

/// Lowers `id` in a scope of its own, at whose end its temporaries are dropped.
fn lower_scoped(
	cre: &hir::Krate,
	deps: &hir::Deps,
	ty_info: &TypeInfo,
	bld: &mut MirBuilder,
	id: ExprId,
) -> Operand {
	let e = cre.get(id);
	let depth = bld.scope_depth();
	bld.push_scope();
	let mut op = lower_expr(cre, deps, ty_info, bld, id);
	if let Operand::Copy(p) | Operand::Move(p) = &op
		&& !bld.is_terminated()
		&& bld.ends_within(depth, p.local)
	{
		let tmp = Place::from_local(bld.temp_at(depth - 1, e.ety, e.pos));
		bld.push_assign(tmp.clone(), Rvalue::Use(op), e.pos);
		op = Operand::Move(tmp);
	}
	bld.pop_scope(e.pos);
	op
}

/// Lowers a statement whose value nothing takes.
fn lower_stmt(
	cre: &hir::Krate,
	deps: &hir::Deps,
	ty_info: &TypeInfo,
	bld: &mut MirBuilder,
	id: ExprId,
) {
	let e = cre.get(id);
	if let ExprKind::Let { .. } = e.kind {
		lower_expr(cre, deps, ty_info, bld, id);
		return;
	}

	bld.push_scope();
	let ignored = lower_expr(cre, deps, ty_info, bld, id);
	if let Operand::Move(p) = ignored {
		if p.is_local() {
			bld.push_stmt(StatementKind::StorageDead(p.local), e.pos);
		} else {
			let tmp = Place::from_local(bld.new_temp(e.ety, e.pos));
			bld.push_assign(tmp, Rvalue::Use(Operand::Move(p)), e.pos);
		}
	}
	bld.pop_scope(e.pos);
}

/// Lowers operands from left to right. One that names a place is read before a later one can
/// change it.
fn lower_operands(
	cre: &hir::Krate,
	deps: &hir::Deps,
	ty_info: &TypeInfo,
	bld: &mut MirBuilder,
	ids: &[ExprId],
) -> Vec<Operand> {
	let mut ops = vec![Operand::Const(None); ids.len()];
	let order = written_order(cre, ids);
	for (i, &at) in order.iter().enumerate() {
		let later: Vec<ExprId> = order[i + 1..].iter().map(|&at| ids[at]).collect();
		let op = lower_expr(cre, deps, ty_info, bld, ids[at]);
		ops[at] = read_before(cre, bld, op, ids[at], &later);
	}
	ops
}

/// The indices of `ids` in the order they stand in the source. Fields and named arguments may be
/// written in another order than the one they are declared in.
fn written_order(cre: &hir::Krate, ids: &[ExprId]) -> Vec<usize> {
	let mut order: Vec<usize> = (0..ids.len()).collect();
	order.sort_by_key(|&at| cre.get(ids[at]).pos.start());
	order
}

/// `op`, the value of `id`, held in a temporary if evaluating `later` could change its place.
fn read_before(
	cre: &hir::Krate,
	bld: &mut MirBuilder,
	op: Operand,
	id: ExprId,
	later: &[ExprId],
) -> Operand {
	let (Operand::Copy(p) | Operand::Move(p)) = &op else {
		return op;
	};
	let shared = bld.is_global(p.local) || p.proj.contains(&Projection::Deref);
	if (bld.is_temp(p.local) && !shared) || !later.iter().any(|&l| may_write(cre, l, shared)) {
		return op;
	}
	let e = cre.get(id);
	let tmp = Place::from_local(bld.new_temp(e.ety, e.pos));
	bld.push_assign(tmp.clone(), Rvalue::Use(op), e.pos);
	Operand::Move(tmp)
}

/// Whether evaluating `id` could change a variable, or with `shared` what a reference or a global
/// holds.
fn may_write(cre: &hir::Krate, id: ExprId, shared: bool) -> bool {
	let kind = cre.get(id).kind;
	match kind {
		ExprKind::Assign { .. }
		| ExprKind::AssignIntArithmetic { .. }
		| ExprKind::AssignIntLogic { .. }
		| ExprKind::AssignFloatArithmetic { .. }
		| ExprKind::Ref(_, true) => return true,
		ExprKind::Call { .. }
		| ExprKind::IfaceCall { .. }
		| ExprKind::Atomic { .. }
		| ExprKind::Syscall { .. }
			if shared =>
		{
			return true;
		}
		_ => {}
	}
	let mut found = false;
	kind.for_each_child(cre, |child| found |= may_write(cre, child, shared));
	found
}

/// Where the value of a block comes from.
fn tail_pos(cre: &hir::Krate, mut id: ExprId) -> qwc_diagnostic::Span {
	while let ExprKind::Block {
		expr: Some(tail), ..
	} = cre.get(id).kind
	{
		id = tail;
	}
	cre.get(id).pos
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

/// The parameters that the references in what a function returns are from, as in `&@self T` or
/// `?&@self T`; elided if one does not say it.
fn extract_return_lifetime(cre: &hir::Krate, deps: &hir::Deps, ty: hir::TypeId) -> hir::Lifetime {
	let owner = krate_of(cre, deps, ty.cid());
	let parts: Vec<hir::TypeId> = match owner.get(ty).kind {
		TypeKind::Ref { lifetime, .. } => return lifetime,
		TypeKind::Tuple(items) => owner.extra_get(items).collect(),
		TypeKind::ItemVariant { cases, .. } => owner
			.extra_get(cases)
			.filter_map(|id| match *krate_of(cre, deps, id.cid()).get(id) {
				hir::Thing::Case(_, payload, _) => Some(payload),
				_ => None,
			})
			.collect(),
		_ => return hir::Lifetime::Elided,
	};
	let mut from = 0;
	for part in parts {
		match (
			ty_kind(cre, deps, part),
			extract_return_lifetime(cre, deps, part),
		) {
			(_, hir::Lifetime::ParamSet(mask)) => from |= mask,
			(
				TypeKind::Unit
				| TypeKind::Int(..)
				| TypeKind::ArchInt(_)
				| TypeKind::Float(_)
				| TypeKind::Bool
				| TypeKind::Char,
				_,
			) => {}
			_ => return hir::Lifetime::Elided,
		}
	}
	match from {
		0 => hir::Lifetime::Elided,
		mask => hir::Lifetime::ParamSet(mask),
	}
}

fn callee_ret_lifetime(cre: &hir::Krate, deps: &hir::Deps, callee: ExprId) -> hir::Lifetime {
	let callee = match cre.get(callee).kind {
		ExprKind::BoundSelfMethod { callee, .. } => callee,
		_ => callee,
	};
	let held = match cre.get(callee).kind {
		ExprKind::GlobalRef(item) => krate_of(cre, deps, item.cid())
			.get(item)
			.attr
			.contains(ItemAttr::ReturnsHeld),
		ExprKind::TraitMethod { held, .. } => held,
		_ => false,
	};
	if held {
		return hir::Lifetime::Held;
	}
	match ty_kind(cre, deps, cre.get(callee).ety) {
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
		&& let TypeKind::Ref { ism: have_ism, .. } = ty_kind(cre, deps, e.ety)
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
		let place = base_place(cre, deps, ty_info, bld, inner);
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
	} else if let TypeKind::Ref {
		ism: true, view, ..
	} = ty_kind(cre, deps, e.ety)
		&& let Some(place) = lower_place(cre, deps, ty_info, bld, id)
	{
		let tmp = bld.new_temp(e.ety, e.pos);
		bld.push_assign(
			Place::from_local(tmp),
			Rvalue::Reborrow {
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
		| ExprKind::TraitMethod { .. }
		| ExprKind::TypeOf { .. }
		| ExprKind::SizeOf(..)
		| ExprKind::AlignOf(..)
		| ExprKind::VariantCtor { .. }
		| ExprKind::GpuBuiltin(..)
		| ExprKind::GpuBarrier(..) => Operand::Const(Some(id)),

		ExprKind::Const(hir::Const::Array(_, items)) => {
			let items: Vec<ExprId> = cre.extra_get(items).collect();
			let ops = lower_operands(cre, deps, ty_info, bld, &items);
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
			let items: Vec<ExprId> = cre.extra_get(items).collect();
			let mut ops = lower_operands(cre, deps, ty_info, bld, &items);
			for (op, &item) in ops.iter_mut().zip(&items) {
				if let Operand::Move(p) = op
					&& ty_info.is_copy(cre, deps, cre.get(item).ety)
				{
					*op = Operand::Copy(p.clone());
				}
			}
			// Nothing takes the elements, so they end here.
			if cre.get(count).kind == ExprKind::Const(hir::Const::U64(0)) {
				for op in ops.drain(..) {
					if let Operand::Move(p) = op
						&& p.is_local()
					{
						bld.push_stmt(StatementKind::StorageDead(p.local), span);
					}
				}
			}
			let tmp = bld.new_temp(ty, span);
			bld.push_assign(Place::from_local(tmp), Rvalue::Op { expr: id, ops }, span);
			Operand::Move(Place::from_local(tmp))
		}

		ExprKind::GenericRaw { kind, .. } => lower_expr(cre, deps, ty_info, bld, kind),

		ExprKind::GlobalRef(item) if !is_variable(cre, deps, item) => Operand::Const(Some(id)),

		ExprKind::LocalRef(_)
		| ExprKind::GlobalRef(_)
		| ExprKind::Field { .. }
		| ExprKind::Deref(..)
		| ExprKind::Index { .. }
		| ExprKind::VariantPayload { .. } => {
			let p = lower_place(cre, deps, ty_info, bld, id).expect("names a place");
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
			let place = base_place(cre, deps, ty_info, bld, inner);
			let tmp = bld.new_temp(ty, span);
			bld.push_assign(
				Place::from_local(tmp),
				Rvalue::Ref { kind, place, view },
				span,
			);
			Operand::Move(Place::from_local(tmp))
		}

		ExprKind::Let { local, init } => {
			let loc = LocalId(local);
			bld.extend(init);
			// What a hidden local holds is looked at in the rest of the block.
			let init_op = if bld.is_temp(loc) {
				lower_expr(cre, deps, ty_info, bld, init)
			} else {
				lower_scoped(cre, deps, ty_info, bld, init)
			};
			bld.register_local_in_scope(loc, span);
			bld.push_assign(Place::from_local(loc), Rvalue::Use(init_op), span);
			Operand::Const(None)
		}

		ExprKind::Assign { lhs, rhs } => {
			let rhs_op = lower_expr(cre, deps, ty_info, bld, rhs);
			let mut rhs_op = read_before(cre, bld, rhs_op, rhs, &[lhs]);
			if let Operand::Copy(p) | Operand::Move(p) = &rhs_op
				&& p.proj.iter().any(|pr| matches!(pr, Projection::Deref))
			{
				let tmp = bld.new_temp(cre.get(rhs).ety, cre.get(rhs).pos);
				bld.push_assign(
					Place::from_local(tmp),
					Rvalue::Use(rhs_op),
					cre.get(rhs).pos,
				);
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
			let rhs_op = read_before(cre, bld, rhs_op, rhs, &[lhs]);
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
			let depth = bld.scope_depth();
			bld.push_scope();
			for s in cre.extra_get(stmt) {
				if bld.is_terminated() {
					break;
				}
				lower_stmt(cre, deps, ty_info, bld, s);
			}
			let res = if !bld.is_terminated()
				&& let Some(tail) = expr
			{
				let op = lower_scoped(cre, deps, ty_info, bld, tail);
				if matches!(
					ty_kind(cre, deps, cre.get(tail).ety),
					TypeKind::Unit | TypeKind::Never
				) {
					Operand::Const(None)
				} else {
					let pos = tail_pos(cre, tail);
					let tmp = Place::from_local(bld.temp_at(depth - 1, ty, pos));
					bld.push_assign(tmp.clone(), Rvalue::Use(op), pos);
					Operand::Move(tmp)
				}
			} else {
				Operand::Const(None)
			};
			bld.pop_scope(span);
			res
		}

		ExprKind::If { cond, then, elsb } => {
			let cond_op = lower_scoped(cre, deps, ty_info, bld, cond);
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

		ExprKind::Loop { id: loop_id, blok } => {
			let head_bb = bld.new_block(span);
			// The one way back to the head, there even if no round ends.
			let next_bb = bld.new_block(span);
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
				continue_bb: next_bb,
			});

			let scope_depth = bld.scope_depth();
			bld.push_loop(
				loop_id,
				LoopTarget {
					continue_bb: next_bb,
					break_bb: exit_bb,
					break_dest: dest.clone(),
					scope_depth,
				},
			);

			let _ = lower_scoped(cre, deps, ty_info, bld, blok);
			if !bld.is_terminated() {
				bld.terminate(TerminatorKind::Goto(next_bb), span);
			}
			bld.switch_to(next_bb);
			bld.terminate(TerminatorKind::Goto(head_bb), span);

			bld.pop_loop(loop_id);
			bld.switch_to(exit_bb);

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
				let tmp = bld.raw_temp(cre.get(val).ety, tail_pos(cre, val));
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
					let later: Vec<ExprId> = cre.extra_get(args).collect();
					let this_op = read_before(cre, bld, this_op, this, &later);
					let c_op = lower_expr(cre, deps, ty_info, bld, inner_callee);
					(c_op, vec![this_op])
				}
				_ => (lower_expr(cre, deps, ty_info, bld, callee), Vec::new()),
			};
			let arg_list: Vec<ExprId> = cre.extra_get(args).collect();
			let first = arg_ops.len();
			arg_ops.resize(first + arg_list.len(), Operand::Const(None));
			let order = written_order(cre, &arg_list);
			for (i, &at) in order.iter().enumerate() {
				let arg = arg_list[at];
				let param_idx = first + at;
				let allow_tp = param_idx == 0 && arg_list.len() > 1;
				let op = lower_call_arg(
					cre,
					deps,
					ty_info,
					bld,
					arg,
					param_tys.get(param_idx).copied(),
					allow_tp,
				);
				let later: Vec<ExprId> = order[i + 1..].iter().map(|&at| arg_list[at]).collect();
				arg_ops[param_idx] = read_before(cre, bld, op, arg, &later);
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
			this,
			args,
			fn_ty,
			held,
			..
		} => {
			let ret_lifetime = match ty_kind(cre, deps, fn_ty) {
				_ if held => hir::Lifetime::Held,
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
			for (i, &arg) in arg_list.iter().enumerate() {
				let param_idx = arg_ops.len();
				let op = lower_call_arg(
					cre,
					deps,
					ty_info,
					bld,
					arg,
					param_tys.get(param_idx).copied(),
					false,
				);
				arg_ops.push(read_before(cre, bld, op, arg, &arg_list[i + 1..]));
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
			let fields: Vec<ExprId> = cre.extra_get(fields).collect();
			let ops = lower_operands(cre, deps, ty_info, bld, &fields);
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
				bld.push_assign(Place::from_local(tmp), Rvalue::Unary { expr: id, op }, span);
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
		| ExprKind::FatPtrData(x)
		| ExprKind::StrAsBytes(x)
		| ExprKind::GpuNonUniform(x) => {
			let op = lower_expr(cre, deps, ty_info, bld, x);
			let tmp = bld.new_temp(ty, span);
			bld.push_assign(Place::from_local(tmp), Rvalue::Unary { expr: id, op }, span);
			Operand::Move(Place::from_local(tmp))
		}

		// The length is only read, also through a `&uniq`.
		ExprKind::FatPtrLen(x) => {
			let x_ty = cre.get(x).ety;
			let place = match ty_kind(cre, deps, x_ty) {
				TypeKind::Ref { ism: true, .. } => lower_place(cre, deps, ty_info, bld, x),
				_ => None,
			};
			let op = match place {
				Some(place) => {
					let tmp = bld.new_temp(x_ty, span);
					bld.push_assign(
						Place::from_local(tmp),
						Rvalue::Reborrow {
							kind: BorrowKind::Shared,
							place,
							view: hir::ViewMask::NONE,
						},
						span,
					);
					Operand::Move(Place::from_local(tmp))
				}
				None => lower_expr(cre, deps, ty_info, bld, x),
			};
			let tmp = bld.new_temp(ty, span);
			bld.push_assign(Place::from_local(tmp), Rvalue::Unary { expr: id, op }, span);
			Operand::Move(Place::from_local(tmp))
		}

		ExprKind::IntCast(x)
		| ExprKind::FloatCast(x)
		| ExprKind::IntToFloatCast(x)
		| ExprKind::FloatToIntCast(x)
		| ExprKind::CastToIfaceRef { ref_of_expr: x, .. }
		| ExprKind::CastToSlice(x)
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
			let a = read_before(cre, bld, a, lhs, &[rhs]);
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
			let args: Vec<ExprId> = cre.extra_get(args).collect();
			let ops = lower_operands(cre, deps, ty_info, bld, &args);
			let tmp = bld.new_temp(ty, span);
			bld.push_assign(Place::from_local(tmp), Rvalue::Op { expr: id, ops }, span);
			Operand::Move(Place::from_local(tmp))
		}
	}
}
