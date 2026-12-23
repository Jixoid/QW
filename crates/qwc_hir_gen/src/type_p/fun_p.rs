// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_hir::{self as hir, PushOkApi, TypeAttr};
use qwc_diagnostic::{Label, Message, Status, StatusApi, Summary, msg::*, ret_err};
use qwc_ast as ast;

use crate::{Ctx, HiddenSpace, TypeLow};


// Function
pub fn low_fun(
	ctx: &mut Ctx,
	sum: &mut Summary,
	self_kind: Option<ast::TypeId>,
	rng: ast::ThingRng,
	ret: Option<ast::TypeId>,
	named: u16,
) -> Status<hir::TypeId> {
	let outer = HiddenSpace::claim(ctx);

	let args = {
		let mut ctn = vec![];

		for id in ctx.src.extra_get(rng) {
			let ast::ThingKind::NamedType(name, kind) = ctx.src.get(id).kind else {
				panic!()
			};

			let resource = ctx
				.src
				.get_attached(id)
				.is_some_and(|attrs: &Vec<ast::Attribute>| {
					attrs.iter().any(|a| ctx.sin.str(a.ident.sid()) == "group")
				});
			ctx.cmap.resource_param = resource;
			let ty = TypeLow::low(ctx, sum, kind);
			ctx.cmap.resource_param = false;
			let id = hir::Thing::NamedType(name.sid(), ty?).push(ctx.cre);
			ctx.cre.set_pos(id.to_any(), name.into());

			ctn.push(id);
		}

		ctx.cre.extra(&ctn)
	};

	if let Some(self_kind) = self_kind
		&& ctx.cmap.self_ty.last().is_none()
	{
		let self_kind = ctx.src.get(self_kind);

		ret_err!(
			sum,
			Message::error(
				SELF_PARAMETER_IS_ONLY_ALLOWED_IN_ASSOCIATED_FUN,
				Label::new_pos(self_kind.pos)
			)
		);
	}

	let self_kind = match (self_kind, ctx.cmap.receivers.last()) {
		(Some(id), Some(&Some(recv))) => {
			if !matches!(ctx.src.get(id).kind, ast::TypeKind::SelfT) {
				let pos = ctx.src.get(id).pos;
				ret_err!(
					sum,
					Message::error(OPEN_RECEIVER_IS_WRITTEN_SELF, Label::new_pos(pos))
				);
			}
			Some(recv)
		}
		(self_kind, _) => self_kind.map(|id| TypeLow::low(ctx, sum, id)).transpose()?,
	};

	// Push `(param_name, param_ty)` so return-type `@param` / `@(a, b)` lifetimes resolve and
	// verify that each named parameter actually carries a reference.
	let mut param_names = Vec::new();
	if let Some(st) = self_kind {
		param_names.push((ctx.sin.sid_self(), st, None));
	}
	for tid in ctx.cre.extra_get(args) {
		if let hir::Thing::NamedType(name, ty) = *ctx.cre.get(tid) {
			param_names.push((name, ty, ctx.cre.pos(tid.to_any())));
		}
	}
	ctx.cmap.fn_ret_params.push(param_names);

	HiddenSpace::enter_ret(ctx, self_kind);
	let ret_res = match ret {
		None => Status::Success(ctx.prims.ty_unit),
		Some(kind) => TypeLow::low(ctx, sum, kind),
	};
	ctx.cmap.fn_ret_params.pop();
	let ret = ret_res?;

	HiddenSpace::resume(ctx, outer);


	// Post
	hir::Type {
		kind: hir::TypeKind::Fun {
			self_kind,
			args,
			ret,
			named,
		},
		layout: hir::Layout::STATIC,
		attr: TypeAttr::empty(),
	}
	.push_ok(ctx.cre)
}
