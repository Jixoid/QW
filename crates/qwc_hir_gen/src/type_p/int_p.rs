// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{Label, Message, Span, Status, Summary, msg::*, ret_err};
use qwc_hir as hir;
use qwc_target::DialectOption;

use crate::{Ctx, Derive};


/// The integers named by their width, `i1`..`i127` and `u1`..`u127`, other than the ones `core`
/// declares.
pub struct IntWidth;

impl IntWidth {
	/// The width and signedness that `name` spells. The widths `core` declares are left to it.
	pub fn parse(name: &str) -> Option<(u16, bool)> {
		let (signed, digits) = match name.split_at_checked(1)? {
			("i", digits) => (true, digits),
			("u", digits) => (false, digits),
			_ => return None,
		};
		if !digits.bytes().all(|c| c.is_ascii_digit()) || (digits.starts_with('0') && digits != "0") {
			return None;
		}
		let bits = digits.parse().ok()?;
		(!matches!(bits, 8 | 16 | 32 | 64 | 128)).then_some((bits, signed))
	}

	/// The integer of `bits` bits. Naming a width `core` does not bind gives it the operations of
	/// `i32` or `u32`.
	pub fn ty(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bits: u16,
		signed: bool,
		pos: Span,
	) -> Status<hir::TypeId> {
		if !(1..=128).contains(&bits) {
			ret_err!(
				sum,
				Message::error(
					INT_WIDTH_X_IS_NOT_BETWEEN_1_AND_128.args(&[&bits.to_string()]),
					Label::new_pos(pos)
				)
			);
		}
		if let Some(prim) = ctx.prims.of_kind(hir::TypeKind::Int(bits, signed)) {
			return Status::Success(prim);
		}
		if ctx
			.dialect
			.contains(DialectOption::SPECIFIED_ADDRESS_SPACES)
		{
			let name = format!("{}{bits}", if signed { 'i' } else { 'u' });
			ret_err!(
				sum,
				Message::error(
					X_IS_NOT_AVAILABLE_IN_X_SHADERS.args(&[&name, "GPU"]),
					Label::new_pos(pos)
				)
			);
		}

		let (ty, first) = ctx.tin.ty_int(ctx.cre, bits, signed);
		if first {
			let like = if signed {
				ctx.prims.ty_i32
			} else {
				ctx.prims.ty_u32
			};
			Derive::like(ctx, sum, ty, like);
		}
		Status::Success(ty)
	}
}
