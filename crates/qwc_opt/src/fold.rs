// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir::{
	Const, Expr, FloatArithmeticOp, IntArithmeticFlg, IntArithmeticOp, IntConditionOp, IntLogicOp,
	IntUnaryOp, Krate, MathOp, SSA, SymbolKind, TypeId, TypeKind, Value,
};
use rustc_apfloat::Float;
use rustc_hash::FxHashMap;

use crate::{
	consts,
	fun::{Fun, Subst, list, parts, result_type, same_type},
	same::opposite,
};


/// Works out what is known already, and writes the rest simpler. Leaves what is not needed any more to
/// `dead::remove`.
pub fn simplify(cre: &mut Krate, fun: &mut Fun) -> bool {
	let mut known = Known {
		subst: Subst::default(),
		defs: FxHashMap::default(),
		types: FxHashMap::default(),
		params: fun.params.clone(),
	};
	let mut changed = false;
	for at in 0..fun.blocks.len() {
		let mut phis = std::mem::take(&mut fun.blocks[at].phis);
		phis.retain(|phi| {
			known.types.insert(phi.dest, phi.kind);
			let mut vals = (phi.args.iter())
				.map(|it| known.subst.of(it.1))
				.filter(|&val| val != phi.dest.into());
			if let Some(first) = vals.next()
				&& vals.all(|val| same_value(val, first))
			{
				known.subst.0.insert(phi.dest, first);
				changed = true;
				return false;
			}
			true
		});
		fun.blocks[at].phis = phis;

		let mut insts = std::mem::take(&mut fun.blocks[at].insts);
		insts.retain_mut(|inst| {
			inst.kind.map_values(cre, |val| known.subst.of(val));
			let Some(dest) = inst.dest else { return true };
			let mut now = None;
			while let Some(res) = known.step(cre, &inst.kind) {
				changed = true;
				match res {
					Res::Is(val) => {
						now = Some(val);
						break;
					}
					Res::Expr(expr) => inst.kind = expr,
				}
			}
			if let Some(val) = now {
				known.subst.0.insert(dest, val);
				return false;
			}
			known.defs.insert(dest, inst.kind);
			if let Some(ty) = result_type(cre, &inst.kind) {
				known.types.insert(dest, ty);
			}
			true
		});
		fun.blocks[at].insts = insts;
		fun.blocks[at].term.map_value(|val| known.subst.of(val));
	}
	fun.replace(cre, &known.subst);
	changed
}

/// Whether both are the same value, bit for bit.
pub fn same_value(a: Value, b: Value) -> bool {
	let bits = |val: Value| match val {
		Value::Const(Const::F16(val)) => Some(val.to_bits()),
		Value::Const(Const::F32(val)) => Some(val.to_bits()),
		Value::Const(Const::F64(val)) => Some(val.to_bits()),
		Value::Const(Const::F128(val)) => Some(val.to_bits()),
		_ => None,
	};
	a == b && bits(a) == bits(b)
}

enum Res {
	Is(Value),
	Expr(Expr),
}

struct Known {
	subst: Subst,
	defs: FxHashMap<SSA, Expr>,
	types: FxHashMap<SSA, TypeId>,
	params: Vec<TypeId>,
}

impl Known {
	fn ty(&self, val: Value) -> Option<TypeId> {
		match val {
			Value::SSA(ssa) => self.types.get(&ssa).copied(),
			Value::Param(idx) => self.params.get(idx as usize).copied(),
			_ => None,
		}
	}

	fn is(&self, cre: &Krate, val: Value, ty: TypeId) -> bool {
		self.ty(val).is_some_and(|have| same_type(cre, have, ty))
	}

	fn def(&self, val: Value) -> Option<&Expr> {
		match val {
			Value::SSA(ssa) => self.defs.get(&ssa),
			_ => None,
		}
	}

	/// What is at `target` in memory that never changes.
	fn known_memory(&self, cre: &Krate, target: Value, kind: TypeId) -> Option<Const> {
		let (mut at, mut way) = (target, vec![]);
		let whole = loop {
			match at {
				Value::GlobalRef(id) => match cre.get(id).kind {
					SymbolKind::Variable {
						value: Some(Value::Const(c)),
						ism: false,
						..
					} => break c,
					_ => return None,
				},
				_ => match *self.def(at)? {
					Expr::Gep {
						target, idx, kind, ..
					} => {
						way.push((idx, *parts(cre, kind)?.get(idx as usize)?));
						at = target;
					}
					Expr::GepDyn {
						target,
						kind,
						idx: Value::Const(Const::Int { val, .. }),
					} => {
						way.push((u32::try_from(val).ok()?, kind));
						at = target;
					}
					_ => return None,
				},
			}
		};
		let mut found = whole;
		for (idx, ty) in way.into_iter().rev() {
			found = consts::part(cre, found, ty, idx)?;
		}
		Some(consts::scalar(cre, found, kind))
	}

	/// A vector whose lanes all come from one other vector.
	fn lanes_of_one(&self, cre: &Krate, kind: TypeId, args: &[Value]) -> Option<Res> {
		if !matches!(cre.get(kind).kind, TypeKind::Vector(_, 2..=4)) {
			return None;
		}
		let (mut from, mut mask) = (None, [0; 4]);
		for (at, &arg) in args.iter().enumerate() {
			let Some(&Expr::Extract { val, idx, .. }) = self.def(arg) else {
				return None;
			};
			if *from.get_or_insert(val) != val {
				return None;
			}
			mask[at] = u8::try_from(idx).ok()?;
		}
		let val = from?;
		let TypeKind::Vector(_, 2..=4) = cre.get(self.ty(val)?).kind else {
			return None;
		};
		Some(Res::Expr(Expr::Shuffle {
			kind,
			lhs: val,
			rhs: val,
			mask,
			len: args.len() as u8,
		}))
	}

	/// What `expr` is, in one step.
	fn step(&self, cre: &mut Krate, expr: &Expr) -> Option<Res> {
		let is_int = |cre: &Krate, val: Value, kind: TypeId, want: u128| {
			consts::all(cre, val, kind, |c| {
				c.as_int().is_some_and(|it| it.1 == want)
			})
		};
		let constant = |c: Const| Res::Is(Value::Const(c));
		match *expr {
			Expr::IntArithmetic {
				op,
				flg: IntArithmeticFlg::Overflow,
				flg2,
				kind,
				lhs,
				rhs,
			} => {
				if let (Value::Const(a), Value::Const(b)) = (lhs, rhs) {
					let res = consts::each(
						cre,
						kind,
						|_| Some(kind),
						[a, b],
						|it| consts::int_arithmetic(op, flg2, it),
					);
					return res.map(constant);
				}
				use IntArithmeticOp::*;
				if matches!(op, Add | Mul) && matches!(lhs, Value::Const(_)) {
					return Some(Res::Expr(Expr::IntArithmetic {
						op,
						flg: IntArithmeticFlg::Overflow,
						flg2,
						kind,
						lhs: rhs,
						rhs: lhs,
					}));
				}
				match op {
					Add | Sub if is_int(cre, rhs, kind, 0) => Some(Res::Is(lhs)),
					Mul | Div if is_int(cre, rhs, kind, 1) => Some(Res::Is(lhs)),
					Mul if is_int(cre, rhs, kind, 0) => Some(Res::Is(rhs)),
					_ => None,
				}
			}
			Expr::IntCondition {
				op,
				flg2,
				kind,
				lhs,
				rhs,
			} => {
				if let (Value::Const(a), Value::Const(b)) = (lhs, rhs) {
					let ty = result_type(cre, expr);
					let res = consts::each(
						cre,
						kind,
						|_| ty,
						[a, b],
						|it| consts::int_condition(op, flg2, it),
					);
					return res.map(constant);
				}
				use IntConditionOp::*;
				if matches!(cre.get(kind).kind, TypeKind::Bool) {
					let answer = |c| match consts::scalar(cre, c, kind) {
						Const::Bool(val) => Some(val),
						_ => None,
					};
					let (val, with) = match (lhs, rhs) {
						(val, Value::Const(c)) | (Value::Const(c), val) => (val, answer(c)?),
						_ => return None,
					};
					return match (op, with) {
						(Eq, true) | (Ne, false) => Some(Res::Is(val)),
						(Eq, false) | (Ne, true) => Some(Res::Expr(Expr::IntUnary {
							op: IntUnaryOp::Not,
							kind,
							val,
						})),
						_ => None,
					};
				}
				if lhs == rhs && !matches!(cre.get(kind).kind, TypeKind::Vector(..)) {
					return Some(constant(Const::Bool(matches!(op, Eq | LtEq | GtEq))));
				}
				None
			}
			Expr::IntLogic { op, kind, lhs, rhs } => {
				if let (Value::Const(a), Value::Const(b)) = (lhs, rhs) {
					let elem = parts(cre, kind).map_or(kind, |it| it[0]);
					let is_signed = matches!(cre.get(elem).kind, TypeKind::Int(_, true));
					let res = consts::each(
						cre,
						kind,
						|_| Some(kind),
						[a, b],
						|it| consts::int_logic(op, is_signed, it),
					);
					return res.map(constant);
				}
				use IntLogicOp::*;
				if matches!(op, And | Or | Xor) && matches!(lhs, Value::Const(_)) {
					return Some(Res::Expr(Expr::IntLogic {
						op,
						kind,
						lhs: rhs,
						rhs: lhs,
					}));
				}
				let is_bool = |want: bool| consts::all(cre, rhs, kind, |c| c == Const::Bool(want));
				match op {
					And | Or if lhs == rhs => Some(Res::Is(lhs)),
					And if is_bool(true) => Some(Res::Is(lhs)),
					And if is_bool(false) => Some(Res::Is(rhs)),
					Or if is_bool(true) => Some(Res::Is(rhs)),
					Or | Xor if is_bool(false) => Some(Res::Is(lhs)),
					And if is_int(cre, rhs, kind, 0) => Some(Res::Is(rhs)),
					Or | Xor if is_int(cre, rhs, kind, 0) => Some(Res::Is(lhs)),
					// The amount may have another type.
					Shl | Shr if matches!(rhs, Value::Const(Const::Int { val: 0, .. })) => Some(Res::Is(lhs)),
					_ => None,
				}
			}
			Expr::IntUnary { op, kind, val } => {
				if let Value::Const(c) = val {
					let res = consts::each(
						cre,
						kind,
						|_| Some(kind),
						[c],
						|[c]| consts::int_unary(op, c),
					);
					return res.map(constant);
				}
				match self.def(val) {
					Some(&Expr::IntUnary {
						op: before, val, ..
					}) if op == before => Some(Res::Is(val)),
					Some(before) if op == IntUnaryOp::Not => opposite(before).map(Res::Expr),
					_ => None,
				}
			}
			Expr::IntCast { kind, val, signed } => {
				if let Value::Const(c) = val
					&& let TypeKind::Int(bits, _) = cre.get(kind).kind
				{
					return consts::int_cast(c, signed, bits.get() as u16).map(constant);
				}
				if self.is(cre, val, kind) {
					return Some(Res::Is(val));
				}
				// Made wider and then narrow again.
				let size = |ty: TypeId| match cre.get(ty).kind {
					TypeKind::Int(bits, _) => Some(bits.get()),
					_ => None,
				};
				match self.def(val) {
					Some(&Expr::IntCast {
						kind: between, val, ..
					}) if self.is(cre, val, kind) && size(between)? >= size(kind)? => Some(Res::Is(val)),
					_ => None,
				}
			}
			Expr::FloatArithmetic { op, kind, lhs, rhs } => {
				if let (Value::Const(a), Value::Const(b)) = (lhs, rhs) {
					let res = consts::each(
						cre,
						kind,
						|_| Some(kind),
						[a, b],
						|it| consts::float_arithmetic(op, it),
					);
					return res.map(constant);
				}
				let is = |val: Value, want: i128| {
					consts::all(cre, val, kind, |c| {
						let one = consts::int_to_float(
							Const::int(8, want as u128),
							true,
							match c {
								Const::F16(_) => qwc_lir::FloatKind::F16,
								Const::F32(_) => qwc_lir::FloatKind::F32,
								Const::F64(_) => qwc_lir::FloatKind::F64,
								_ => return false,
							},
						);
						one.is_some_and(|one| same_value(Value::Const(one), Value::Const(c)))
					})
				};
				match op {
					FloatArithmeticOp::Mul | FloatArithmeticOp::Div if is(rhs, 1) => Some(Res::Is(lhs)),
					FloatArithmeticOp::Mul if is(lhs, 1) => Some(Res::Is(rhs)),
					FloatArithmeticOp::Sub if is(rhs, 0) => Some(Res::Is(lhs)),
					_ => None,
				}
			}
			Expr::FloatCondition {
				op,
				flg,
				kind,
				lhs,
				rhs,
			} => {
				let (Value::Const(a), Value::Const(b)) = (lhs, rhs) else {
					return None;
				};
				let ty = result_type(cre, expr);
				consts::each(
					cre,
					kind,
					|_| ty,
					[a, b],
					|it| consts::float_condition(op, flg, it),
				)
				.map(constant)
			}
			Expr::FloatUnary { op, kind, val } => {
				let Value::Const(c) = val else {
					return match self.def(val) {
						Some(&Expr::FloatUnary {
							op: before, val, ..
						}) if op == before && op == qwc_lir::FloatUnaryOp::Neg => Some(Res::Is(val)),
						_ => None,
					};
				};
				consts::each(
					cre,
					kind,
					|_| Some(kind),
					[c],
					|[c]| consts::float_unary(op, c),
				)
				.map(constant)
			}
			Expr::IntToFloatCast { kind, val, signed } => match (val, cre.get(kind).kind) {
				(Value::Const(c), TypeKind::Float(to)) => consts::int_to_float(c, signed, to).map(constant),
				_ => None,
			},
			Expr::FloatToIntCast { kind, val, signed } => match (val, cre.get(kind).kind) {
				(Value::Const(c), TypeKind::Int(bits, _)) => {
					consts::float_to_int(c, signed, bits.get() as u16).map(constant)
				}
				_ => None,
			},
			Expr::FloatCast { kind, val } => match (val, cre.get(kind).kind) {
				(Value::Const(c), TypeKind::Float(to)) => consts::float_cast(c, to).map(constant),
				_ if self.is(cre, val, kind) => Some(Res::Is(val)),
				_ => None,
			},

			Expr::Select {
				cond,
				then_val,
				else_val,
				kind,
			} => {
				if same_value(then_val, else_val) {
					return Some(Res::Is(then_val));
				}
				let answer = |val: Value| match val {
					Value::Const(c) => match consts::scalar(cre, c, crate::fun::bool_type(cre)?) {
						Const::Bool(val) => Some(val),
						_ => None,
					},
					_ => None,
				};
				if let Some(cond) = answer(cond) {
					return Some(Res::Is(if cond { then_val } else { else_val }));
				}
				if !matches!(cre.get(kind).kind, TypeKind::Bool) {
					return None;
				}
				let logic = |op, rhs| {
					Some(Res::Expr(Expr::IntLogic {
						op,
						kind,
						lhs: cond,
						rhs,
					}))
				};
				match (answer(then_val), answer(else_val)) {
					(Some(true), Some(false)) => Some(Res::Is(cond)),
					(Some(false), Some(true)) => Some(Res::Expr(Expr::IntUnary {
						op: IntUnaryOp::Not,
						kind,
						val: cond,
					})),
					(Some(true), None) => logic(IntLogicOp::Or, else_val),
					(None, Some(false)) => logic(IntLogicOp::And, then_val),
					_ => None,
				}
			}

			Expr::HeapLoad {
				target,
				kind,
				volatile: false,
			} => self.known_memory(cre, target, kind).map(constant),

			Expr::Construct { kind, args } => {
				let args = list(cre, args);
				if matches!(cre.get(kind).kind, TypeKind::Unit) || args.is_empty() {
					return None;
				}
				let tys = parts(cre, kind)?;
				if let Some(c) = consts::whole(cre, kind, &args) {
					return Some(constant(c));
				}
				let from = |idx: usize| match self.def(args[idx]) {
					Some(&Expr::Extract { val, idx: at, .. }) if at as usize == idx => Some(val),
					_ => None,
				};
				if let Some(whole) = from(0)
					&& self.is(cre, whole, kind)
					&& tys.len() == args.len()
					&& (1..args.len()).all(|idx| from(idx) == Some(whole))
				{
					return Some(Res::Is(whole));
				}
				self.lanes_of_one(cre, kind, &args)
			}
			Expr::Extract { kind, val, idx } => {
				if let Value::Const(c) = val {
					return consts::part(cre, c, kind, idx).map(constant);
				}
				match *self.def(val)? {
					Expr::Construct { args, .. } => {
						list(cre, args).get(idx as usize).map(|&val| Res::Is(val))
					}
					Expr::Shuffle { lhs, rhs, mask, .. } => {
						let len = parts(cre, self.ty(lhs).or_else(|| self.ty(rhs))?)?.len() as u32;
						let idx = mask[idx as usize] as u32;
						let (val, idx) = if idx < len {
							(lhs, idx)
						} else {
							(rhs, idx - len)
						};
						Some(Res::Expr(Expr::Extract { kind, val, idx }))
					}
					_ => None,
				}
			}
			Expr::Shuffle {
				kind,
				lhs,
				rhs,
				mask,
				len,
			} => {
				let mask = &mask[..len as usize];
				if self.is(cre, lhs, kind) && mask.iter().enumerate().all(|(at, &it)| at == it as usize) {
					return Some(Res::Is(lhs));
				}
				let (Value::Const(a), Value::Const(b)) = (lhs, rhs) else {
					return None;
				};
				let elem = parts(cre, kind)?[0];
				let count = |c| match c {
					Const::Struct { rng, .. } => Some(rng.count()),
					Const::Zero(ty) => Some(parts(cre, ty)?.len() as u32),
					_ => None,
				};
				let half = count(a)?;
				let lanes: Option<Vec<Value>> = (mask.iter())
					.map(|&it| {
						let it = it as u32;
						let lane = match it < half {
							true => consts::part(cre, a, elem, it),
							false => consts::part(cre, b, elem, it - half),
						};
						lane.map(Value::Const)
					})
					.collect();
				consts::whole(cre, kind, &lanes?).map(constant)
			}
			Expr::Math {
				op: MathOp::Bitcast,
				kind,
				args,
			} => {
				let val = list(cre, args)[0];
				self.is(cre, val, kind).then_some(Res::Is(val))
			}
			_ => None,
		}
	}
}
