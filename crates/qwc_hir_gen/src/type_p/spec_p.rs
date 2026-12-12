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
use qwc_hir as hir;
use qwc_diagnostic::{Label, Message, Status, Summary, msg::*, ret_err};

use crate::{Ctx, FunCtx, Specialization, TypeLow};


pub fn low_specialize(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Type,
	base: ast::TypeId,
	args: ast::AnyRng,
) -> Status<hir::TypeId> {
	let base = TypeLow::low_allow_generic(ctx, sum, base)?;

	let hir::TypeKind::GenericRaw { generic, kind } = ctx.get(base).kind else {
		ret_err!(
			sum,
			Message::error(
				TYPE_X_DOES_NOT_HAVE_A_GENERIC.args(&[&ctx.type_name(sum, base)]),
				Label::new_pos(it.pos)
			)
		)
	};

	let received = ctx.src.extra_any_get(args).collect_vec();
	let fctx = FunCtx::new_const(it.pos);
	let args = Specialization::low_args(ctx, sum, &fctx, generic, &received, it.pos)?;
	let spec = Specialization::spec_type(ctx, sum, generic, &args, kind);

	TypeLow::check_elements(ctx, sum, spec, &args, it.pos)?;
	Status::Success(spec)
}

impl TypeLow {
	/// The components of a vector or matrix are scalars.
	pub fn check_elements(
		ctx: &mut Ctx,
		sum: &mut Summary,
		spec: hir::TypeId,
		args: &[hir::AnyId],
		pos: hir::Span,
	) -> Status<()> {
		let Some(key) = ctx.lang_type_of(spec) else {
			return Status::Success(());
		};
		let Some(&elem) = args.first() else {
			return Status::Success(());
		};
		let elem = hir::TypeId::from_any(elem);
		if key.is_resource() {
			let format = ctx.lang_type_of(elem).is_some_and(|k| k.is_format())
				|| matches!(ctx.get(elem).kind, hir::TypeKind::GenericType { .. });
			if !format {
				ret_err!(
					sum,
					Message::error(
						X_NEEDS_A_TEXEL_FORMAT_FOUND_X.args(&[key.name(), &ctx.type_name(sum, elem)]),
						Label::new_pos(pos)
					)
				);
			}
			return Status::Success(());
		}
		if key.vec_len().is_none() && key.mat_len().is_none() {
			return Status::Success(());
		}
		let scalar = matches!(
			ctx.get(elem).kind,
			hir::TypeKind::Int(..)
				| hir::TypeKind::ArchInt(_)
				| hir::TypeKind::Float(_)
				| hir::TypeKind::Bool
				| hir::TypeKind::GenericType { .. }
		);
		if !scalar {
			ret_err!(
				sum,
				Message::error(
					X_NEEDS_A_SCALAR_ELEMENT_FOUND_X.args(&[key.name(), &ctx.type_name(sum, elem)]),
					Label::new_pos(pos)
				)
			);
		}
		Status::Success(())
	}
}
