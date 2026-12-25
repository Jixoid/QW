// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::{cell::RefCell, ops::Neg};
use qwc_diagnostic::{CodedMsg, Label, Message, Status, Summary, msg::*, ret_err};
use qwc_hir::{self as hir, Const, ExprKind, ItemKind, TypeKind};
use rustc_apfloat::{Float, FloatConvert, Round, ieee};
use rustc_hash::FxHashMap;


/// Computes the values of constant expressions while compiling.
pub struct Evaluator<'a> {
	cre: &'a hir::Krate,
	deps: &'a hir::Deps,
	/// What an expression that is not constant is reported as.
	not_const: CodedMsg,
	/// The known values; `None` while a value is being computed.
	known: RefCell<FxHashMap<hir::ExprId, Option<Const>>>,
}

impl<'a> Evaluator<'a> {
	pub fn new(cre: &'a hir::Krate, deps: &'a hir::Deps) -> Self {
		Self {
			cre,
			deps,
			not_const: FIXED_VALUE_CANNOT_BE_EVALUATED,
			known: RefCell::default(),
		}
	}

	/// For the value of a global variable.
	pub fn for_global(self) -> Self {
		Self {
			not_const: GLOBAL_VARIABLES_CAN_ONLY_BE_CONSTANT,
			..self
		}
	}

	fn krate(&self, cid: hir::CID) -> &'a hir::Krate {
		if cid == self.cre.cid() {
			self.cre
		} else {
			self.deps.get(cid)
		}
	}

	fn expr(&self, id: hir::ExprId) -> &'a hir::Expr {
		self.krate(id.cid()).get(id)
	}

	fn fail<T>(&self, sum: &mut Summary, msg: CodedMsg, id: hir::ExprId) -> Status<T> {
		ret_err!(sum, Message::error(msg, Label::new_pos(self.expr(id).pos)))
	}
}


impl<'a> Evaluator<'a> {
	/// The expression that says what `id` is: through globals, fields, elements and branches.
	pub fn reduce(&self, sum: &mut Summary, id: hir::ExprId) -> Status<hir::ExprId> {
		let mut id = id;
		let mut globals = vec![];

		loop {
			let krate = self.krate(id.cid());
			id = match krate.get(id).kind {
				ExprKind::Block {
					stmt,
					expr: Some(expr),
				} if stmt.is_empty() => expr,

				ExprKind::GlobalRef(item) => match self.krate(item.cid()).get(item).kind {
					ItemKind::Variable {
						expr: Some(expr),
						ism: false,
						..
					} => {
						if globals.contains(&item) {
							return self.fail(sum, FIXED_VALUE_CANNOT_BE_EVALUATED, id);
						}
						globals.push(item);
						expr
					}
					_ => return Status::Success(id),
				},

				// A constant of a type.
				ExprKind::Call { callee, args } if args.is_empty() => match self.function(callee) {
					Some(body) if !globals.contains(&body.0) => {
						globals.push(body.0);
						body.1
					}
					_ => return Status::Success(id),
				},

				ExprKind::Field { target, idx } => {
					let target = self.reduce(sum, target)?;
					match self.element(target, idx as u128) {
						Some(field) => field,
						None => return self.fail(sum, self.not_const.clone(), id),
					}
				}

				ExprKind::Index { target, index, .. } => {
					let index = self.eval(sum, index)?.get_u128(sum)?;
					let target = self.reduce(sum, target)?;
					match self.element(target, index) {
						Some(elem) => elem,
						None => return self.fail(sum, self.not_const.clone(), id),
					}
				}

				ExprKind::If {
					cond,
					then,
					elsb: Some(elsb),
				} => match self.eval(sum, cond)? {
					Const::Bool(true) => then,
					Const::Bool(false) => elsb,
					_ => return self.fail(sum, self.not_const.clone(), id),
				},

				_ => return Status::Success(id),
			};
		}
	}

	/// The constant `callee` gives, and its value.
	fn function(&self, callee: hir::ExprId) -> Option<(hir::ItemId, hir::ExprId)> {
		let ExprKind::GlobalRef(item) = self.expr(callee).kind else {
			return None;
		};
		let it = self.krate(item.cid()).get(item);
		match it.kind {
			ItemKind::Function {
				expr: Some(expr), ..
			} if it.attr.contains(hir::ItemAttr::Constant) => Some((item, expr)),
			_ => None,
		}
	}

	/// The field or element `idx` of an aggregate.
	fn element(&self, id: hir::ExprId, idx: u128) -> Option<hir::ExprId> {
		let krate = self.krate(id.cid());
		let (items, idx) = match krate.get(id).kind {
			ExprKind::CombinatedInit { fields, .. } => (fields, idx),
			ExprKind::Const(Const::Array(_, items)) => (items, idx),
			ExprKind::Repeat { items, count } => {
				let ExprKind::Const(count) = self.expr(count).kind else {
					return None;
				};
				let len = items.count() as u128;
				if idx >= len * count.int_bits()? {
					return None;
				}
				(items, idx % len)
			}
			_ => return None,
		};
		krate.extra_get(items).nth(usize::try_from(idx).ok()?)
	}

	pub fn eval(&self, sum: &mut Summary, id: hir::ExprId) -> Status<Const> {
		match self.known.borrow().get(&id) {
			Some(Some(val)) => return Status::Success(*val),
			Some(None) => return self.fail(sum, FIXED_VALUE_CANNOT_BE_EVALUATED, id),
			None => {}
		}
		self.known.borrow_mut().insert(id, None);
		let val = self.compute(sum, id);
		match val {
			Status::Success(val) => self.known.borrow_mut().insert(id, Some(val)),
			Status::Fail => self.known.borrow_mut().remove(&id),
		};
		val
	}

	fn compute(&self, sum: &mut Summary, id: hir::ExprId) -> Status<Const> {
		let at = self.reduce(sum, id)?;
		if at != id {
			return self.eval(sum, at);
		}
		let cannot = FIXED_VALUE_CANNOT_BE_EVALUATED;

		let val = match self.expr(id).kind {
			ExprKind::Const(val) => Some(val),

			ExprKind::IntArithmetic { op, flg, lhs, rhs } => {
				let (a, b) = (self.eval(sum, lhs)?, self.eval(sum, rhs)?);
				match Int::pair(a, b).and_then(|(a, b)| a.arithmetic(op, flg, b)) {
					Some(val) => val.into_const(),
					None => return self.fail(sum, cannot, id),
				}
			}
			ExprKind::IntLogic { op, lhs, rhs } => {
				let (a, b) = (self.eval(sum, lhs)?, self.eval(sum, rhs)?);
				match op {
					hir::IntLogicOp::Shl | hir::IntLogicOp::Shr => {
						let by = b.get_u128(sum)?;
						match Int::of(a).and_then(|a| a.shift(op == hir::IntLogicOp::Shl, by)) {
							Some(val) => val.into_const(),
							None => return self.fail(sum, cannot, id),
						}
					}
					_ => Int::pair(a, b).and_then(|(a, b)| {
						let bits = match op {
							hir::IntLogicOp::And => a.raw & b.raw,
							hir::IntLogicOp::Or => a.raw | b.raw,
							_ => a.raw ^ b.raw,
						};
						Int { raw: bits, ..a }.into_const()
					}),
				}
			}
			ExprKind::IntCondition { op, lhs, rhs } => {
				let (a, b) = (self.eval(sum, lhs)?, self.eval(sum, rhs)?);
				Int::pair(a, b).map(|(a, b)| {
					use hir::IntConditionOp as Op;

					let ord = a.cmp_value(b);
					Const::Bool(match op {
						Op::Eq => ord.is_eq(),
						Op::Ne => ord.is_ne(),
						Op::Gt => ord.is_gt(),
						Op::Lt => ord.is_lt(),
						Op::GtEq => ord.is_ge(),
						Op::LtEq => ord.is_le(),
					})
				})
			}
			ExprKind::IntNeg(inner) => match Int::of(self.eval(sum, inner)?) {
				Some(val) => match val.neg() {
					Some(val) => val.into_const(),
					None => return self.fail(sum, cannot, id),
				},
				None => None,
			},
			ExprKind::IntNot(inner) => Int::of(self.eval(sum, inner)?).and_then(|val| {
				let raw = !val.raw & Int::mask(val.bits);
				Int { raw, ..val }.into_const()
			}),

			ExprKind::FloatArithmetic { op, lhs, rhs } => {
				Self::float_arithmetic(op, self.eval(sum, lhs)?, self.eval(sum, rhs)?)
			}
			ExprKind::FloatCondition { op, lhs, rhs } => {
				use hir::FloatConditionOp as Op;

				let (a, b) = (self.eval(sum, lhs)?, self.eval(sum, rhs)?);
				Self::float_cmp(a, b).map(|ord| {
					Const::Bool(match op {
						Op::Eq => ord.is_some_and(|ord| ord.is_eq()),
						Op::Ne => ord.is_none_or(|ord| ord.is_ne()),
						Op::Gt => ord.is_some_and(|ord| ord.is_gt()),
						Op::Lt => ord.is_some_and(|ord| ord.is_lt()),
						Op::GtEq => ord.is_some_and(|ord| ord.is_ge()),
						Op::LtEq => ord.is_some_and(|ord| ord.is_le()),
					})
				})
			}
			ExprKind::FloatNeg(inner) => match self.eval(sum, inner)? {
				Const::F16(val) => Some(Const::F16(val.neg())),
				Const::F32(val) => Some(Const::F32(val.neg())),
				Const::F64(val) => Some(Const::F64(val.neg())),
				Const::F128(val) => Some(Const::F128(val.neg())),
				_ => None,
			},

			ExprKind::BoolNot(inner) => match self.eval(sum, inner)? {
				Const::Bool(val) => Some(Const::Bool(!val)),
				_ => None,
			},
			ExprKind::BoolLogic { op, lhs, rhs } => match (self.eval(sum, lhs)?, self.eval(sum, rhs)?) {
				(Const::Bool(a), Const::Bool(b)) => Some(Const::Bool(match op {
					hir::BoolLogicOp::And => a & b,
					hir::BoolLogicOp::Or => a | b,
					hir::BoolLogicOp::Xor => a ^ b,
				})),
				_ => None,
			},

			ExprKind::IntCast(inner)
			| ExprKind::FloatCast(inner)
			| ExprKind::IntToFloatCast(inner)
			| ExprKind::FloatToIntCast(inner) => {
				let ety = self.expr(id).ety;
				let kind = self.krate(ety.cid()).get(ety).kind;
				Self::cast(self.eval(sum, inner)?, kind, self.deps.size_bits())
			}

			_ => None,
		};

		match val {
			Some(val) => Status::Success(val),
			None => self.fail(sum, self.not_const.clone(), id),
		}
	}

	fn float_arithmetic(op: hir::FloatArithmeticOp, a: Const, b: Const) -> Option<Const> {
		fn run<F: Float>(op: hir::FloatArithmeticOp, a: F, b: F) -> F {
			match op {
				hir::FloatArithmeticOp::Add => (a + b).value,
				hir::FloatArithmeticOp::Sub => (a - b).value,
				hir::FloatArithmeticOp::Mul => (a * b).value,
				hir::FloatArithmeticOp::Div => (a / b).value,
				hir::FloatArithmeticOp::Rem => (a % b).value,
			}
		}
		Some(match (a, b) {
			(Const::F16(a), Const::F16(b)) => Const::F16(run(op, a, b)),
			(Const::F32(a), Const::F32(b)) => Const::F32(run(op, a, b)),
			(Const::F64(a), Const::F64(b)) => Const::F64(run(op, a, b)),
			(Const::F128(a), Const::F128(b)) => Const::F128(run(op, a, b)),
			_ => return None,
		})
	}

	fn float_cmp(a: Const, b: Const) -> Option<Option<std::cmp::Ordering>> {
		Some(match (a, b) {
			(Const::F16(a), Const::F16(b)) => a.partial_cmp(&b),
			(Const::F32(a), Const::F32(b)) => a.partial_cmp(&b),
			(Const::F64(a), Const::F64(b)) => a.partial_cmp(&b),
			(Const::F128(a), Const::F128(b)) => a.partial_cmp(&b),
			_ => return None,
		})
	}

	/// `val as T` for a primitive `T`.
	fn cast(val: Const, to: TypeKind, size_bits: u16) -> Option<Const> {
		fn to_int<F: Float>(val: F, bits: u16, signed: bool) -> Int {
			let mut exact = false;
			let bits_ = bits as usize;
			let raw = if signed {
				val.to_i128_r(bits_, Round::TowardZero, &mut exact).value as u128
			} else {
				val.to_u128_r(bits_, Round::TowardZero, &mut exact).value
			};
			let raw = raw & Int::mask(bits);
			Int { bits, signed, raw }
		}
		fn from_int<F: Float>(val: Int) -> F {
			if val.signed {
				F::from_i128(val.value()).value
			} else {
				F::from_u128(val.raw).value
			}
		}
		fn convert<A, B: Float>(val: A) -> B
		where
			A: FloatConvert<B>,
		{
			val.convert(&mut false).value
		}
		fn to_float<A>(val: A, bits: u16) -> Option<Const>
		where
			A: FloatConvert<ieee::Half>
				+ FloatConvert<ieee::Single>
				+ FloatConvert<ieee::Double>
				+ FloatConvert<ieee::Quad>,
		{
			Some(match bits {
				16 => Const::F16(convert(val)),
				32 => Const::F32(convert(val)),
				64 => Const::F64(convert(val)),
				128 => Const::F128(convert(val)),
				_ => return None,
			})
		}

		let int = match val {
			Const::Char(c) => Some(Int {
				bits: 32,
				signed: false,
				raw: c as u128,
			}),
			_ => Int::of(val),
		};
		match to {
			TypeKind::Char => char::from_u32(int?.raw as u32).map(Const::Char),
			TypeKind::Int(..) | TypeKind::ArchInt(_) => {
				let (bits, signed) = match to {
					TypeKind::Int(bits, signed) => (bits, signed),
					TypeKind::ArchInt(signed) => (size_bits, signed),
					_ => unreachable!(),
				};
				match (int, val) {
					(Some(int), _) => Int {
						bits,
						signed,
						raw: int.extended() & Int::mask(bits),
					},
					(_, Const::F16(val)) => to_int(val, bits, signed),
					(_, Const::F32(val)) => to_int(val, bits, signed),
					(_, Const::F64(val)) => to_int(val, bits, signed),
					(_, Const::F128(val)) => to_int(val, bits, signed),
					_ => return None,
				}
				.into_const()
			}
			TypeKind::Float(bits) => match (int, val) {
				(Some(int), _) => Some(match bits {
					16 => Const::F16(from_int(int)),
					32 => Const::F32(from_int(int)),
					64 => Const::F64(from_int(int)),
					128 => Const::F128(from_int(int)),
					_ => return None,
				}),
				(_, Const::F16(val)) => to_float(val, bits),
				(_, Const::F32(val)) => to_float(val, bits),
				(_, Const::F64(val)) => to_float(val, bits),
				(_, Const::F128(val)) => to_float(val, bits),
				_ => None,
			},
			_ => None,
		}
	}
}


/// An integer constant with its type; `raw` holds its two's complement bits.
#[derive(Copy, Clone)]
struct Int {
	bits: u16,
	signed: bool,
	raw: u128,
}

impl Int {
	fn mask(bits: u16) -> u128 {
		u128::MAX >> (128 - bits as u32)
	}

	fn of(val: Const) -> Option<Self> {
		let (bits, signed) = match val {
			Const::U8(_) => (8, false),
			Const::U16(_) => (16, false),
			Const::U32(_) => (32, false),
			Const::U64(_) => (64, false),
			Const::U128(_) => (128, false),
			Const::I8(_) => (8, true),
			Const::I16(_) => (16, true),
			Const::I32(_) => (32, true),
			Const::I64(_) => (64, true),
			Const::I128(_) => (128, true),
			Const::Int { bits, signed, .. } => (bits, signed),
			_ => return None,
		};
		Some(Self {
			bits,
			signed,
			raw: val.int_bits()?,
		})
	}

	/// Two operands of one type. Literals whose type is not known yet may differ in theirs; they
	/// are computed as `i128`.
	fn pair(a: Const, b: Const) -> Option<(Self, Self)> {
		let (a, b) = (Self::of(a)?, Self::of(b)?);
		if (a.bits, a.signed) == (b.bits, b.signed) {
			return Some((a, b));
		}
		let wide = |val: Self| Self {
			bits: 128,
			signed: true,
			raw: val.extended(),
		};
		Some((wide(a), wide(b)))
	}

	fn value(self) -> i128 {
		Const::sign_extend(self.bits, self.signed, self.raw)
	}

	/// The bits of the same value in 128 bits.
	fn extended(self) -> u128 {
		self.value() as u128
	}

	fn into_const(self) -> Option<Const> {
		if self.signed {
			Const::int(self.bits, true, self.value())
		} else {
			Const::uint(self.bits, self.raw)
		}
	}

	fn cmp_value(self, other: Self) -> std::cmp::Ordering {
		if self.signed {
			self.value().cmp(&other.value())
		} else {
			self.raw.cmp(&other.raw)
		}
	}

	/// The value with its bits cut to the type.
	fn wrapped(self, raw: u128) -> Self {
		let raw = raw & Self::mask(self.bits);
		Self { raw, ..self }
	}

	fn max(self) -> u128 {
		Self::mask(self.bits) >> self.signed as u32
	}

	fn arithmetic(
		self,
		op: hir::IntArithmeticOp,
		flg: hir::IntArithmeticFlg,
		rhs: Self,
	) -> Option<Self> {
		use hir::IntArithmeticOp as Op;

		let (a, b) = (self.extended(), rhs.extended());
		if matches!(op, Op::Div | Op::Rem) {
			if rhs.raw == 0 {
				return None;
			}
			let raw = match (op, self.signed) {
				(Op::Div, true) => self.value().wrapping_div(rhs.value()) as u128,
				(Op::Div, false) => a / b,
				(_, true) => self.value().wrapping_rem(rhs.value()) as u128,
				(_, false) => a % b,
			};
			return Some(self.wrapped(raw));
		}

		let raw = match op {
			Op::Add => a.wrapping_add(b),
			Op::Sub => a.wrapping_sub(b),
			_ => a.wrapping_mul(b),
		};
		let res = self.wrapped(raw);
		if flg == hir::IntArithmeticFlg::Overflow {
			return Some(res);
		}

		// Whether the result fits, and past which end of the type it lies.
		let (exact, negative) = if self.signed {
			let (a, b) = (self.value(), rhs.value());
			match op {
				Op::Add => (a.checked_add(b), a < 0),
				Op::Sub => (a.checked_sub(b), a < 0),
				_ => (a.checked_mul(b), (a < 0) != (b < 0)),
			}
		} else {
			let exact = match op {
				Op::Add => a.checked_add(b),
				Op::Sub => a.checked_sub(b),
				_ => a.checked_mul(b),
			};
			(exact.map(|val| val as i128), op == Op::Sub)
		};
		if exact.is_some_and(|exact| exact == res.value()) {
			return Some(res);
		}
		if flg == hir::IntArithmeticFlg::Checked {
			return None;
		}
		Some(match (negative, self.signed) {
			(false, _) => self.wrapped(self.max()),
			(true, true) => self.wrapped(!self.max()),
			(true, false) => self.wrapped(0),
		})
	}

	/// The value shifted left or right, as the machine does it; `None` if it shifts out every bit.
	fn shift(self, left: bool, by: u128) -> Option<Self> {
		if by >= self.bits as u128 {
			return None;
		}
		let raw = if left {
			self.raw << by
		} else {
			(self.value() >> by) as u128
		};
		Some(self.wrapped(raw))
	}

	/// `None` if the value has no negative in a type of its width. A literal is unsigned until its
	/// type is known.
	fn neg(self) -> Option<Self> {
		if self.signed {
			return Some(self.wrapped(self.extended().wrapping_neg()));
		}
		Some(Self {
			bits: 128,
			signed: true,
			raw: 0i128.checked_sub(i128::try_from(self.raw).ok()?)? as u128,
		})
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
		match u64::try_from(self.get_u128(sum)?) {
			Ok(val) => Status::Success(val),
			Err(_) => ret_err!(sum, Message::error_nopos(CANNOT_CONVERT_TO_INT)),
		}
	}
}
