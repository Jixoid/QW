// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{FmtString, Summary, msg::*};
use qwc_hir as hir;

use crate::Ctx;


/// What the writer may have meant where a type does not fit.
pub struct TypeHint;

impl TypeHint {
	/// For a value of the type `is` where `want` is expected.
	pub fn mismatch(
		ctx: &Ctx,
		sum: &mut Summary,
		want: hir::TypeId,
		is: hir::TypeId,
	) -> Option<FmtString> {
		let (want, is) = (ctx.resolve_infer(want), ctx.resolve_infer(is));
		match (ctx.get(want).kind, ctx.get(is).kind) {
			(hir::TypeKind::Ref { kind, ism, .. }, _) if Self::alike(ctx, kind, is) => {
				let op = if ism { "&uniq" } else { "&" };
				Some(TAKE_A_REFERENCE.args(&[op, op]))
			}
			_ => Self::operand(ctx, sum, want, is),
		}
	}

	/// For an operator between the types `lhs` and `rhs`.
	pub fn operand(
		ctx: &Ctx,
		sum: &mut Summary,
		lhs: hir::TypeId,
		rhs: hir::TypeId,
	) -> Option<FmtString> {
		let (lhs, rhs) = (ctx.resolve_infer(lhs), ctx.resolve_infer(rhs));
		match (ctx.get(lhs).kind, ctx.get(rhs).kind) {
			(hir::TypeKind::Float(..), hir::TypeKind::InferInt(..))
			| (hir::TypeKind::InferInt(..), hir::TypeKind::Float(..)) => Some(WRITE_AS_A_FLOAT.into()),
			(hir::TypeKind::Ref { .. }, hir::TypeKind::Ref { .. }) => None,
			(_, hir::TypeKind::Ref { kind, .. }) if Self::alike(ctx, lhs, kind) => {
				Some(READ_THE_REFERENCE.into())
			}
			(hir::TypeKind::Ref { kind, .. }, _) if Self::alike(ctx, kind, rhs) => {
				Some(READ_THE_REFERENCE.into())
			}
			_ if lhs != rhs && Self::is_number(ctx, lhs) && Self::is_number(ctx, rhs) => {
				Some(NUMBERS_ARE_NOT_CONVERTED.args(&[&ctx.type_name(sum, lhs)]))
			}
			_ => None,
		}
	}

	/// Whether `a` and `b` are one type, or `b` is a literal of the class of `a`.
	fn alike(ctx: &Ctx, a: hir::TypeId, b: hir::TypeId) -> bool {
		a == b
			|| matches!(
				(ctx.get(a).kind, ctx.get(b).kind),
				(
					hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(..),
					hir::TypeKind::InferInt(..)
				) | (hir::TypeKind::Float(..), hir::TypeKind::InferFloat(..))
			)
	}

	fn is_number(ctx: &Ctx, ty: hir::TypeId) -> bool {
		matches!(
			ctx.get(ty).kind,
			hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(..) | hir::TypeKind::Float(..)
		)
	}
}
