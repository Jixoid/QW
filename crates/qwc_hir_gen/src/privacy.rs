// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast as ast;
use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir as hir;

use crate::Ctx;


/// Where the fields and methods that are not `pub` can be used. Items are looked up by name, so
/// the resolver answers for them.
pub struct Privacy;

impl Privacy {
	pub fn note(ctx: &mut Ctx, id: hir::AnyId, vis: ast::Visibility) {
		if vis != ast::Visibility::Public {
			ctx.cre.hide(id);
		}
		if let Some(module) = ctx.lscp.limit(vis) {
			ctx.cmap.seen_in.insert(id, module);
		}
	}

	fn sees(ctx: &Ctx, id: hir::AnyId) -> bool {
		if id.cid() != ctx.cre.cid() {
			return !ctx.ideps.get(id.cid()).is_hidden(id);
		}
		let module = ctx.cmap.seen_in.get(&id);
		module.is_none_or(|&module| ctx.scp.is_within(ctx.lscp, module))
	}

	pub fn sees_field(ctx: &Ctx, ty: hir::TypeId, idx: u32) -> bool {
		// The fields of an instance are as visible as those of its template.
		let ty = match ctx.spec_of_type(ty).map(|spec| spec.origin) {
			Some(hir::SpecOrigin::Type(template)) => template,
			_ => ty,
		};
		let (hir::TypeKind::ItemStruct { fields, .. } | hir::TypeKind::Struct(fields)) =
			ctx.get(ty).kind
		else {
			return true;
		};
		let field = ctx.extra_get(fields).nth(idx as usize);
		field.is_none_or(|id| Self::sees(ctx, id.to_any()))
	}

	pub fn check_method(ctx: &Ctx, sum: &mut Summary, callee: hir::ExprId, pos: Span) -> Status<()> {
		let hir::ExprKind::GlobalRef(mut item) = ctx.cre.get(callee).kind else {
			return Success(());
		};
		while let Some(spec) = ctx.spec_of_path(ctx.get(item).path)
			&& let hir::SpecOrigin::Item(template) = spec.origin
			&& template != item
		{
			item = template;
		}
		if Self::sees(ctx, item.to_any()) {
			return Success(());
		}
		let name = ctx.get(item).name.map_or("", |name| ctx.sin.str(name));
		Self::refuse(sum, name, pos)
	}

	pub fn refuse<T>(sum: &mut Summary, name: &str, pos: Span) -> Status<T> {
		ret_err!(
			sum,
			Message::error(X_IS_PRIVATE.args(&[name]), Label::new_pos(pos))
		)
	}
}
