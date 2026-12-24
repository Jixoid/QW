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
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir::{self as hir, PushOkApi};
use qwc_ast::{self as ast, Ident};

use super::variant_p::VariantLow;
use crate::{ClosureLow, GenericImpl, Ctx, ExprLow, FunCtx, Specialization, Want, expr_p::Coerce};


/// The arguments of a call, positional first, then `name: value`.
pub struct NamedArgs {
	args: Vec<(Option<Ident>, hir::ExprId)>,
}

impl NamedArgs {
	/// The arguments given to `callee`; its closures come after the others, which may tell what they
	/// are called with.
	pub fn low(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		callee: hir::ExprId,
		args: ast::ExprRng,
		want: Option<hir::TypeId>,
	) -> Status<Self> {
		let mut out: Vec<(Option<Ident>, hir::ExprId)> = Vec::with_capacity(args.count() as usize);
		let (generic, target) = match ctx.cre.get(callee).kind {
			hir::ExprKind::GenericRaw { generic, kind } => (Some(generic), kind),
			_ => (None, callee),
		};
		let fn_ty = Self::fn_ty(ctx, target);
		let takes_self = Self::takes_self(ctx, target);
		let params = Self::params(ctx, fn_ty).map_or(vec![], |(params, _)| params);
		// What is expected of the call can fix the type arguments before the values are read.
		let toward = generic.zip(want).and_then(|(of, want)| {
			let ret = ctx.sign_of(fn_ty)?.1;
			Specialization::args_toward(ctx, sum, of, ret, want)
		});
		let receiver = Self::receiver(ctx, target);
		let mut closures = vec![];
		for id in ctx.src.extra_get(args) {
			let it = ctx.src.get(id);
			let (name, value) = match it.kind {
				ast::ExprKind::NamedArg { name, value } => (Some(name), value),
				_ => (None, id),
			};
			if name.is_none() && out.iter().any(|(name, _)| name.is_some()) {
				ret_err!(
					sum,
					Message::error(POSITIONAL_ARGUMENT_AFTER_NAMED, Label::new_pos(it.pos))
				);
			}
			if ClosureLow::params(ctx, value).is_some() {
				closures.push((out.len(), value));
				out.push((name, callee));
				continue;
			}
			let param = match name {
				Some(name) => params.iter().find(|(param, _)| *param == name.sid()),
				None => (out.len().checked_sub(takes_self as usize)).and_then(|at| params.get(at)),
			};
			let want = param.map(|&(_, ty)| ty);
			let want = match (generic, &toward) {
				(Some(of), Some(args)) => want.map(|ty| Specialization::spec_type(ctx, sum, of, args, ty)),
				(Some(of), None) => want.filter(|&ty| !GenericImpl::names(ctx, ty, of)),
				(None, _) => want,
			};
			out.push((name, ExprLow::low_as(ctx, fctx, sum, value, want)?));
		}

		let mut this = Self { args: out };
		for (nth, &(at, id)) in closures.iter().enumerate() {
			let param = this.slots(ctx, fn_ty)[at];
			let param = param.map(|ty| VariantLow::option_inner(ctx, ty).unwrap_or(ty));
			let want = match (generic, param) {
				(Some(generic), Some(param)) => {
					let known: Vec<_> = this
						.slots(ctx, fn_ty)
						.into_iter()
						.enumerate()
						.filter(|(at, _)| closures[nth..].iter().all(|(late, _)| late != at))
						.filter_map(|(at, ty)| Some((this.value_param(ctx, at, ty?), this.args[at].1)))
						.chain(receiver)
						.collect();
					let count = ClosureLow::params(ctx, id).unwrap_or(0);
					Want::of_param(ctx, generic, param, &known, count)
				}
				(None, Some(param)) => Want::of_fun(ctx, param),
				_ => None,
			};
			this.args[at].1 = ClosureLow::low(ctx, fctx, sum, id, want)?;
		}

		Success(this)
	}

	/// The type that a method is written for, with the value it is called on.
	pub fn receiver(ctx: &mut Ctx, callee: hir::ExprId) -> Option<(hir::TypeId, hir::ExprId)> {
		let hir::ExprKind::BoundSelfMethod { callee, this } = ctx.cre.get(callee).kind else {
			return None;
		};
		let target = |ctx: &Ctx, ty: hir::TypeId| match ctx.get(ty).kind {
			hir::TypeKind::Ref { kind, .. } => kind,
			_ => ty,
		};
		let hir::TypeKind::Fun {
			self_kind: Some(pat),
			..
		} = ctx.get(ctx.cre.get(callee).ety).kind
		else {
			return None;
		};
		let this = *ctx.cre.get(this);
		let pat = target(ctx, pat);
		let mut ety = target(ctx, this.ety);
		// An array has the methods of its slice.
		if let (hir::TypeKind::Slice(_), hir::TypeKind::Array(elem, _)) =
			(ctx.get(pat).kind, ctx.get(ety).kind)
		{
			ety = ctx.tin.ty_slice(ctx.cre, elem);
		}
		let value = hir::Expr { ety, ..this };
		Some((pat, value.push(ctx.cre)))
	}

	/// The function type `callee` is called with.
	pub fn fn_ty(ctx: &mut Ctx, callee: hir::ExprId) -> hir::TypeId {
		let it = ctx.cre.get(callee);
		match it.kind {
			hir::ExprKind::BoundSelfMethod { callee, .. } => ctx.cre.get(callee).ety,
			hir::ExprKind::BoundIfaceMethod { fn_ty, .. } => fn_ty,
			hir::ExprKind::VariantCtor { case } => VariantLow::ctor_ty(ctx, it.ety, case),
			_ => it.ety,
		}
	}

	/// Whether the first argument of `callee` is its receiver, as in `T::method(x)`.
	fn takes_self(ctx: &Ctx, callee: hir::ExprId) -> bool {
		let it = ctx.cre.get(callee);
		!matches!(
			it.kind,
			hir::ExprKind::BoundSelfMethod { .. } | hir::ExprKind::BoundIfaceMethod { .. }
		) && matches!(
			ctx.get(it.ety).kind,
			hir::TypeKind::Fun {
				self_kind: Some(_),
				..
			}
		)
	}

	pub fn positional(args: Vec<hir::ExprId>) -> Self {
		Self {
			args: args.into_iter().map(|id| (None, id)).collect(),
		}
	}

	pub fn exprs(&self) -> impl Iterator<Item = hir::ExprId> + '_ {
		self.args.iter().map(|&(_, id)| id)
	}

	/// Each argument with the type of its parameter in `fn_ty`; the value of a `?T` parameter with
	/// `T`.
	pub fn pairs(&self, ctx: &Ctx, fn_ty: hir::TypeId) -> Vec<(hir::TypeId, hir::ExprId)> {
		self
			.slots(ctx, fn_ty)
			.into_iter()
			.enumerate()
			.filter_map(|(at, ty)| Some((self.value_param(ctx, at, ty?), self.args[at].1)))
			.collect()
	}

	/// The type of the parameter in `fn_ty` that each argument is for.
	fn slots(&self, ctx: &Ctx, fn_ty: hir::TypeId) -> Vec<Option<hir::TypeId>> {
		let params = Self::params(ctx, fn_ty).map_or(vec![], |(params, _)| params);
		let slot = |(at, (name, _)): (usize, &(Option<Ident>, hir::ExprId))| match name {
			None => params.get(at).map(|&(_, ty)| ty),
			Some(name) => params
				.iter()
				.find(|(param, _)| *param == name.sid())
				.map(|&(_, ty)| ty),
		};
		self.args.iter().enumerate().map(slot).collect()
	}

	/// What the argument `at` is a value of, given for a parameter of the type `ty`.
	fn value_param(&self, ctx: &Ctx, at: usize, ty: hir::TypeId) -> hir::TypeId {
		let (name, id) = self.args[at];
		if name.is_none() || VariantLow::option_inner(ctx, ctx.cre.get(id).ety).is_some() {
			return ty;
		}
		VariantLow::option_inner(ctx, ty).unwrap_or(ty)
	}

	/// The arguments in the order of `fn_ty`'s parameters: a missing `?T` parameter gets `()`, and
	/// a value given to one is wrapped as present.
	pub fn order(
		self,
		ctx: &mut Ctx,
		sum: &mut Summary,
		fn_ty: hir::TypeId,
		pos: Span,
	) -> Status<Vec<hir::ExprId>> {
		let has_named = self.args.iter().any(|(name, _)| name.is_some());
		let Some((params, named)) = Self::params(ctx, fn_ty) else {
			if let Some(&(Some(name), _)) = self.args.iter().find(|(name, _)| name.is_some()) {
				ret_err!(
					sum,
					Message::error(
						NO_NAMED_PARAMETER_X.args(&[name.str(ctx.far)]),
						Label::new_pos(name)
					)
				);
			}
			return Success(self.exprs().collect());
		};
		let positional = params.len() - named;

		let mut ordered: Vec<hir::ExprId> = self
			.args
			.iter()
			.filter(|(name, _)| name.is_none())
			.map(|&(_, id)| id)
			.collect();
		if ordered.len() > positional && ordered.len() <= params.len() {
			let pname = ctx.sin.str(params[positional].0);
			ret_err!(
				sum,
				Message::error(
					PARAMETER_X_MUST_BE_GIVEN_BY_NAME.args(&[pname, pname]),
					Label::new_pos(ctx.cre.get(ordered[positional]).pos)
				)
			);
		}
		if named == 0 && !has_named {
			return Success(ordered);
		}

		let given: Vec<(Ident, hir::ExprId)> = self
			.args
			.iter()
			.filter_map(|&(name, id)| name.map(|name| (name, id)))
			.collect();
		for (i, &(name, _)) in given.iter().enumerate() {
			let sid = name.sid();
			if given[..i].iter().any(|(prev, _)| prev.sid() == sid) {
				ret_err!(
					sum,
					Message::error(
						NAMED_ARGUMENT_X_GIVEN_TWICE.args(&[name.str(ctx.far)]),
						Label::new_pos(name)
					)
				);
			}
			ctx.note_param(name, fn_ty);
			if !params[positional..].iter().any(|&(p, _)| p == sid) {
				ret_err!(
					sum,
					Message::error(
						NO_NAMED_PARAMETER_X.args(&[name.str(ctx.far)]),
						Label::new_pos(name)
					)
				);
			}
		}

		for &(pname, pty) in &params[positional..] {
			let arg = match given.iter().find(|(name, _)| name.sid() == pname) {
				Some(&(_, id)) => Self::wrap(ctx, sum, pty, id)?,
				None if VariantLow::option_inner(ctx, pty).is_some() => VariantLow::none(ctx, pty, pos),
				None => ret_err!(
					sum,
					Message::error(
						MISSING_NAMED_ARGUMENT_X.args(&[ctx.sin.str(pname)]),
						Label::new_pos(pos)
					)
				),
			};
			ordered.push(arg);
		}

		Success(ordered)
	}

	fn params(
		ctx: &Ctx,
		fn_ty: hir::TypeId,
	) -> Option<(Vec<(qwc_string_interner::Sid, hir::TypeId)>, usize)> {
		match ctx.get(fn_ty).kind {
			hir::TypeKind::Fun { args, named, .. } => {
				let krate = ctx.get_krate(fn_ty.cid());
				let params = krate
					.extra_get(args)
					.map(|id| match *krate.get(id) {
						hir::Thing::NamedType(name, ty) => (name, ty),
						_ => unreachable!(),
					})
					.collect();
				Some((params, named as usize))
			}
			hir::TypeKind::GenericRaw { kind, .. } => Self::params(ctx, kind),
			_ => None,
		}
	}

	/// A value for a `?T` parameter is wrapped as present unless it already is optional.
	fn wrap(
		ctx: &mut Ctx,
		sum: &mut Summary,
		pty: hir::TypeId,
		mut arg: hir::ExprId,
	) -> Status<hir::ExprId> {
		let Some(inner) = VariantLow::option_inner(ctx, pty) else {
			return Success(arg);
		};
		let (arg_ty, arg_pos) = (ctx.cre.get(arg).ety, ctx.cre.get(arg).pos);
		if VariantLow::option_inner(ctx, arg_ty).is_some() {
			return Success(arg);
		}

		let ety = if matches!(ctx.get(inner).kind, hir::TypeKind::GenericType { .. }) {
			crate::LangVariant::option(ctx, sum, arg_ty, arg_pos)?
		} else {
			arg = Coerce::to(ctx, sum, inner, arg, arg_pos)?;
			pty
		};

		Success(VariantLow::some(ctx, ety, arg))
	}
}
