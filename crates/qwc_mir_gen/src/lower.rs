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
	self as mir, AggregateKind, BinaryOp, Body, BorrowKind, Callee, CastOp, Const, Constant,
	Lifetime, LocalDecl, LocalId, MergeInfo, Op, Operand, Place, Projection, Rvalue, StatementKind,
	TerminatorKind, UnaryOp,
};
use qwc_ops::{FloatArithmeticOp, FloatUnaryOp};

use crate::{
	builder::{LoopTarget, MirBuilder},
	ops,
	symbols::Gen,
};


/// Lowers what the item `id` holds. What is no `root` is a template: it is lowered to be checked,
/// and code comes from its instances.
pub fn lower_item(g: &mut Gen, id: ItemId, root: bool) {
	let cre = g.home;
	let item = cre.get(id);
	if item.attr.contains(ItemAttr::Template) {
		return;
	}
	match item.kind {
		ItemKind::RootNS { rng } | ItemKind::NameSpace { rng } => {
			for sub in cre.extra_get(rng) {
				lower_item(g, sub, root);
			}
		}
		ItemKind::GenericNS { rng, .. } => {
			for sub in cre.extra_get(rng) {
				lower_item(g, sub, false);
			}
		}
		ItemKind::Impl { methods, .. } => {
			for id in cre.extra_get(methods) {
				lower_item(g, id, root);
			}
		}
		ItemKind::Function { expr: Some(_), .. } => {
			if root {
				let sym = g.symbol(id);
				g.roots.push(sym);
			}
			lower_fn(g, id, !root);
		}
		ItemKind::Variable { .. } if root => {
			let sym = g.symbol(id);
			g.roots.push(sym);
		}
		ItemKind::Task { .. } => lower_fn(g, id, true),
		ItemKind::Using { .. } | ItemKind::Variable { .. } | ItemKind::Function { expr: None, .. } => {}
	}
}

/// Lowers the instances of generic items whose arguments are all known.
pub fn lower_instances(g: &mut Gen) {
	let (cre, deps) = (g.home, g.deps);
	let defaults: rustc_hash::FxHashSet<_> = cre
		.ids::<hir::Type>()
		.filter_map(|id| match cre.get(id).kind {
			TypeKind::ItemTrait { defaults, .. } => defaults.filter(|id| id.cid() == cre.cid()),
			_ => None,
		})
		.collect();
	for id in defaults {
		lower_item(g, id, false);
	}

	let templates: rustc_hash::FxHashSet<_> = cre
		.ids::<hir::Item>()
		.filter_map(|id| match cre.get(id).kind {
			ItemKind::GenericNS { rng, .. } => Some(rng),
			_ => None,
		})
		.flat_map(|rng| cre.extra_get(rng))
		.filter_map(|id| match cre.get(id).kind {
			ItemKind::Using { kind } => match g.krate(kind.cid()).get(kind).kind {
				TypeKind::GenericRaw { kind, .. } => Some(kind),
				_ => Some(kind),
			},
			_ => None,
		})
		.collect();

	for id in cre.ids::<hir::Item>() {
		let item = cre.get(id);
		if matches!(item.kind, ItemKind::Function { expr: Some(_), .. })
			&& !item.attr.contains(ItemAttr::Template)
			&& matches!(cre.get(item.path), hir::DefPath::Spec { .. })
			&& !crate::params::mentions_param(cre, deps, &templates, item.path)
		{
			if item.attr.contains(ItemAttr::Reached) {
				let sym = g.symbol(id);
				g.roots.push(sym);
			}
			lower_fn(g, id, false);
		}
	}
}

/// Lowers the body of the function `id`, of this crate or of another one.
pub fn lower_fn(g: &mut Gen, id: ItemId, template: bool) {
	let cre = g.krate(id.cid());
	let item = cre.get(id);
	let (ItemKind::Function {
		kind: fn_ty,
		expr: Some(expr),
	}
	| ItemKind::Task { kind: fn_ty, expr }) = item.kind
	else {
		unreachable!()
	};
	let span = cre.get(expr).pos;

	let owner = g.krate(fn_ty.cid());
	let TypeKind::Fun {
		self_kind,
		args,
		ret,
		..
	} = owner.get(fn_ty).kind
	else {
		unreachable!()
	};
	let params: Vec<hir::TypeId> = (self_kind.into_iter())
		.chain(owner.extra_get(args).map(|id| match *owner.get(id) {
			hir::Thing::NamedType(_, ty) => ty,
			_ => unreachable!(),
		}))
		.collect();
	let param_count = params.len() as u32;

	let mut local = |name, ty, ism, span, is_temp| LocalDecl {
		name,
		ty: g.conv.ty(ty),
		ism,
		span,
		is_temp,
		global: None,
	};
	let locals: Vec<LocalDecl> = match cre.locals(id) {
		Some(table) => (table.vars.iter())
			.map(|v| local((!v.hidden).then_some(v.name), v.ty, v.ism, v.span, v.hidden))
			.collect(),
		// A function the compiler made has none.
		None => (params.iter())
			.map(|&ty| local(None, ty, false, span, false))
			.collect(),
	};

	let consumes_self = self_kind.is_some_and(|ty| {
		!matches!(
			g.krate(ty.cid()).get(ty).kind,
			TypeKind::Ref { .. } | TypeKind::Ptr { .. }
		)
	});
	let body = Body {
		sym: (!template).then(|| g.symbol(id)),
		name: item.name,
		foreign: id.cid() != g.home.cid(),
		instance: g.is_instance(id),
		param_count,
		locals,
		blocks: vec![],
		far_jumps: vec![],
		span,
		is_drop_fn: g.is_drop_fn(id),
		discharges_linear_self: consumes_self && g.is_linear_method(id),
		return_locals: vec![],
		ret_lifetime: match item.attr.contains(ItemAttr::ReturnsHeld) {
			true => Lifetime::Held,
			false => return_lifetime(g, ret),
		},
	};

	let mut bld = MirBuilder::new(g, cre, template, body);
	let tail = lower_expr(&mut bld, expr);
	let ety = cre.get(expr).ety;
	let mut ret = None;
	if !bld.is_terminated() {
		if bld.is_never(ety) {
			bld.terminate(TerminatorKind::Unreachable, span);
		} else if !bld.is_nothing(ety) {
			let pos = tail_pos(cre, expr);
			let tmp = bld.raw_temp(ety, pos);
			bld.push_assign(Place::from_local(tmp), Rvalue::Use(tail), pos);
			bld.set_return_local(tmp);
			ret = Some(Operand::Move(Place::from_local(tmp)));
		}
	}
	let body = bld.finish(ret);
	g.add_body(body);
}

/// The index checks a place needs, in the order its indices are written.
type Checks = Vec<(StatementKind, qwc_diagnostic::Span)>;

/// The place that `id` names; `None` if it is a value.
fn lower_place(bld: &mut MirBuilder, id: ExprId) -> Option<Place> {
	let mut checks = vec![];
	let place = place_parts(bld, id, &mut checks);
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

fn place_parts(bld: &mut MirBuilder, id: ExprId, checks: &mut Checks) -> Option<Place> {
	let cre = bld.cre;
	let e = cre.get(id);
	match e.kind {
		ExprKind::LocalRef(idx) => Some(Place::from_local(LocalId(idx))),
		ExprKind::GlobalRef(item) if is_variable(bld, item) => {
			Some(Place::from_local(bld.global_local(item, e.ety, e.pos)))
		}
		ExprKind::Field { target, idx } => {
			let mut base = base_parts(bld, target, checks);
			if bld.is_address(cre.get(target).ety) {
				base = base.project(Projection::Deref);
			}
			Some(base.project(Projection::Field(idx)))
		}
		ExprKind::Deref(inner, volatile) => {
			let base = base_parts(bld, inner, checks);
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
			let mut base = base_parts(bld, target, checks);
			if bld.is_address(cre.get(target).ety) {
				base = base.project(Projection::Deref);
				base.volatile |= volatile;
			}
			if let ExprKind::Const(idx) = cre.get(index).kind
				&& let Some(idx) = idx.int_bits()
			{
				if checked {
					let place = base.clone();
					let index = lower_expr(bld, index);
					checks.push((StatementKind::CheckIndex { place, index }, e.pos));
				}
				return Some(base.project(Projection::ConstIndex(idx as u64)));
			}
			let idx_op = lower_expr(bld, index);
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
			let base = base_parts(bld, val, checks);
			Some(base.project(Projection::VariantPayload(case)))
		}
		_ => None,
	}
}

fn is_variable(bld: &MirBuilder, item: ItemId) -> bool {
	let krate = bld.g.krate(item.cid());
	matches!(krate.get(item).kind, ItemKind::Variable { .. })
}

/// The place of `id`; a value that has none is kept in a temporary.
fn base_place(bld: &mut MirBuilder, id: ExprId) -> Place {
	let mut checks = vec![];
	let place = base_parts(bld, id, &mut checks);
	push_checks(bld, checks);
	place
}

fn base_parts(bld: &mut MirBuilder, id: ExprId, checks: &mut Checks) -> Place {
	let cre = bld.cre;
	if let Some(place) = place_parts(bld, id, checks) {
		return place;
	}
	let op = lower_expr(bld, id);
	let pos = cre.get(id).pos;
	let tmp = Place::from_local(bld.place_temp(id, pos));
	bld.push_assign(tmp.clone(), Rvalue::Use(op), pos);
	tmp
}

/// Lowers `id` in a scope of its own, at whose end its temporaries are dropped.
fn lower_scoped(bld: &mut MirBuilder, id: ExprId) -> Operand {
	let cre = bld.cre;
	let e = cre.get(id);
	let depth = bld.scope_depth();
	bld.push_scope();
	let mut op = lower_expr(bld, id);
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
fn lower_stmt(bld: &mut MirBuilder, id: ExprId) {
	let cre = bld.cre;
	let e = cre.get(id);
	if let ExprKind::Let { .. } = e.kind {
		lower_expr(bld, id);
		return;
	}

	bld.push_scope();
	let ignored = lower_expr(bld, id);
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
fn lower_operands(bld: &mut MirBuilder, ids: &[ExprId]) -> Vec<Operand> {
	let cre = bld.cre;
	let mut ops = vec![Operand::UNIT; ids.len()];
	let order = written_order(cre, ids);
	for (i, &at) in order.iter().enumerate() {
		let later: Vec<ExprId> = order[i + 1..].iter().map(|&at| ids[at]).collect();
		let op = lower_expr(bld, ids[at]);
		ops[at] = read_before(bld, op, ids[at], &later);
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
fn read_before(bld: &mut MirBuilder, op: Operand, id: ExprId, later: &[ExprId]) -> Operand {
	let cre = bld.cre;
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
	bld: &mut MirBuilder,
	place: Place,
	ty: hir::TypeId,
	span: qwc_diagnostic::Span,
) -> Operand {
	if bld.is_copy(ty) {
		return Operand::Copy(place);
	}
	if let &mir::TypeKind::Ref {
		uniq: true, view, ..
	} = bld.kind(ty)
	{
		// Implicit reborrow of `&uniq T` (or partial `&{..., uniq f} T`) so passing to calls
		// does not consume the binding.
		let kind = BorrowKind::Unique;
		return in_temp(bld, ty, Rvalue::Reborrow { kind, place, view }, span);
	}
	Operand::Move(place)
}

/// Lets `op`, of type `ty`, be read more than once if the type allows it.
fn make_copy(bld: &mut MirBuilder, op: &mut Operand, ty: hir::TypeId) {
	if let Operand::Move(place) = op
		&& bld.is_copy(ty)
	{
		*op = Operand::Copy(place.clone());
	}
}

/// The value of `rvalue`, in a temporary of its own.
fn in_temp(
	bld: &mut MirBuilder,
	ty: hir::TypeId,
	rvalue: Rvalue,
	span: qwc_diagnostic::Span,
) -> Operand {
	let tmp = Place::from_local(bld.new_temp(ty, span));
	bld.push_assign(tmp.clone(), rvalue, span);
	Operand::Move(tmp)
}

/// The parameters that the references in what a function returns are from, as in `&@self T` or
/// `?&@self T`; elided if one does not say it.
fn return_lifetime(g: &Gen, ty: hir::TypeId) -> Lifetime {
	let owner = g.krate(ty.cid());
	let parts: Vec<hir::TypeId> = match owner.get(ty).kind {
		TypeKind::Ref { lifetime, .. } => {
			return match lifetime {
				hir::Lifetime::Static => Lifetime::Static,
				hir::Lifetime::ParamSet(mask) => Lifetime::Params(mask),
				hir::Lifetime::Held => Lifetime::Held,
				hir::Lifetime::Elided | hir::Lifetime::Region(_) => Lifetime::Elided,
			};
		}
		TypeKind::Tuple(items) => owner.extra_get(items).collect(),
		TypeKind::ItemVariant { cases, .. } => owner
			.extra_get(cases)
			.filter_map(|id| match *owner.get(id) {
				hir::Thing::Case(_, payload, _) => Some(payload),
				_ => None,
			})
			.collect(),
		_ => return Lifetime::Elided,
	};
	let mut from = 0;
	for part in parts {
		match (g.krate(part.cid()).get(part).kind, return_lifetime(g, part)) {
			(_, Lifetime::Params(mask)) => from |= mask,
			(
				TypeKind::Unit
				| TypeKind::Int(..)
				| TypeKind::ArchInt(_)
				| TypeKind::Float(_)
				| TypeKind::Bool
				| TypeKind::Char,
				_,
			) => {}
			_ => return Lifetime::Elided,
		}
	}
	match from {
		0 => Lifetime::Elided,
		mask => Lifetime::Params(mask),
	}
}

/// `return_lifetime` of the function type `fn_ty`; `held` if the function says so itself.
fn call_lifetime(g: &Gen, fn_ty: hir::TypeId, held: bool) -> Lifetime {
	match g.krate(fn_ty.cid()).get(fn_ty).kind {
		_ if held => Lifetime::Held,
		TypeKind::Fun { ret, .. } => return_lifetime(g, ret),
		_ => Lifetime::Elided,
	}
}

fn callee_param_types(g: &Gen, fn_ty: hir::TypeId) -> Vec<hir::TypeId> {
	let owner = g.krate(fn_ty.cid());
	let TypeKind::Fun {
		self_kind, args, ..
	} = owner.get(fn_ty).kind
	else {
		return vec![];
	};
	let args = owner.extra_get(args).filter_map(|id| match *owner.get(id) {
		hir::Thing::NamedType(_, ty) => Some(ty),
		_ => None,
	});
	self_kind.into_iter().chain(args).collect()
}

fn lower_call_arg(
	bld: &mut MirBuilder,
	id: ExprId,
	expected_ty: Option<hir::TypeId>,
	allow_two_phase: bool,
) -> Operand {
	let e = bld.cre.get(id);
	let have = match bld.kind(e.ety) {
		mir::TypeKind::Ref { uniq, .. } => Some(*uniq),
		_ => None,
	};
	if let Some(have_uniq) = have
		&& let Some(exp) = expected_ty
		&& let &mir::TypeKind::Ref {
			uniq, poly, view, ..
		} = bld.kind(exp)
	{
		// Coercing `&uniq T` -> `&T` (shared) or narrowing `&uniq T`/`&T`/`&{...} T` -> `&{...} T`:
		let to_shared = !uniq && !poly && have_uniq;
		if (to_shared || view.is_partial())
			&& let Some(place) = lower_place(bld, id)
		{
			let kind = match view.uniq != 0 {
				true => BorrowKind::Unique,
				false => BorrowKind::Shared,
			};
			return in_temp(bld, exp, Rvalue::Reborrow { kind, place, view }, e.pos);
		}
	}
	if allow_two_phase {
		lower_two_phase_receiver(bld, id)
	} else {
		lower_expr(bld, id)
	}
}

fn lower_two_phase_receiver(bld: &mut MirBuilder, id: ExprId) -> Operand {
	let e = bld.cre.get(id);
	let &mir::TypeKind::Ref {
		uniq: true, view, ..
	} = bld.kind(e.ety)
	else {
		return lower_expr(bld, id);
	};
	let kind = BorrowKind::UniqueTwoPhase;
	if let ExprKind::Ref(inner, true) = e.kind {
		let place = base_place(bld, inner);
		in_temp(bld, e.ety, Rvalue::Ref { kind, place, view }, e.pos)
	} else if let Some(place) = lower_place(bld, id) {
		in_temp(bld, e.ety, Rvalue::Reborrow { kind, place, view }, e.pos)
	} else {
		lower_expr(bld, id)
	}
}

fn lower_expr(bld: &mut MirBuilder, id: ExprId) -> Operand {
	if bld.is_terminated() {
		return Operand::UNIT;
	}
	let cre = bld.cre;
	let e = cre.get(id);
	let span = e.pos;
	let ty = e.ety;

	match e.kind {
		// Only a template has them: an instance knows what they are.
		ExprKind::Error
		| ExprKind::GenericExpr { .. }
		| ExprKind::TraitMethod { .. }
		| ExprKind::TypeOf { .. }
		| ExprKind::VariantCtor { .. }
		| ExprKind::BoundSelfMethod { .. }
		| ExprKind::BoundIfaceMethod { .. } => constant(bld, ty, Const::Open),

		ExprKind::Const(hir::Const::Array(_, items)) => {
			let items: Vec<ExprId> = cre.extra_get(items).collect();
			let operands = lower_operands(bld, &items);
			let kind = AggregateKind::Array;
			in_temp(bld, ty, Rvalue::Aggregate { kind, operands }, span)
		}
		ExprKind::Const(val) => constant(bld, ty, ops::constant(val)),
		ExprKind::SizeOf(of) => {
			let of = bld.ty(of);
			constant(bld, ty, Const::SizeOf(of))
		}
		ExprKind::AlignOf(of) => {
			let of = bld.ty(of);
			constant(bld, ty, Const::AlignOf(of))
		}
		ExprKind::GlobalRef(item) if !is_variable(bld, item) => {
			let val = match bld.template {
				true => Const::Open,
				false => Const::Fun(bld.g.symbol(item)),
			};
			constant(bld, ty, val)
		}

		ExprKind::Repeat { items, count } => {
			let items: Vec<ExprId> = cre.extra_get(items).collect();
			let mut vals = lower_operands(bld, &items);
			for (op, &item) in vals.iter_mut().zip(&items) {
				make_copy(bld, op, cre.get(item).ety);
			}
			// Nothing takes the elements, so they end here.
			if cre.get(count).kind == ExprKind::Const(hir::Const::U64(0)) {
				for op in vals.drain(..) {
					if let Operand::Move(p) = op
						&& p.is_local()
					{
						bld.push_stmt(StatementKind::StorageDead(p.local), span);
					}
				}
			}
			let spans = items.iter().map(|&item| cre.get(item).pos);
			let items = vals.into_iter().zip(spans).collect();
			in_temp(bld, ty, Rvalue::Repeat { items }, span)
		}

		ExprKind::GenericRaw { kind, .. } => lower_expr(bld, kind),

		ExprKind::LocalRef(_)
		| ExprKind::GlobalRef(_)
		| ExprKind::Field { .. }
		| ExprKind::Deref(..)
		| ExprKind::Index { .. }
		| ExprKind::VariantPayload { .. } => {
			let p = lower_place(bld, id).expect("names a place");
			let volatile = p.volatile;
			let op = place_to_operand(bld, p, ty, span);
			if !volatile {
				return op;
			}
			// The access happens here, once, whatever becomes of the value.
			let mut op = in_temp(bld, ty, Rvalue::Use(op), span);
			make_copy(bld, &mut op, ty);
			op
		}

		ExprKind::Ref(inner, ism) => {
			let view = match bld.kind(ty) {
				mir::TypeKind::Ref { view, .. } => *view,
				_ => mir::ViewMask::NONE,
			};
			let kind = if ism {
				BorrowKind::Unique
			} else {
				BorrowKind::Shared
			};
			let place = base_place(bld, inner);
			in_temp(bld, ty, Rvalue::Ref { kind, place, view }, span)
		}

		ExprKind::Let { local, init } => {
			let loc = LocalId(local);
			bld.extend(init);
			// What a hidden local holds is looked at in the rest of the block.
			let init_op = if bld.is_temp(loc) {
				lower_expr(bld, init)
			} else {
				lower_scoped(bld, init)
			};
			bld.register_local_in_scope(loc, span);
			bld.push_assign(Place::from_local(loc), Rvalue::Use(init_op), span);
			Operand::UNIT
		}

		ExprKind::Assign { lhs, rhs } => {
			let rhs_op = lower_expr(bld, rhs);
			let mut rhs_op = read_before(bld, rhs_op, rhs, &[lhs]);
			if rhs_op.place().is_some_and(Place::has_deref) {
				let e = cre.get(rhs);
				rhs_op = in_temp(bld, e.ety, Rvalue::Use(rhs_op), e.pos);
			}
			if let Some(lhs_place) = lower_place(bld, lhs) {
				bld.push_assign(lhs_place, Rvalue::Use(rhs_op), span);
			} else {
				let _ = lower_expr(bld, lhs);
			}
			Operand::UNIT
		}

		ExprKind::AssignIntArithmetic { lhs, rhs, .. }
		| ExprKind::AssignIntLogic { lhs, rhs, .. }
		| ExprKind::AssignFloatArithmetic { lhs, rhs, .. } => {
			let op = match e.kind {
				ExprKind::AssignIntArithmetic { op, flg, .. } => {
					BinaryOp::Int(ops::int_arithmetic(op), ops::int_flag(flg))
				}
				ExprKind::AssignIntLogic { op, .. } => BinaryOp::Logic(ops::int_logic(op)),
				ExprKind::AssignFloatArithmetic { op, .. } => BinaryOp::Float(ops::float_arithmetic(op)),
				_ => unreachable!(),
			};
			let rhs_op = lower_expr(bld, rhs);
			let rhs = read_before(bld, rhs_op, rhs, &[lhs]);
			if let Some(place) = lower_place(bld, lhs) {
				let lhs = Operand::Copy(place.clone());
				bld.push_assign(place, Rvalue::Binary { op, lhs, rhs }, span);
			} else {
				let _ = lower_expr(bld, lhs);
			}
			Operand::UNIT
		}

		ExprKind::Block { stmt, expr } => {
			let depth = bld.scope_depth();
			bld.push_scope();
			for s in cre.extra_get(stmt) {
				if bld.is_terminated() {
					break;
				}
				lower_stmt(bld, s);
			}
			let res = if !bld.is_terminated()
				&& let Some(tail) = expr
			{
				let op = lower_scoped(bld, tail);
				if bld.is_nothing(cre.get(tail).ety) {
					Operand::UNIT
				} else {
					let pos = tail_pos(cre, tail);
					let tmp = Place::from_local(bld.temp_at(depth - 1, ty, pos));
					bld.push_assign(tmp.clone(), Rvalue::Use(op), pos);
					Operand::Move(tmp)
				}
			} else {
				Operand::UNIT
			};
			bld.pop_scope(span);
			res
		}

		ExprKind::If { cond, then, elsb } => {
			let cond_op = lower_scoped(bld, cond);
			let then_bb = bld.new_block(span);
			let else_bb = bld.new_block(span);
			let join_bb = bld.new_block(span);
			let dest = result_place(bld, ty, span);

			bld.set_merge(MergeInfo::Selection { merge_bb: join_bb });
			bld.terminate(
				TerminatorKind::Switch {
					discr: cond_op,
					then_bb,
					else_bb,
				},
				span,
			);

			let mut any_reaches_join = false;
			for (bb, arm) in [(then_bb, Some(then)), (else_bb, elsb)] {
				bld.switch_to(bb);
				let val = arm.map(|arm| lower_expr(bld, arm));
				if bld.is_terminated() {
					continue;
				}
				if let (Some(d), Some(val)) = (&dest, val) {
					bld.push_assign(d.clone(), Rvalue::Use(val), span);
				}
				bld.terminate(TerminatorKind::Goto(join_bb), span);
				any_reaches_join = true;
			}

			bld.switch_to(join_bb);
			if !any_reaches_join {
				bld.terminate(TerminatorKind::Unreachable, span);
				return Operand::UNIT;
			}
			dest.map_or(Operand::UNIT, Operand::Move)
		}

		ExprKind::Loop { id: loop_id, blok } => {
			let head_bb = bld.new_block(span);
			// The one way back to the head, there even if no round ends.
			let next_bb = bld.new_block(span);
			let exit_bb = bld.new_block(span);
			let dest = result_place(bld, ty, span);

			bld.terminate(TerminatorKind::Goto(head_bb), span);
			bld.switch_to(head_bb);
			bld.set_merge(MergeInfo::Loop {
				merge_bb: exit_bb,
				continue_bb: next_bb,
			});
			let body_bb = bld.new_block(span);
			bld.terminate(TerminatorKind::Goto(body_bb), span);
			bld.switch_to(body_bb);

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

			let _ = lower_scoped(bld, blok);
			if !bld.is_terminated() {
				bld.terminate(TerminatorKind::Goto(next_bb), span);
			}
			bld.switch_to(next_bb);
			bld.terminate(TerminatorKind::Goto(head_bb), span);

			bld.pop_loop();
			bld.switch_to(exit_bb);
			dest.map_or(Operand::UNIT, Operand::Move)
		}

		ExprKind::Break { target, val } => {
			let val = val.map(|v| lower_expr(bld, v));
			let lt = bld.get_loop(target);
			if let (Some(d), Some(op)) = (lt.break_dest, val) {
				bld.push_assign(d, Rvalue::Use(op), span);
			}
			bld.emit_unwind_scopes(lt.scope_depth, span);
			bld.jump(target, lt.break_bb, span);
			Operand::UNIT
		}

		ExprKind::Continue { target } => {
			let lt = bld.get_loop(target);
			bld.emit_unwind_scopes(lt.scope_depth, span);
			bld.jump(target, lt.continue_bb, span);
			Operand::UNIT
		}

		ExprKind::Return(val) => {
			let ret_op = lower_expr(bld, val);
			// Record return value in a dedicated temp before unwinding so borrowck checks
			// whether the returned reference borrows any local variable, and drops run after.
			let ety = cre.get(val).ety;
			let ret_val = if bld.is_nothing(ety) {
				None
			} else {
				let tmp = bld.raw_temp(ety, tail_pos(cre, val));
				bld.push_assign(Place::from_local(tmp), Rvalue::Use(ret_op), span);
				bld.set_return_local(tmp);
				Some(Operand::Move(Place::from_local(tmp)))
			};
			bld.emit_unwind_scopes(0, span);
			bld.terminate(TerminatorKind::Return(ret_val), span);
			Operand::UNIT
		}

		ExprKind::Trap => {
			bld.terminate(TerminatorKind::Trap, span);
			Operand::UNIT
		}

		ExprKind::GpuDiscard => operation(bld, Op::Discard, None, ty, span),

		ExprKind::Call { callee, args } => {
			let (callee, this) = match cre.get(callee).kind {
				ExprKind::BoundSelfMethod { callee, this } => (callee, Some(this)),
				_ => (callee, None),
			};
			let fn_ty = cre.get(callee).ety;
			let param_tys = callee_param_types(bld.g, fn_ty);
			let arg_list: Vec<ExprId> = cre.extra_get(args).collect();

			// The receiver comes before the arguments, as a two-phase borrow if it is a `&uniq self`.
			let mut arg_ops = vec![];
			let callee_op;
			if let Some(this) = this {
				let op = lower_call_arg(bld, this, param_tys.first().copied(), true);
				arg_ops.push(read_before(bld, op, this, &arg_list));
				callee_op = lower_expr(bld, callee);
			} else {
				callee_op = lower_expr(bld, callee);
			}
			let first = arg_ops.len();
			arg_ops.resize(first + arg_list.len(), Operand::UNIT);
			let order = written_order(cre, &arg_list);
			for (i, &at) in order.iter().enumerate() {
				let arg = arg_list[at];
				let param_idx = first + at;
				let allow_tp = param_idx == 0 && arg_list.len() > 1;
				let op = lower_call_arg(bld, arg, param_tys.get(param_idx).copied(), allow_tp);
				let later: Vec<ExprId> = order[i + 1..].iter().map(|&at| arg_list[at]).collect();
				arg_ops[param_idx] = read_before(bld, op, arg, &later);
			}

			let held = match cre.get(callee).kind {
				ExprKind::GlobalRef(item) => {
					let item = bld.g.krate(item.cid()).get(item);
					item.attr.contains(ItemAttr::ReturnsHeld)
				}
				ExprKind::TraitMethod { held, .. } => held,
				_ => false,
			};
			let lifetime = call_lifetime(bld.g, fn_ty, held);
			finish_call(bld, Callee::Fun(callee_op), arg_ops, lifetime, ty, span)
		}

		ExprKind::IfaceCall {
			this,
			args,
			method_idx,
			fn_ty,
			held,
			..
		} => {
			let param_tys = callee_param_types(bld.g, fn_ty);
			let mut list = vec![this];
			list.extend(cre.extra_get(args));
			let mut arg_ops = vec![];
			for (i, &arg) in list.iter().enumerate() {
				let op = lower_call_arg(bld, arg, param_tys.get(i).copied(), false);
				arg_ops.push(read_before(bld, op, arg, &list[i + 1..]));
			}
			let lifetime = call_lifetime(bld.g, fn_ty, held);
			let callee = Callee::Method {
				slot: method_idx,
				sig: bld.ty(fn_ty),
			};
			finish_call(bld, callee, arg_ops, lifetime, ty, span)
		}

		ExprKind::CombinatedInit { fields, .. } => {
			let fields: Vec<ExprId> = cre.extra_get(fields).collect();
			let operands = lower_operands(bld, &fields);
			let kind = AggregateKind::Struct;
			in_temp(bld, ty, Rvalue::Aggregate { kind, operands }, span)
		}

		ExprKind::VariantNew { case, payload, .. } => {
			let operands = vec![lower_expr(bld, payload)];
			let kind = AggregateKind::Variant(case);
			in_temp(bld, ty, Rvalue::Aggregate { kind, operands }, span)
		}

		ExprKind::VariantIs { val, case } => {
			// Inspecting the discriminant only reads/borrows `val`, does NOT move it!
			let val = match lower_place(bld, val) {
				Some(p) => Operand::Copy(p),
				None => lower_expr(bld, val),
			};
			let op = UnaryOp::IsCase(case);
			in_temp(bld, ty, Rvalue::Unary { op, val }, span)
		}

		ExprKind::IntNeg(x) => unary(bld, UnaryOp::IntNeg, x, ty, span),
		ExprKind::IntNot(x) | ExprKind::BoolNot(x) => unary(bld, UnaryOp::Not, x, ty, span),
		ExprKind::IntSwapBytes(x) => unary(bld, UnaryOp::SwapBytes, x, ty, span),
		ExprKind::IntAbs(x) => unary(bld, UnaryOp::IntAbs, x, ty, span),
		ExprKind::FloatNeg(x) => unary(bld, UnaryOp::Float(FloatUnaryOp::Neg), x, ty, span),
		ExprKind::FloatAbs(x) => unary(bld, UnaryOp::Float(FloatUnaryOp::Abs), x, ty, span),
		ExprKind::FloatSqrt(x) => unary(bld, UnaryOp::Float(FloatUnaryOp::Sqrt), x, ty, span),
		ExprKind::FloatFn(f, x) => unary(bld, UnaryOp::Float(ops::float_fn(f)), x, ty, span),
		ExprKind::FatPtrData(x) => unary(bld, UnaryOp::SliceData, x, ty, span),
		ExprKind::GpuNonUniform(x) => unary(bld, UnaryOp::NonUniform, x, ty, span),

		// The length is only read, also through a `&uniq`.
		ExprKind::FatPtrLen(x) => {
			let x_ty = cre.get(x).ety;
			let place = match bld.kind(x_ty) {
				mir::TypeKind::Ref { uniq: true, .. } => lower_place(bld, x),
				_ => None,
			};
			let val = match place {
				Some(place) => {
					let kind = BorrowKind::Shared;
					let view = mir::ViewMask::NONE;
					in_temp(bld, x_ty, Rvalue::Reborrow { kind, place, view }, span)
				}
				None => lower_expr(bld, x),
			};
			let op = UnaryOp::SliceLen;
			in_temp(bld, ty, Rvalue::Unary { op, val }, span)
		}

		ExprKind::IntCast(x) => cast(bld, CastOp::Int, x, ty, span),
		ExprKind::FloatCast(x) => cast(bld, CastOp::Float, x, ty, span),
		ExprKind::IntToFloatCast(x) => cast(bld, CastOp::IntToFloat, x, ty, span),
		ExprKind::FloatToIntCast(x) => cast(bld, CastOp::FloatToInt, x, ty, span),
		ExprKind::StrAsBytes(x) | ExprKind::CastToTrait { expr: x, .. } => {
			cast(bld, CastOp::Same, x, ty, span)
		}
		ExprKind::CastToSlice(x) => cast(bld, CastOp::ToSlice, x, ty, span),
		ExprKind::CastToPtr { expr: x } => cast(bld, CastOp::ToPtr, x, ty, span),
		ExprKind::CastToIfaceRef {
			ref_of_expr,
			ref_of_type,
			target_iface,
		} => {
			let op = match bld.template {
				true => CastOp::Same,
				false => CastOp::ToDyn(bld.g.table(ref_of_type, target_iface)),
			};
			cast(bld, op, ref_of_expr, ty, span)
		}

		ExprKind::IntArithmetic { op, flg, lhs, rhs } => {
			let op = BinaryOp::Int(ops::int_arithmetic(op), ops::int_flag(flg));
			binary(bld, op, lhs, rhs, ty, span)
		}
		ExprKind::IntLogic { op, lhs, rhs } => {
			binary(bld, BinaryOp::Logic(ops::int_logic(op)), lhs, rhs, ty, span)
		}
		ExprKind::BoolLogic { op, lhs, rhs } => binary(
			bld,
			BinaryOp::Logic(ops::bool_logic(op)),
			lhs,
			rhs,
			ty,
			span,
		),
		ExprKind::IntCondition { op, lhs, rhs } => {
			let op = BinaryOp::IntCompare(ops::int_condition(op));
			binary(bld, op, lhs, rhs, ty, span)
		}
		ExprKind::BoolCondition { op, lhs, rhs } => {
			let op = BinaryOp::IntCompare(ops::bool_condition(op));
			binary(bld, op, lhs, rhs, ty, span)
		}
		ExprKind::IntMin(lhs, rhs) => binary(bld, BinaryOp::IntMin, lhs, rhs, ty, span),
		ExprKind::IntMax(lhs, rhs) => binary(bld, BinaryOp::IntMax, lhs, rhs, ty, span),
		ExprKind::FloatArithmetic { op, lhs, rhs } => {
			let op = BinaryOp::Float(ops::float_arithmetic(op));
			binary(bld, op, lhs, rhs, ty, span)
		}
		ExprKind::FloatMin(lhs, rhs) => binary(
			bld,
			BinaryOp::Float(FloatArithmeticOp::Min),
			lhs,
			rhs,
			ty,
			span,
		),
		ExprKind::FloatMax(lhs, rhs) => binary(
			bld,
			BinaryOp::Float(FloatArithmeticOp::Max),
			lhs,
			rhs,
			ty,
			span,
		),
		ExprKind::FloatCondition { op, lhs, rhs } => {
			let op = BinaryOp::FloatCompare(ops::float_condition(op));
			binary(bld, op, lhs, rhs, ty, span)
		}
		ExprKind::SliceFromRaw { ptr, len } => binary(bld, BinaryOp::Slice, ptr, len, ty, span),

		ExprKind::Atomic {
			op,
			order,
			fail_order,
			args,
		} => {
			let args: Vec<ExprId> = cre.extra_get(args).collect();
			let (place, args) = if bld.is_address(cre.get(args[0]).ety) {
				let mut vals = lower_operands(bld, &args);
				let at = match vals.remove(0) {
					Operand::Copy(at) | Operand::Move(at) => at,
					at @ Operand::Const(_) => {
						let e = cre.get(args[0]);
						let tmp = Place::from_local(bld.new_temp(e.ety, e.pos));
						bld.push_assign(tmp.clone(), Rvalue::Use(at), e.pos);
						tmp
					}
				};
				(at.project(Projection::Deref), vals)
			} else {
				let place = base_place(bld, args[0]);
				(place, lower_operands(bld, &args[1..]))
			};
			let rvalue = Rvalue::Atomic {
				op: ops::atomic(op),
				order: ops::ordering(order),
				fail_order: ops::ordering(fail_order),
				place,
				args,
			};
			in_temp(bld, ty, rvalue, span)
		}

		ExprKind::GpuBuiltin(b) => operation(bld, Op::Builtin(ops::builtin(b)), None, ty, span),
		ExprKind::GpuBarrier(b) => operation(bld, Op::Barrier(ops::barrier(b)), None, ty, span),
		ExprKind::AtomicFence(order) => operation(bld, Op::Fence(ops::ordering(order)), None, ty, span),
		ExprKind::Syscall { args } => operation(bld, Op::Syscall, Some(args), ty, span),
		ExprKind::VecMath { op, args } => match ops::math(op) {
			Some(op) => operation(bld, Op::Math(op), Some(args), ty, span),
			None => {
				let args: Vec<ExprId> = cre.extra_get(args).collect();
				let mut val = lower_expr(bld, args[0]);
				make_copy(bld, &mut val, cre.get(args[0]).ety);
				let items = vec![(val, span)];
				in_temp(bld, ty, Rvalue::Repeat { items }, span)
			}
		},
		ExprKind::Simd { op, vec_ty, args } => {
			let op = Op::Simd(ops::simd(op), bld.ty(vec_ty));
			operation(bld, op, Some(args), ty, span)
		}
		ExprKind::Subgroup { op, args } => {
			operation(bld, Op::Subgroup(ops::subgroup(op)), Some(args), ty, span)
		}
		ExprKind::Texture { op, args } => {
			operation(bld, Op::Texture(ops::texture(op)), Some(args), ty, span)
		}
	}
}

fn constant(bld: &mut MirBuilder, ty: hir::TypeId, val: Const) -> Operand {
	let ty = bld.ty(ty);
	Operand::Const(Constant { ty, val })
}

/// Where the branches of an expression of type `ty` leave its value, if it has one.
fn result_place(
	bld: &mut MirBuilder,
	ty: hir::TypeId,
	span: qwc_diagnostic::Span,
) -> Option<Place> {
	(!bld.is_nothing(ty)).then(|| Place::from_local(bld.new_temp(ty, span)))
}

fn finish_call(
	bld: &mut MirBuilder,
	callee: Callee,
	args: Vec<Operand>,
	ret_lifetime: Lifetime,
	ty: hir::TypeId,
	span: qwc_diagnostic::Span,
) -> Operand {
	let dest = result_place(bld, ty, span);
	let target = (!bld.is_never(ty)).then(|| bld.new_block(span));
	let kind = TerminatorKind::Call {
		callee,
		args,
		dest: dest.clone(),
		target,
		ret_lifetime,
	};
	bld.terminate(kind, span);
	if let Some(bb) = target {
		bld.switch_to(bb);
	}
	dest.map_or(Operand::UNIT, Operand::Move)
}

fn unary(
	bld: &mut MirBuilder,
	op: UnaryOp,
	val: ExprId,
	ty: hir::TypeId,
	span: qwc_diagnostic::Span,
) -> Operand {
	let val = lower_expr(bld, val);
	if let Operand::Const(Constant { ty: of, val: known }) = &val {
		let negated = match (op, known) {
			(UnaryOp::IntNeg, &Const::Int { bits, val }) => Some(Const::Int {
				bits,
				val: val.wrapping_neg() & (u128::MAX >> (128 - bits as u32)),
			}),
			(UnaryOp::Float(FloatUnaryOp::Neg), Const::Float(val)) => match *bld.g.conv.types.kind(*of) {
				mir::TypeKind::Float(bits) => Some(Const::Float(val ^ (1 << (bits - 1)))),
				_ => None,
			},
			_ => None,
		};
		if let Some(val) = negated {
			return Operand::Const(Constant { ty: *of, val });
		}
	}
	in_temp(bld, ty, Rvalue::Unary { op, val }, span)
}

fn cast(
	bld: &mut MirBuilder,
	op: CastOp,
	val: ExprId,
	ty: hir::TypeId,
	span: qwc_diagnostic::Span,
) -> Operand {
	let val = lower_expr(bld, val);
	in_temp(bld, ty, Rvalue::Cast { op, val }, span)
}

fn binary(
	bld: &mut MirBuilder,
	op: BinaryOp,
	lhs: ExprId,
	rhs: ExprId,
	ty: hir::TypeId,
	span: qwc_diagnostic::Span,
) -> Operand {
	let a = lower_expr(bld, lhs);
	let lhs = read_before(bld, a, lhs, &[rhs]);
	let rhs = lower_expr(bld, rhs);
	in_temp(bld, ty, Rvalue::Binary { op, lhs, rhs }, span)
}

fn operation(
	bld: &mut MirBuilder,
	op: Op,
	args: Option<hir::ExprRng>,
	ty: hir::TypeId,
	span: qwc_diagnostic::Span,
) -> Operand {
	let args: Vec<ExprId> = args.map_or(vec![], |args| bld.cre.extra_get(args).collect());
	let args = lower_operands(bld, &args);
	in_temp(bld, ty, Rvalue::Op { op, args }, span)
}
