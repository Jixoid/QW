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
use qwc_hir::{self as hir};
use qwc_ast::{self as ast, Ident};

use super::variant_p::VariantLow;
use crate::{Ctx, ExprLow, FunCtx, expr_p::Coerce};


/// The arguments of a call, positional first, then `name: value`.
pub struct NamedArgs {
	args: Vec<(Option<Ident>, hir::ExprId)>,
}

impl NamedArgs {
	pub fn low(ctx: &mut Ctx, fctx: &FunCtx, sum: &mut Summary, args: ast::ExprRng) -> Status<Self> {
		let mut out: Vec<(Option<Ident>, hir::ExprId)> = Vec::with_capacity(args.count() as usize);
		for id in ctx.src.extra_get(args) {
			let it = ctx.src.get(id);
			let arg = match it.kind {
				ast::ExprKind::NamedArg { name, value } => {
					(Some(name), ExprLow::low(ctx, fctx, sum, value)?)
				}
				_ => {
					if out.iter().any(|(name, _)| name.is_some()) {
						ret_err!(
							sum,
							Message::error(POSITIONAL_ARGUMENT_AFTER_NAMED, Label::new_pos(it.pos))
						);
					}
					(None, ExprLow::low(ctx, fctx, sum, id)?)
				}
			};
			out.push(arg);
		}

		Success(Self { args: out })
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
		let Some((params, _)) = Self::params(ctx, fn_ty) else {
			return vec![];
		};
		let param = |(at, &(name, id)): (usize, &(Option<Ident>, hir::ExprId))| {
			let Some(name) = name else {
				return Some((params.get(at)?.1, id));
			};
			let &(_, ty) = params.iter().find(|(p, _)| *p == name.sid())?;
			let optional = VariantLow::option_inner(ctx, ctx.cre.get(id).ety).is_some();
			let inner = VariantLow::option_inner(ctx, ty).filter(|_| !optional);
			Some((inner.unwrap_or(ty), id))
		};
		self.args.iter().enumerate().filter_map(param).collect()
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
