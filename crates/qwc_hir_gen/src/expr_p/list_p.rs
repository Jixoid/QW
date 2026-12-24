// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_comptime::{Evaluator, GetConst};
use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir as hir;

use super::pattern_p::Step;
use crate::Ctx;


/// What a tuple or array pattern takes apart.
pub struct List {
	ty: hir::TypeId,
	parts: Parts,
}

enum Parts {
	Fields(Vec<hir::TypeId>),
	Elems(hir::TypeId, u64),
}

impl List {
	pub fn tuple(ctx: &Ctx, sum: &mut Summary, ty: hir::TypeId, pos: Span) -> Status<Self> {
		match Self::fields(ctx, ty) {
			Some(fields) => Success(Self {
				ty,
				parts: Parts::Fields(fields),
			}),
			None => Self::mismatch(ctx, sum, "a tuple", ty, pos),
		}
	}

	pub fn array(ctx: &Ctx, sum: &mut Summary, ty: hir::TypeId, pos: Span) -> Status<Self> {
		let hir::TypeKind::Array(elem, ext) = ctx.get(ty).kind else {
			return Self::mismatch(ctx, sum, "an array", ty, pos);
		};
		let len = Evaluator::new(ctx.cre, ctx.ideps)
			.eval(sum, ext)?
			.get_u64(sum)?;
		Success(Self {
			ty,
			parts: Parts::Elems(elem, len),
		})
	}

	pub fn fields(ctx: &Ctx, ty: hir::TypeId) -> Option<Vec<hir::TypeId>> {
		match ctx.get(ty).kind {
			hir::TypeKind::Tuple(fields) | hir::TypeKind::ItemTuple { fields, .. } => {
				Some(ctx.get_krate(ty.cid()).extra_get(fields).collect())
			}
			_ => None,
		}
	}

	pub fn part(&self, idx: u32) -> (Step, hir::TypeId) {
		match &self.parts {
			Parts::Fields(fields) => (Step::Field(idx), fields[idx as usize]),
			Parts::Elems(elem, _) => (Step::Elem(idx), *elem),
		}
	}

	/// Each sub-pattern but `..` with the index of the value it stands for.
	pub fn spread(
		&self,
		ctx: &Ctx,
		sum: &mut Summary,
		rests: &[bool],
		pos: Span,
	) -> Status<Vec<(usize, u32)>> {
		let len = match &self.parts {
			Parts::Fields(fields) => fields.len(),
			Parts::Elems(_, len) => *len as usize,
		};
		if let Some(spread) = Self::spread_over(sum, rests, len, pos)? {
			return Success(spread);
		}
		let name = ctx.type_name(sum, self.ty);
		let written = rests.iter().filter(|&&rest| !rest).count();
		ret_err!(
			sum,
			Message::error(
				X_HAS_X_VALUES_PATTERN_HAS_X.args(&[&name, &len.to_string(), &written.to_string()]),
				Label::new_pos(pos)
			)
		)
	}

	/// `None` if the sub-patterns do not fit `len` values; one `..` stands for the ones left out.
	pub fn spread_over(
		sum: &mut Summary,
		rests: &[bool],
		len: usize,
		pos: Span,
	) -> Status<Option<Vec<(usize, u32)>>> {
		let count = rests.iter().filter(|&&rest| rest).count();
		if count > 1 {
			ret_err!(
				sum,
				Message::error(REST_ONLY_ONCE_INSIDE_A_LIST, Label::new_pos(pos))
			);
		}
		let written = rests.len() - count;
		if written > len || (count == 0 && written != len) {
			return Success(None);
		}

		let mut out = vec![];
		let mut idx = 0;
		for (i, &rest) in rests.iter().enumerate() {
			if rest {
				idx += len - written;
			} else {
				out.push((i, idx as u32));
				idx += 1;
			}
		}
		Success(Some(out))
	}

	pub fn mismatch<T>(
		ctx: &Ctx,
		sum: &mut Summary,
		what: &str,
		ty: hir::TypeId,
		pos: Span,
	) -> Status<T> {
		let name = ctx.type_name(sum, ty);
		ret_err!(
			sum,
			Message::error(
				X_PATTERN_CANNOT_DESTRUCTURE_X.args(&[what, &name]),
				Label::new_pos(pos)
			)
		)
	}
}
