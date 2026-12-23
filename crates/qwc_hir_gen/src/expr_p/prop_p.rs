// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{
	Label, Message,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir::{self as hir, PushOkApi};
use qwc_ast::{self as ast, Ident, PropAccessor};

use super::named_p::NamedArgs;
use super::operator_p::call_with;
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
