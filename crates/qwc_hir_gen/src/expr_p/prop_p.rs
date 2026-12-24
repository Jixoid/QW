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
use qwc_ast::{self as ast, Ident, PropAccessor};

use super::named_p::NamedArgs;
use super::{operator_p::call_with, resolve_p};
use crate::{Ctx, ExprLow, FunCtx, Infer};


/// `x.:name` calls the getter, `x.:name = v` the setter.
pub struct PropLow;

impl PropLow {
	pub fn get(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		it: &ast::Expr,
		target: ast::ExprId,
		name: Ident,
	) -> Status<hir::ExprId> {
		let this = ExprLow::low(ctx, fctx, sum, target)?;
		err_bypass!(ctx, it.pos, this);

		let callee = Self::accessor(ctx, sum, this, name, PropAccessor::Get)?;
		call_with(ctx, sum, callee, NamedArgs::positional(vec![]), it.pos)
	}

	pub fn set(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		it: &ast::Expr,
		target: ast::ExprId,
		name: Ident,
		rhs: ast::ExprId,
	) -> Status<hir::ExprId> {
		let this = ExprLow::low(ctx, fctx, sum, target)?;
		let value = ExprLow::low(ctx, fctx, sum, rhs)?;
		err_bypass!(ctx, it.pos, this, value);

		let callee = Self::accessor(ctx, sum, this, name, PropAccessor::Set)?;
		call_with(ctx, sum, callee, NamedArgs::positional(vec![value]), it.pos)
	}

	/// The value of the constant `name` of `ty`, if it has one, or with `PropAccessor::Default` the
	/// one its field `name` has by default.
	pub fn constant(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ty: hir::TypeId,
		(acc, name): (PropAccessor, Ident),
		pos: Span,
	) -> Option<Status<hir::ExprId>> {
		let sid = acc.find(ctx.sin, name.sid())?;
		let name = name.with_sid(sid);
		let Success(callee) = resolve_p::low_callee(ctx, &mut Summary::new(), ty, name, pos) else {
			return None;
		};
		let none = NamedArgs::positional(vec![]);
		let hir::ExprKind::GenericRaw { generic, kind } = ctx.cre.get(callee).kind else {
			return Some(call_with(ctx, sum, callee, none, pos));
		};
		// The arguments of the type are left out: the use of the value fixes them.
		let call = call_with(ctx, sum, kind, none, pos);
		Some(call.map(|call| {
			let it = *ctx.cre.get(call);
			let kind = hir::ExprKind::GenericRaw {
				generic,
				kind: call,
			};
			ctx.cre.push(hir::Expr { kind, ..it })
		}))
	}

	/// Whether the declaration of the accessor `acc` of `name` has an error.
	pub fn is_broken(ctx: &Ctx, acc: PropAccessor, name: qwc_string_interner::Sid) -> bool {
		(acc.find(ctx.sin, name)).is_some_and(|sid| ctx.cmap.broken_members.contains(&sid))
	}

	/// Whether `id` is the value of a constant of a type.
	pub fn is_constant(ctx: &Ctx, id: hir::ExprId) -> bool {
		let hir::ExprKind::Call { callee, .. } = ctx.cre.get(id).kind else {
			return false;
		};
		let hir::ExprKind::GlobalRef(item) = ctx.cre.get(callee).kind else {
			return false;
		};
		ctx.get(item).attr.contains(hir::ItemAttr::Constant)
	}

	fn accessor(
		ctx: &mut Ctx,
		sum: &mut Summary,
		this: hir::ExprId,
		name: Ident,
		acc: PropAccessor,
	) -> Status<hir::ExprId> {
		if let Some(Success(callee)) = Self::lookup(ctx, this, name, acc) {
			ctx.note_callee(name, callee);
			return Success(callee);
		}

		let (other, missing) = match acc {
			PropAccessor::Get => (PropAccessor::Set, PROPERTY_X_HAS_NO_GETTER),
			PropAccessor::Set => (PropAccessor::Get, PROPERTY_X_HAS_NO_SETTER),
			_ => unreachable!("these belong to a type"),
		};
		let msg = match Self::lookup(ctx, this, name, other) {
			Some(Success(_)) => missing,
			_ => NO_PROPERTY_X,
		};
		ret_err!(
			sum,
			Message::error(msg.args(&[name.str(ctx.far)]), Label::new_pos(name))
		)
	}

	fn lookup(
		ctx: &mut Ctx,
		this: hir::ExprId,
		name: Ident,
		acc: PropAccessor,
	) -> Option<Status<hir::ExprId>> {
		let sid = acc.find(ctx.sin, name.sid())?;
		Some(Infer::lookup_method(ctx, &mut Summary::new(), this, sid))
	}
}
