// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast as ast;
use qwc_diagnostic::{Label, Message, Status, Summary, msg::*, send_err};
use qwc_hir::{self as hir, PushOkApi, TypeKind};
use rustc_hash::FxHashSet;

use super::{combinated_p, helper, variant_p};
use crate::{Bounds, Ctx, Specialization};


/// Declared structs, tuples and variants. Their parts may refer to the type itself, so the type
/// is there before its parts are.
pub struct NominalLow;

impl NominalLow {
	pub fn low(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: ast::TypeId,
		path: ast::DefPathId,
	) -> Status<hir::TypeId> {
		let path = helper::low_defpath(ctx, path);
		let attr = helper::read_attrs(ctx, sum, ctx.src.get_attached(id))?;
		let it = ctx.src.get(id);

		let empty = hir::Rng::empty(ctx.cre.cid());
		let ty = hir::Type {
			kind: match it.kind {
				ast::TypeKind::Struct { .. } => TypeKind::ItemStruct {
					fields: empty,
					path,
				},
				ast::TypeKind::Variant { .. } => TypeKind::ItemVariant { cases: empty, path },
				_ => TypeKind::ItemTuple {
					fields: hir::Rng::empty(ctx.cre.cid()),
					path,
				},
			},
			layout: hir::Layout::STATIC,
			attr,
		}
		.push(ctx.cre);
		ctx.cre.set_pos(ty.to_any(), it.pos);

		ctx.cmap.open_types.insert(id, ty);
		let kind = Self::parts(ctx, sum, id, path);
		ctx.cmap.open_types.remove(&id);
		ctx.cre.get_mut(ty).kind = match kind {
			Status::Success(kind) => kind,
			Status::Fail => TypeKind::Error,
		};

		if kind.is_success() && Self::holds_itself(ctx, ty) {
			ctx.cre.get_mut(ty).kind = TypeKind::Error;
			send_err!(
				sum,
				Message::error(
					INVALID_VALUE.args(&["cyclic type definition"]),
					Label::new_pos(it.pos)
				)
			);
		}
		Specialization::fill_open(ctx, sum, ty);
		kind?;

		if let ast::TypeKind::Struct { vars, .. } = it.kind {
			crate::item_p::shader_p::ShaderIo::fields(ctx, sum, vars, ty)?;
		}
		Status::Success(ty)
	}

	fn parts(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: ast::TypeId,
		path: hir::DefPathId,
	) -> Status<TypeKind> {
		Status::Success(match ctx.src.get(id).kind {
			ast::TypeKind::Struct { vars, .. } => TypeKind::ItemStruct {
				fields: combinated_p::low_struct(ctx, sum, vars)?,
				path,
			},
			ast::TypeKind::Tuple { vars, .. } => TypeKind::ItemTuple {
				fields: combinated_p::low_tuple(ctx, sum, vars)?,
				path,
			},
			ast::TypeKind::Variant { fields, .. } => TypeKind::ItemVariant {
				cases: variant_p::low_variant(ctx, sum, fields)?,
				path,
			},
			_ => unreachable!(),
		})
	}

	/// Whether a value of `ty` would have another one in it, not only a reference to one.
	fn holds_itself(ctx: &Ctx, ty: hir::TypeId) -> bool {
		let mut seen = FxHashSet::default();
		let mut work = Bounds::parts(ctx, ty);
		while let Some(part) = work.pop() {
			if part == ty
				|| ctx
					.spec_of_type(part)
					.is_some_and(|spec| spec.origin == hir::SpecOrigin::Type(ty))
			{
				return true;
			}
			let by_address = matches!(
				ctx.get(part).kind,
				TypeKind::Ref { .. } | TypeKind::Ptr { .. } | TypeKind::Slice(_)
			);
			if !by_address && seen.insert(part) {
				work.extend(Bounds::parts(ctx, part));
			}
		}
		false
	}
}
