// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{Label, Message, Status, Summary, msg::*, ret_err};
use qwc_hir::{self as hir, Const};


pub struct Evaluator<'a> {
	hir: &'a hir::Krate,
}

impl<'a> Evaluator<'a> {
	pub fn new(hir: &'a hir::Krate) -> Self {
		Self { hir }
	}
}


impl<'a> Evaluator<'a> {
	pub fn eval(&self, sum: &mut Summary, id: hir::ExprId) -> Status<Const> {
		let mut id = id;

		'ml: loop {
			macro_rules! next {
				($expr:expr) => {
					id = $expr;
					continue 'ml;
				};
			}

			let it = self.hir.get(id);

			let val = match it.kind {
				hir::ExprKind::Const(v) => v,

				hir::ExprKind::Block { stmt, expr } => {
					if !stmt.is_empty() {
						ret_err!(sum, Message::fatal(ICE_UNSUPPORTED_FEATURE))
					}

					let Some(expr) = expr else {
						ret_err!(sum, Message::fatal(ICE_UNSUPPORTED_FEATURE))
					};

					next!(expr);
				}

				hir::ExprKind::IntArithmetic { op, flg, lhs, rhs } => {
					let lhs = self.eval(sum, lhs)?.get_u64(sum)?;
					let rhs = self.eval(sum, rhs)?.get_u64(sum)?;

					let a = match op {
						hir::IntArithmeticOp::Add => match flg {
							hir::IntArithmeticFlg::Overflow => lhs.wrapping_add(rhs),
							hir::IntArithmeticFlg::Saturating => lhs.saturating_add(rhs),
							hir::IntArithmeticFlg::Checked => {
								ret_err!(sum, Message::fatal(ICE_UNSUPPORTED_FEATURE))
							}
						},
						hir::IntArithmeticOp::Sub => match flg {
							hir::IntArithmeticFlg::Overflow => lhs.wrapping_sub(rhs),
							hir::IntArithmeticFlg::Saturating => lhs.saturating_sub(rhs),
							hir::IntArithmeticFlg::Checked => {
								ret_err!(sum, Message::fatal(ICE_UNSUPPORTED_FEATURE))
							}
						},
						hir::IntArithmeticOp::Mul => match flg {
							hir::IntArithmeticFlg::Overflow => lhs.wrapping_mul(rhs),
							hir::IntArithmeticFlg::Saturating => lhs.saturating_mul(rhs),
							hir::IntArithmeticFlg::Checked => {
								ret_err!(sum, Message::fatal(ICE_UNSUPPORTED_FEATURE))
							}
						},
						hir::IntArithmeticOp::Div => {
							if rhs == 0 {
								ret_err!(
									sum,
									Message::error(FIXED_VALUE_CANNOT_BE_EVALUATED, Label::new_pos(it.pos))
								);
							}
							match flg {
								hir::IntArithmeticFlg::Overflow => lhs.wrapping_div(rhs),
								hir::IntArithmeticFlg::Saturating => lhs.saturating_div(rhs),
								hir::IntArithmeticFlg::Checked => {
									ret_err!(sum, Message::fatal(ICE_UNSUPPORTED_FEATURE))
								}
							}
						}
						hir::IntArithmeticOp::Rem => {
							if rhs == 0 {
								ret_err!(
									sum,
									Message::error(FIXED_VALUE_CANNOT_BE_EVALUATED, Label::new_pos(it.pos))
								);
							}
							match flg {
								hir::IntArithmeticFlg::Overflow => lhs.wrapping_rem(rhs),
								hir::IntArithmeticFlg::Saturating | hir::IntArithmeticFlg::Checked => {
									ret_err!(sum, Message::fatal(ICE_UNSUPPORTED_FEATURE))
								}
							}
						}
					};

					Const::U64(a)
				}

				hir::ExprKind::IntNeg(inner) => {
					let v = self.eval(sum, inner)?.get_i128(sum)?;
					match v.checked_neg() {
						Some(neg) => Const::I128(neg),
						None => ret_err!(
							sum,
							Message::error(FIXED_VALUE_CANNOT_BE_EVALUATED, Label::new_pos(it.pos))
						),
					}
				}

				hir::ExprKind::IntLogic { op, lhs, rhs } => {
					let l = self.eval(sum, lhs)?.get_u128(sum)?;
					let r = self.eval(sum, rhs)?.get_u128(sum)?;
					let res = match op {
						hir::IntLogicOp::And => l & r,
						hir::IntLogicOp::Or => l | r,
						hir::IntLogicOp::Xor => l ^ r,
						hir::IntLogicOp::Shl => l.checked_shl(r as u32).unwrap_or(0),
						hir::IntLogicOp::Shr => l.checked_shr(r as u32).unwrap_or(0),
					};
					Const::U128(res)
				}

				hir::ExprKind::GenericExpr { .. } => ret_err!(
					sum,
					Message::error(FIXED_VALUE_CANNOT_BE_EVALUATED, Label::new_pos(it.pos))
				),

				_ => ret_err!(
					sum,
					Message::fatal(ICE_UNSUPPORTED_FEATURE)
						+ (ICE_MESSAGE.args(&[&format!("evaluator kind: {it:#?}")]))
				),
			};

			return Status::Success(val);
		}
	}
}


pub trait GetConst {
	fn get_u16(self, sum: &mut Summary) -> Status<u16>;
	fn get_u64(self, sum: &mut Summary) -> Status<u64>;
	fn get_u128(self, sum: &mut Summary) -> Status<u128>;
	fn get_i128(self, sum: &mut Summary) -> Status<i128>;
}

impl GetConst for Const {
	fn get_u128(self, sum: &mut Summary) -> Status<u128> {
		let val = match self {
			Const::U8(v) => v as u128,
			Const::U16(v) => v as u128,
			Const::U32(v) => v as u128,
			Const::U64(v) => v as u128,
			Const::U128(v) => v,
			Const::I8(v) if v >= 0 => v as u128,
			Const::I16(v) if v >= 0 => v as u128,
			Const::I32(v) if v >= 0 => v as u128,
			Const::I64(v) if v >= 0 => v as u128,
			Const::I128(v) if v >= 0 => v as u128,
			Const::Int { bits, signed, val } if Const::sign_extend(bits, signed, val) >= 0 => val,
			_ => ret_err!(sum, Message::error_nopos(CANNOT_CONVERT_TO_INT)),
		};
		Status::Success(val)
	}

	fn get_i128(self, sum: &mut Summary) -> Status<i128> {
		let val = match self {
			Const::I8(v) => v as i128,
			Const::I16(v) => v as i128,
			Const::I32(v) => v as i128,
			Const::I64(v) => v as i128,
			Const::I128(v) => v,
			Const::U8(v) => v as i128,
			Const::U16(v) => v as i128,
			Const::U32(v) => v as i128,
			Const::U64(v) => v as i128,
			Const::Int { bits, signed, val } => Const::sign_extend(bits, signed, val),
			Const::U128(v) if v <= i128::MAX as u128 => v as i128,
			_ => ret_err!(sum, Message::error_nopos(CANNOT_CONVERT_TO_INT)),
		};
		Status::Success(val)
	}

	fn get_u16(self, sum: &mut Summary) -> Status<u16> {
		let val = match self {
			Const::U8(v) => v as u16,
			Const::U16(v) => v,

			Const::I8(v) if v >= 0 => v as u16,
			Const::I16(v) if v >= 0 => v as u16,

			_ => ret_err!(sum, Message::fatal(ICE_UNSUPPORTED_FEATURE)),
		};

		Status::Success(val)
	}

	fn get_u64(self, sum: &mut Summary) -> Status<u64> {
		let val = match self {
			Const::U8(v) => v as u64,
			Const::U16(v) => v as u64,
			Const::U32(v) => v as u64,
			Const::U64(v) => v,

			Const::I8(v) if v >= 0 => v as u64,
			Const::I16(v) if v >= 0 => v as u64,
			Const::I32(v) if v >= 0 => v as u64,
			Const::I64(v) if v >= 0 => v as u64,

			Const::Int { bits, signed, val }
				if Const::sign_extend(bits, signed, val) >= 0 && val <= u64::MAX as u128 =>
			{
				val as u64
			}

			_ => ret_err!(sum, Message::fatal(ICE_UNSUPPORTED_FEATURE)),
		};

		Status::Success(val)
	}
}
