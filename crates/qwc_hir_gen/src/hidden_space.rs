// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_comptime::{Evaluator, GetConst};
use qwc_diagnostic::{
	Label, Message,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir::{self as hir, ExprCategory, PushOkApi, Span};
use qwc_target::{DialectOption, GpuAddrSpace};

use crate::{Ctx, Specialization};


/// A function signature being lowered whose unwritten address spaces become hidden parameters.
pub(crate) struct HiddenSig {
	generic: hir::ItemId,
	params: Vec<hir::ThingId>,
	inputs: Vec<hir::ExprId>,
	self_space: Option<hir::ExprId>,
	in_ret: bool,
	claimed: bool,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub(crate) enum SpaceKey {
	Const(u16),
	Hole(hir::ItemId, u32),
}

/// Address spaces left out of a function signature in a dialect that requires them.
///
/// Each one is a parameter of a hidden generic around the function; every call site fixes it
/// from its arguments and calls the instance for those spaces.
pub struct HiddenSpace;

impl HiddenSpace {
	pub fn begin(ctx: &mut Ctx, attr: hir::ItemAttr) {
		ctx.cmap.hidden_space = None;

		if !ctx
			.dialect
			.contains(DialectOption::SPECIFIED_ADDRESS_SPACES)
			|| attr.intersects(hir::ItemAttr::C | hir::ItemAttr::Entry)
			|| attr.is_shader()
		{
			return;
		}

		let generic = hir::Item {
			name: None,
			kind: hir::ItemKind::GenericNS {
				rng: hir::Rng::empty(ctx.cre.cid()),
				args: hir::Rng::empty(ctx.cre.cid()),
				reqs: hir::Rng::empty(ctx.cre.cid()),
			},
			path: ctx.path,
			vis: hir::ItemVis::Private,
			attr: hir::ItemAttr::empty(),
		}
		.push(ctx.cre);

		ctx.cmap.hidden_space = Some(HiddenSig {
			generic,
			params: vec![],
			inputs: vec![],
			self_space: None,
			in_ret: false,
			claimed: false,
		});
	}

	pub fn end(ctx: &mut Ctx) -> Option<HiddenSig> {
		ctx.cmap.hidden_space.take()
	}

	/// Makes `item` the only member of the hidden generic, if its signature left any space out.
	pub fn bind(ctx: &mut Ctx, sig: Option<HiddenSig>, item: hir::ItemId) {
		let Some(sig) = sig else {
			return;
		};
		if sig.params.is_empty() {
			return;
		}

		let rng = ctx.cre.extra(&[item]);
		let args = ctx.cre.extra(&sig.params);
		ctx.cre.get_mut(sig.generic).kind = hir::ItemKind::GenericNS {
			rng,
			args,
			reqs: hir::Rng::empty(ctx.cre.cid()),
		};
		ctx.cre.get_mut(item).attr |= hir::ItemAttr::Template;
	}

	/// The first function type lowered takes the open signature; a function type nested in it
	/// sets the signature aside until it is done, so its spaces must be written.
	pub fn claim(ctx: &mut Ctx) -> Option<HiddenSig> {
		let sig = ctx.cmap.hidden_space.as_mut()?;
		if sig.claimed {
			return ctx.cmap.hidden_space.take();
		}
		sig.claimed = true;
		None
	}

	pub fn resume(ctx: &mut Ctx, sig: Option<HiddenSig>) {
		if sig.is_some() {
			ctx.cmap.hidden_space = sig;
		}
	}

	pub fn enter_ret(ctx: &mut Ctx, self_kind: Option<hir::TypeId>) {
		let self_space = self_kind.and_then(|ty| match ctx.get(ty).kind {
			hir::TypeKind::Ref { addrspace, .. } => addrspace,
			_ => None,
		});

		if let Some(sig) = &mut ctx.cmap.hidden_space {
			sig.self_space = self_space;
			sig.in_ret = true;
		}
	}

	/// The space of a reference type written without one.
	pub fn hole(ctx: &mut Ctx, sum: &mut Summary, pos: Span) -> Status<Option<hir::ExprId>> {
		let Some(sig) = &ctx.cmap.hidden_space else {
			// Trait signatures leave the space to each impl.
			if !ctx.cmap.current_trait.is_empty() {
				return Success(None);
			}
			ret_err!(
				sum,
				Message::error(THE_ADDRESS_SPACE_MUST_BE_SPECIFIED, Label::new_pos(pos))
			);
		};
		let (generic, in_ret, idx) = (sig.generic, sig.in_ret, sig.params.len() as u32);

		if in_ret {
			if let Some(space) = sig.self_space {
				return Success(Some(space));
			}
			if let [space] = sig.inputs[..] {
				return Success(Some(space));
			}
			ret_err!(
				sum,
				Message::error(THE_ADDRESS_SPACE_MUST_BE_SPECIFIED, Label::new_pos(pos))
			);
		}

		let param = hir::Thing::NamedType(ctx.sin.sid_space(), ctx.prims.ty_u16).push(ctx.cre);
		if let Some(sig) = &mut ctx.cmap.hidden_space {
			sig.params.push(param);
		}

		Success(Some(Self::hole_expr(ctx, generic, idx)))
	}

	/// Records the space of a reference among the inputs, for the return type's elision.
	pub fn note(ctx: &mut Ctx, space: Option<hir::ExprId>) {
		if let Some(sig) = &mut ctx.cmap.hidden_space
			&& !sig.in_ret
			&& let Some(space) = space
		{
			sig.inputs.push(space);
		}
	}

	pub fn const_space(ctx: &mut Ctx, space: GpuAddrSpace) -> hir::ExprId {
		Self::canon(ctx, SpaceKey::Const(space.as_u16()))
	}

	fn hole_expr(ctx: &mut Ctx, generic: hir::ItemId, idx: u32) -> hir::ExprId {
		Self::canon(ctx, SpaceKey::Hole(generic, idx))
	}

	fn canon(ctx: &mut Ctx, key: SpaceKey) -> hir::ExprId {
		if let Some(&id) = ctx.cmap.space_exprs.get(&key) {
			return id;
		}

		let kind = match key {
			SpaceKey::Const(v) => hir::ExprKind::Const(hir::Const::U16(v)),
			SpaceKey::Hole(generic, idx) => hir::ExprKind::GenericExpr { generic, idx },
		};
		let id = hir::Expr {
			kind,
			category: ExprCategory::RValue,
			pos: Span::BUILTIN,
			ety: ctx.prims.ty_u16,
		}
		.push(ctx.cre);

		ctx.cmap.space_exprs.insert(key, id);
		id
	}

	fn key(ctx: &Ctx, sum: &mut Summary, id: hir::ExprId) -> Status<SpaceKey> {
		if let hir::ExprKind::GenericExpr { generic, idx } = ctx.get(id).kind {
			return Success(SpaceKey::Hole(generic, idx));
		}

		let value = Evaluator::new(ctx.cre, ctx.ideps)
			.eval(sum, id)?
			.get_u64(sum)?;
		Success(SpaceKey::Const(value as u16))
	}

	/// Whether two reference spaces are the same; a space a trait left open matches any.
	pub fn same(
		ctx: &Ctx,
		sum: &mut Summary,
		a: Option<hir::ExprId>,
		b: Option<hir::ExprId>,
	) -> Status<bool> {
		match (a, b) {
			(None, None) => Success(true),
			(Some(_), None) | (None, Some(_))
				if ctx
					.dialect
					.contains(DialectOption::SPECIFIED_ADDRESS_SPACES) =>
			{
				Success(true)
			}
			(Some(a), None) | (None, Some(a)) => Success(Self::key(ctx, sum, a)? == SpaceKey::Const(0)),
			(Some(a), Some(b)) => Success(Self::key(ctx, sum, a)? == Self::key(ctx, sum, b)?),
		}
	}

	/// The space of the memory a place lives in: locals and temporaries are `Function`, globals
	/// `Private` or `Workgroup`, and a path through a reference stays in that reference's space.
	pub fn of_place(ctx: &mut Ctx, id: hir::ExprId) -> Option<hir::ExprId> {
		match ctx.cre.get(id).kind {
			hir::ExprKind::GlobalRef(item) => {
				let space = if ctx.get(item).attr.contains(hir::ItemAttr::Workgroup) {
					GpuAddrSpace::Workgroup
				} else {
					GpuAddrSpace::Private
				};
				Some(Self::const_space(ctx, space))
			}
			hir::ExprKind::Deref(inner, _) => {
				let inner_ty = ctx.resolve_infer(ctx.cre.get(inner).ety);
				match ctx.get(inner_ty).kind {
					hir::TypeKind::Ref { addrspace, .. } | hir::TypeKind::Ptr { addrspace, .. } => addrspace,
					_ => None,
				}
			}
			// An index through a reference (`r[i]` with `r: &[T]`) is in the reference's space
			hir::ExprKind::Index { target, .. } => {
				let target_ty = ctx.resolve_infer(ctx.cre.get(target).ety);
				match ctx.get(target_ty).kind {
					hir::TypeKind::Ref { addrspace, .. } | hir::TypeKind::Ptr { addrspace, .. } => addrspace,
					_ => Self::of_place(ctx, target),
				}
			}
			hir::ExprKind::Field { target, .. } => Self::of_place(ctx, target),
			_ => Some(Self::const_space(ctx, GpuAddrSpace::Function)),
		}
	}

	/// The instance of a template callee for the spaces of the call's arguments.
	pub fn instantiate(
		ctx: &mut Ctx,
		sum: &mut Summary,
		callee: hir::ExprId,
		this: Option<hir::ExprId>,
		user_args: &[hir::ExprId],
		pos: Span,
	) -> Status<hir::ExprId> {
		let hir::ExprKind::GlobalRef(item) = ctx.cre.get(callee).kind else {
			return Success(callee);
		};
		if !ctx.get(item).attr.contains(hir::ItemAttr::Template) {
			return Success(callee);
		}
		let hir::ItemKind::Function { kind, .. } = ctx.get(item).kind else {
			return Success(callee);
		};
		let hir::TypeKind::Fun {
			self_kind, args, ..
		} = ctx.get(kind).kind
		else {
			return Success(callee);
		};

		let params: Vec<hir::TypeId> = {
			let krate = ctx.get_krate(kind.cid());
			krate
				.extra_get(args)
				.map(|id| {
					let hir::Thing::NamedType(_, ty) = *krate.get(id) else {
						unreachable!()
					};
					ty
				})
				.collect()
		};

		// The check of the arguments reports a wrong number of them.
		let expected = params.len() + usize::from(self_kind.is_some());
		if user_args.len() + usize::from(this.is_some()) != expected {
			return Success(callee);
		}

		let mut pairs = vec![];
		let mut rest = user_args;
		if let Some(self_kind) = self_kind {
			if let Some(this) = this {
				pairs.push((self_kind, this));
			} else if let Some((&first, tail)) = user_args.split_first() {
				pairs.push((self_kind, first));
				rest = tail;
			}
		}
		pairs.extend(params.iter().copied().zip(rest.iter().copied()));

		let Some(generic) = pairs
			.iter()
			.find_map(|&(ty, _)| Self::generic_in(ctx, ty, item))
		else {
			return Success(callee);
		};
		let hir::ItemKind::GenericNS { args: hidden, .. } = ctx.get(generic).kind else {
			unreachable!()
		};

		let mut binds = vec![None; hidden.count() as usize];
		for (i, &(param, arg)) in pairs.iter().enumerate() {
			let arg_ty = ctx.resolve_infer(ctx.cre.get(arg).ety);
			let auto_ref =
				i == 0 && this.is_some() && !matches!(ctx.get(arg_ty).kind, hir::TypeKind::Ref { .. });

			if auto_ref {
				if let hir::TypeKind::Ref {
					addrspace: Some(space),
					..
				} = ctx.get(param).kind
					&& let Some(idx) = Self::hole_idx(ctx, space, generic)
					&& binds[idx].is_none()
				{
					binds[idx] = Self::of_place(ctx, arg);
				}
			} else {
				Self::infer(ctx, sum, generic, param, arg_ty, &mut binds)?;
			}
		}

		let mut spec_args = Vec::with_capacity(binds.len());
		for bind in binds {
			let Some(space) = bind else {
				ret_err!(
					sum,
					Message::error(THE_ADDRESS_SPACE_MUST_BE_SPECIFIED, Label::new_pos(pos))
				);
			};
			spec_args.push(space.to_any());
		}

		Success(Specialization::spec_expr(
			ctx, sum, generic, &spec_args, callee,
		))
	}

	/// A reference to `expr`, in the space of the place it names.
	pub fn ref_ty(ctx: &mut Ctx, expr: hir::ExprId, ty: hir::TypeId, ism: bool) -> hir::TypeId {
		let space = if ctx
			.dialect
			.contains(DialectOption::SPECIFIED_ADDRESS_SPACES)
		{
			Self::of_place(ctx, expr)
		} else {
			None
		};
		ctx.tin.ty_ref(ctx.cre, ty, ism, space)
	}

	/// An operator's method called with `args`, instantiated for their spaces.
	pub fn op_call(
		ctx: &mut Ctx,
		sum: &mut Summary,
		op_fun: hir::ExprId,
		op_ret: hir::TypeId,
		args: &[hir::ExprId],
		pos: Span,
	) -> Status<(hir::ExprId, hir::TypeId)> {
		let inst = Self::instantiate(ctx, sum, op_fun, None, args, pos)?;
		if inst == op_fun {
			return Success((op_fun, op_ret));
		}

		let hir::TypeKind::Fun { ret, .. } = ctx.get(ctx.cre.get(inst).ety).kind else {
			unreachable!()
		};
		Success((inst, ret))
	}

	fn infer(
		ctx: &mut Ctx,
		sum: &mut Summary,
		generic: hir::ItemId,
		param: hir::TypeId,
		arg: hir::TypeId,
		binds: &mut [Option<hir::ExprId>],
	) -> Status<()> {
		let arg = ctx.resolve_infer(arg);

		match (ctx.get(param).kind, ctx.get(arg).kind) {
			(
				hir::TypeKind::Ref {
					kind: pk,
					addrspace: ps,
					..
				},
				hir::TypeKind::Ref {
					kind: ak,
					addrspace: space,
					..
				},
			)
			| (
				hir::TypeKind::Ptr {
					kind: pk,
					addrspace: ps,
					..
				},
				hir::TypeKind::Ptr {
					kind: ak,
					addrspace: space,
					..
				},
			) => {
				if let Some(ps) = ps
					&& let Some(idx) = Self::hole_idx(ctx, ps, generic)
					&& binds[idx].is_none()
					&& let Some(space) = space
				{
					let key = Self::key(ctx, sum, space)?;
					binds[idx] = Some(Self::canon(ctx, key));
				}
				Self::infer(ctx, sum, generic, pk, ak, binds)
			}

			(hir::TypeKind::Slice(p), hir::TypeKind::Slice(a)) => {
				Self::infer(ctx, sum, generic, p, a, binds)
			}

			_ => {
				// Two instances of one template: their arguments
				if let (Some(ps), Some(as_)) = (ctx.spec_of_type(param), ctx.spec_of_type(arg))
					&& ps.origin == as_.origin
				{
					for (p, a) in ps.args.into_iter().zip(as_.args) {
						if p.kind() == hir::NodeKind::Type && a.kind() == hir::NodeKind::Type {
							let (p, a) = (hir::TypeId::from_any(p), hir::TypeId::from_any(a));
							Self::infer(ctx, sum, generic, p, a, binds)?;
						}
					}
				}
				Success(())
			}
		}
	}

	fn hole_idx(ctx: &Ctx, space: hir::ExprId, generic: hir::ItemId) -> Option<usize> {
		match ctx.get(space).kind {
			hir::ExprKind::GenericExpr { generic: g, idx } if g == generic => Some(idx as usize),
			_ => None,
		}
	}

	/// The hidden generic whose spaces the signature of the template function `item` leaves
	/// open; an instance of a generic function keeps those of its template.
	pub(crate) fn hidden_of(ctx: &Ctx, item: hir::ItemId) -> Option<hir::ItemId> {
		let it = ctx.get(item);
		if !it.attr.contains(hir::ItemAttr::Template) {
			return None;
		}
		let hir::ItemKind::Function { kind, .. } = it.kind else {
			return None;
		};
		let hir::TypeKind::Fun {
			self_kind,
			args,
			ret,
			..
		} = ctx.get(kind).kind
		else {
			return None;
		};
		let params = ctx.extra_get(args).map(|id| match *ctx.get(id) {
			hir::Thing::NamedType(_, ty) => ty,
			_ => unreachable!(),
		});
		self_kind
			.into_iter()
			.chain(params)
			.chain([ret])
			.find_map(|ty| Self::space_generic(ctx, ty))
	}

	fn space_generic(ctx: &Ctx, ty: hir::TypeId) -> Option<hir::ItemId> {
		match ctx.get(ty).kind {
			hir::TypeKind::Ref {
				kind, addrspace, ..
			}
			| hir::TypeKind::Ptr {
				kind, addrspace, ..
			} => addrspace
				.and_then(|space| match ctx.get(space).kind {
					hir::ExprKind::GenericExpr { generic, .. } => Some(generic),
					_ => None,
				})
				.or_else(|| Self::space_generic(ctx, kind)),
			hir::TypeKind::Slice(kind) => Self::space_generic(ctx, kind),
			_ => None,
		}
	}

	fn generic_in(ctx: &Ctx, ty: hir::TypeId, item: hir::ItemId) -> Option<hir::ItemId> {
		match ctx.get(ty).kind {
			hir::TypeKind::Ref {
				kind, addrspace, ..
			}
			| hir::TypeKind::Ptr {
				kind, addrspace, ..
			} => {
				if let Some(space) = addrspace
					&& let hir::ExprKind::GenericExpr { generic, .. } = ctx.get(space).kind
					&& let hir::ItemKind::GenericNS { rng, .. } = ctx.get(generic).kind
					&& (ctx.extra_get(rng).any(|id| id == item)
						|| Self::hidden_of(ctx, item) == Some(generic))
				{
					return Some(generic);
				}
				Self::generic_in(ctx, kind, item)
			}
			hir::TypeKind::Slice(kind) => Self::generic_in(ctx, kind, item),
			_ => ctx.spec_of_type(ty)?.args.into_iter().find_map(|arg| {
				(arg.kind() == hir::NodeKind::Type)
					.then(|| Self::generic_in(ctx, hir::TypeId::from_any(arg), item))
					.flatten()
			}),
		}
	}
}
