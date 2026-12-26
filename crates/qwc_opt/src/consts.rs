// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::cmp::Ordering;

use qwc_lir::{
	Const, FloatArithmeticOp, FloatConditionFlg, FloatConditionOp, FloatKind, FloatUnaryOp,
	IntArithmeticFlg2, IntArithmeticOp, IntConditionFlg2, IntConditionOp, IntLogicOp, IntUnaryOp,
	Krate, TypeId, TypeKind, Value,
};
use rustc_apfloat::{Float, FloatConvert, Status, StatusAnd, ieee};

use crate::fun::{list, parts, values};


/// `c` as a scalar of the type `ty`: zeros are written out.
pub fn scalar(cre: &Krate, c: Const, ty: TypeId) -> Const {
	let Const::Zero(_) = c else { return c };
	match cre.get(ty).kind {
		TypeKind::Bool => Const::Bool(false),
		TypeKind::Int(bits, _) => Const::int(bits.get() as u16, 0),
		TypeKind::Float(FloatKind::F16) => Const::F16(ieee::Half::ZERO),
		TypeKind::Float(FloatKind::F32) => Const::F32(ieee::Single::ZERO),
		TypeKind::Float(FloatKind::F64) => Const::F64(ieee::Double::ZERO),
		TypeKind::Float(FloatKind::F128) => Const::F128(ieee::Quad::ZERO),
		_ => c,
	}
}

/// Part `idx` of a constant of parts.
pub fn part(cre: &Krate, c: Const, ty: TypeId, idx: u32) -> Option<Const> {
	match c {
		Const::Struct { rng, .. } | Const::Array { rng, .. } => {
			match cre.get(cre.extra_get(rng).nth(idx as usize)?) {
				Value::Const(c) => Some(scalar(cre, *c, ty)),
				_ => None,
			}
		}
		Const::Zero(_) => Some(scalar(cre, Const::Zero(ty), ty)),
		_ => None,
	}
}

/// The constant of the type `kind` made of `args`, if all of them are constants.
pub fn whole(cre: &mut Krate, kind: TypeId, args: &[Value]) -> Option<Const> {
	if !args.iter().all(|arg| matches!(arg, Value::Const(_))) {
		return None;
	}
	Some(match cre.get(kind).kind {
		TypeKind::Array(elem, _) => Const::Array {
			kind: elem,
			rng: values(cre, args),
		},
		_ => Const::Struct {
			kind,
			rng: values(cre, args),
		},
	})
}

/// Does `f` for each lane of constants of the type `kind`.
pub fn each<const N: usize>(
	cre: &mut Krate,
	kind: TypeId,
	result: impl FnOnce(&Krate) -> Option<TypeId>,
	args: [Const; N],
	mut f: impl FnMut([Const; N]) -> Option<Const>,
) -> Option<Const> {
	let TypeKind::Vector(elem, len) = cre.get(kind).kind else {
		return f(args.map(|c| scalar(cre, c, kind)));
	};
	let result = result(cre)?;
	let mut lanes = vec![];
	for idx in 0..len {
		let mut lane = args;
		for c in &mut lane {
			*c = part(cre, *c, elem, idx)?;
		}
		lanes.push(Value::Const(f(lane)?));
	}
	whole(cre, result, &lanes)
}

/// Whether every lane of `c` fits `f`.
pub fn all(cre: &Krate, c: Value, kind: TypeId, f: impl Fn(Const) -> bool) -> bool {
	let Value::Const(c) = c else { return false };
	match (parts(cre, kind), c) {
		(Some(parts), Const::Zero(_)) => parts.first().is_some_and(|&ty| f(scalar(cre, c, ty))),
		(Some(parts), Const::Struct { rng, .. }) => (list(cre, rng).into_iter().zip(parts))
			.all(|(val, ty)| matches!(val, Value::Const(c) if f(scalar(cre, c, ty)))),
		(None, c) => f(scalar(cre, c, kind)),
		_ => false,
	}
}

fn signed(bits: u16, val: u128) -> i128 {
	let left = 128 - bits as u32;
	((val << left) as i128) >> left
}

pub fn int_arithmetic(
	op: IntArithmeticOp,
	flg: IntArithmeticFlg2,
	[a, b]: [Const; 2],
) -> Option<Const> {
	let ((bits, a), (_, b)) = (a.as_int()?, b.as_int()?);
	let (sa, sb) = (signed(bits, a), signed(bits, b));
	Some(Const::int(
		bits,
		match (op, flg) {
			(IntArithmeticOp::Add, _) => a.wrapping_add(b),
			(IntArithmeticOp::Sub, _) => a.wrapping_sub(b),
			(IntArithmeticOp::Mul, _) => a.wrapping_mul(b),
			(IntArithmeticOp::Div | IntArithmeticOp::Rem, _) if b == 0 => return None,
			(IntArithmeticOp::Div | IntArithmeticOp::Rem, IntArithmeticFlg2::Signed) if sb == -1 => {
				return None;
			}
			(IntArithmeticOp::Div, IntArithmeticFlg2::Unsigned) => a / b,
			(IntArithmeticOp::Rem, IntArithmeticFlg2::Unsigned) => a % b,
			(IntArithmeticOp::Div, IntArithmeticFlg2::Signed) => (sa / sb) as u128,
			(IntArithmeticOp::Rem, IntArithmeticFlg2::Signed) => (sa % sb) as u128,
		},
	))
}

pub fn int_condition(
	op: IntConditionOp,
	flg: IntConditionFlg2,
	[a, b]: [Const; 2],
) -> Option<Const> {
	let of = |c: Const| match c {
		Const::Bool(val) => Some((1, val as u128)),
		c => c.as_int(),
	};
	let ((bits, a), (_, b)) = (of(a)?, of(b)?);
	let order = match flg {
		IntConditionFlg2::Signed => signed(bits, a).cmp(&signed(bits, b)),
		IntConditionFlg2::Unsigned => a.cmp(&b),
	};
	Some(Const::Bool(match op {
		IntConditionOp::Eq => order.is_eq(),
		IntConditionOp::Ne => order.is_ne(),
		IntConditionOp::Lt => order.is_lt(),
		IntConditionOp::LtEq => order.is_le(),
		IntConditionOp::Gt => order.is_gt(),
		IntConditionOp::GtEq => order.is_ge(),
	}))
}

pub fn int_logic(op: IntLogicOp, is_signed: bool, [a, b]: [Const; 2]) -> Option<Const> {
	if let (Const::Bool(a), Const::Bool(b)) = (a, b) {
		return Some(Const::Bool(match op {
			IntLogicOp::And => a & b,
			IntLogicOp::Or => a | b,
			IntLogicOp::Xor => a ^ b,
			_ => return None,
		}));
	}
	let ((bits, a), (_, b)) = (a.as_int()?, b.as_int()?);
	Some(Const::int(
		bits,
		match op {
			IntLogicOp::And => a & b,
			IntLogicOp::Or => a | b,
			IntLogicOp::Xor => a ^ b,
			_ if b >= bits as u128 => return None,
			IntLogicOp::Shl => a << b,
			IntLogicOp::Shr if is_signed => (signed(bits, a) >> b) as u128,
			IntLogicOp::Shr => a >> b,
		},
	))
}

pub fn int_unary(op: IntUnaryOp, c: Const) -> Option<Const> {
	if let (IntUnaryOp::Not, Const::Bool(val)) = (op, c) {
		return Some(Const::Bool(!val));
	}
	let (bits, val) = c.as_int()?;
	Some(Const::int(
		bits,
		match op {
			IntUnaryOp::Not => !val,
			IntUnaryOp::Neg => val.wrapping_neg(),
			IntUnaryOp::SwapBytes => return None,
		},
	))
}

pub fn int_cast(c: Const, from_signed: bool, bits: u16) -> Option<Const> {
	Some(match c {
		Const::Bool(val) => Const::int(bits, val as u128),
		_ => {
			let (from, val) = c.as_int()?;
			Const::int(
				bits,
				if from_signed {
					signed(from, val) as u128
				} else {
					val
				},
			)
		}
	})
}


macro_rules! on_floats {
	($a:expr, $b:expr, |$x:ident, $y:ident| $body:expr, $or:expr) => {
		match ($a, $b) {
			(Const::F16($x), Const::F16($y)) => $body,
			(Const::F32($x), Const::F32($y)) => $body,
			(Const::F64($x), Const::F64($y)) => $body,
			(Const::F128($x), Const::F128($y)) => $body,
			_ => $or,
		}
	};
}

trait IntoConst: Float {
	fn into_const(self) -> Const;
}
impl IntoConst for ieee::Half {
	fn into_const(self) -> Const {
		Const::F16(self)
	}
}
impl IntoConst for ieee::Single {
	fn into_const(self) -> Const {
		Const::F32(self)
	}
}
impl IntoConst for ieee::Double {
	fn into_const(self) -> Const {
		Const::F64(self)
	}
}
impl IntoConst for ieee::Quad {
	fn into_const(self) -> Const {
		Const::F128(self)
	}
}

/// Targets may flush tiny numbers to zero, and choose the bits of a NaN.
fn plain<T: IntoConst>(res: T) -> Option<Const> {
	(!res.is_nan() && !res.is_denormal()).then(|| res.into_const())
}

pub fn float_arithmetic(op: FloatArithmeticOp, [a, b]: [Const; 2]) -> Option<Const> {
	on_floats!(
		a,
		b,
		|a, b| {
			if a.is_denormal() || b.is_denormal() {
				return None;
			}
			plain(match op {
				FloatArithmeticOp::Add => (a + b).value,
				FloatArithmeticOp::Sub => (a - b).value,
				FloatArithmeticOp::Mul => (a * b).value,
				FloatArithmeticOp::Div => (a / b).value,
				_ => return None,
			})
		},
		None
	)
}

pub fn float_condition(
	op: FloatConditionOp,
	flg: FloatConditionFlg,
	[a, b]: [Const; 2],
) -> Option<Const> {
	let order: Option<Ordering> = on_floats!(a, b, |a, b| a.partial_cmp(&b), return None);
	let Some(order) = order else {
		return Some(Const::Bool(flg == FloatConditionFlg::Unordered));
	};
	Some(Const::Bool(match op {
		FloatConditionOp::Eq => order.is_eq(),
		FloatConditionOp::Ne => order.is_ne(),
		FloatConditionOp::Lt => order.is_lt(),
		FloatConditionOp::LtEq => order.is_le(),
		FloatConditionOp::Gt => order.is_gt(),
		FloatConditionOp::GtEq => order.is_ge(),
	}))
}

pub fn float_unary(op: FloatUnaryOp, c: Const) -> Option<Const> {
	on_floats!(
		c,
		c,
		|a, _b| match op {
			FloatUnaryOp::Neg => plain(-a),
			FloatUnaryOp::Abs => plain(a.abs()),
			_ => None,
		},
		None
	)
}

pub fn int_to_float(c: Const, from_signed: bool, to: FloatKind) -> Option<Const> {
	let (bits, val) = c.as_int()?;
	fn of<T: IntoConst>(bits: u16, val: u128, from_signed: bool) -> Option<Const> {
		plain(match from_signed {
			true => T::from_i128(signed(bits, val)).value,
			false => T::from_u128(val).value,
		})
	}
	match to {
		FloatKind::F16 => of::<ieee::Half>(bits, val, from_signed),
		FloatKind::F32 => of::<ieee::Single>(bits, val, from_signed),
		FloatKind::F64 => of::<ieee::Double>(bits, val, from_signed),
		_ => None,
	}
}

pub fn float_to_int(c: Const, to_signed: bool, bits: u16) -> Option<Const> {
	on_floats!(
		c,
		c,
		|a, _b| {
			let (status, val) = match to_signed {
				true => {
					let StatusAnd { status, value } = a.to_i128(bits as usize);
					(status, value as u128)
				}
				false => {
					let StatusAnd { status, value } = a.to_u128(bits as usize);
					(status, value)
				}
			};
			(!status.contains(Status::INVALID_OP)).then(|| Const::int(bits, val))
		},
		None
	)
}

pub fn float_cast(c: Const, to: FloatKind) -> Option<Const> {
	fn of<S: Float + FloatConvert<T>, T: IntoConst>(from: S) -> Option<Const> {
		plain(from.convert(&mut false).value)
	}
	match (c, to) {
		(Const::F16(a), FloatKind::F32) => of::<_, ieee::Single>(a),
		(Const::F16(a), FloatKind::F64) => of::<_, ieee::Double>(a),
		(Const::F32(a), FloatKind::F16) => of::<_, ieee::Half>(a),
		(Const::F32(a), FloatKind::F64) => of::<_, ieee::Double>(a),
		(Const::F64(a), FloatKind::F16) => of::<_, ieee::Half>(a),
		(Const::F64(a), FloatKind::F32) => of::<_, ieee::Single>(a),
		_ => None,
	}
}
