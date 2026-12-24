// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use itertools::Itertools;
use qwc_ast as ast;
use qwc_hir::{self as hir, PushOkApi};
use qwc_diagnostic::{
	Applicability, Label, Message, Suggestion,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};

use crate::{Ctx, ExprLow, FunCtx, Specialization, TypeLow};


pub fn low_specialize(
	ctx: &mut Ctx,
	fctx: &FunCtx,
	sum: &mut Summary,
	it: &ast::Expr,
	callee: ast::ExprId,
	args: ast::AnyRng,
) -> Status<hir::ExprId> {
	let callee = ExprLow::low_allow_generic(ctx, fctx, sum, callee, None, true)?;

	enum KindTarget {
		Expr(hir::ExprId),
		Type(hir::TypeId),
	}

	let (generic, kind_target) = match ctx.cre.get(callee).kind {
		hir::ExprKind::GenericRaw { generic, kind } => (generic, KindTarget::Expr(kind)),
		hir::ExprKind::TypeOf { kind } => {
			let (generic, kind) = match ctx.get(kind).kind {
				hir::TypeKind::GenericRaw { generic, kind } => (generic, kind),
				_ => match TypeLow::generic_of_template(ctx, sum, kind)? {
					Some(generic) => (generic, kind),
					None => ret_err!(
						sum,
						Message::error(
							EXPECTED_BUT_FOUND.args(&["generic", "type"]),
							Label::new_pos(it.pos)
						)
					),
				},
			};
			(generic, KindTarget::Type(kind))
		}
		_ => {
			let callee_pos = ctx.cre.get(callee).pos;
			let callee_text = callee_pos.str(ctx.far);
			ret_err!(
				sum,
				Message::error(
					X_IS_NOT_GENERIC.args(&[callee_text]),
					Label::new_pos(it.pos)
				) + Suggestion::new(
					REMOVE_TYPE_ARGUMENTS_SAME_GENERIC,
					Applicability::MaybeIncorrect,
					callee_text.to_string(),
					Label::new_pos(it.pos)
				)
			)
		}
	};

	let received = ctx.src.extra_any_get(args).collect_vec();
	let receiver = match kind_target {
		KindTarget::Expr(target) => super::named_p::NamedArgs::receiver(ctx, target),
		KindTarget::Type(_) => None,
	};
	let args = match receiver {
		Some(receiver) => {
			Specialization::low_method_args(ctx, sum, fctx, generic, receiver, &received, it.pos)?
		}
		None => Specialization::low_args(ctx, sum, fctx, generic, &received, it.pos)?,
	};

	let spec = match kind_target {
		KindTarget::Expr(expr) => Specialization::spec_callee(ctx, sum, generic, &args, expr),
		KindTarget::Type(kind) => {
			let spec = if Specialization::is_identity(ctx, generic, &args) {
				kind
			} else {
				Specialization::spec_type(ctx, sum, generic, &args, kind)
			};
			TypeLow::check_elements(ctx, sum, spec, &args, it.pos)?;

			hir::Expr {
				kind: hir::ExprKind::TypeOf { kind: spec },
				category: hir::ExprCategory::RValue,
				pos: it.pos,
				ety: ctx.tin.ty_meta(ctx.cre, spec),
			}
			.push(ctx.cre)
		}
	};

	Success(spec)
}
