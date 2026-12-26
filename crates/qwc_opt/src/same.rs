// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir::{
	Const, Doms, Expr, IntArithmeticOp, IntConditionOp, IntLogicOp, IntUnaryOp, Krate, SSA, TexOp,
	TypeKind, Value,
};
use qwc_target::GpuAddrSpace;
use rustc_apfloat::Float;
use rustc_hash::FxHashMap;

use crate::{
	dead::{defs, variable_of},
	fun::{Fun, Subst, Term, list},
	vars::children,
};


/// Puts one instruction in place of those that give the same value, and keeps what was read from
/// memory while nothing can have changed it.
pub fn merge(cre: &mut Krate, fun: &mut Fun, typed: bool) -> bool {
	let doms = Doms::new(&fun.next());
	let before = fun.before();
	let below = children(&doms);
	let made = defs(fun);
	let phis: FxHashMap<SSA, qwc_lir::TypeId> = (fun.blocks.iter().flat_map(|blk| &blk.phis))
		.map(|phi| (phi.dest, phi.kind))
		.collect();
	let facts = Facts {
		params: fun.params.clone(),
		made,
		phis,
		typed,
	};

	let mut subst = Subst::default();
	let mut changed = false;
	// What is known at the end of a block holds in those below it; what memory holds only does if there
	// is no other way there.
	let mut stack = vec![(
		0,
		FxHashMap::<Vec<u64>, Value>::default(),
		Memory::default(),
		Subst::default(),
	)];
	while let Some((at, mut known, mut memory, mut answers)) = stack.pop() {
		if at != 0 && (before[at].len() != 1 || doms.above[at] != Some(before[at][0])) {
			memory = Memory::default();
		}
		if let [from] = before[at][..]
			&& let Term::Branch { cond, yes, no } = fun.blocks[from].term
			&& yes != no
		{
			facts.answer(cre, &known, &mut answers, subst.of(cond), at == yes);
		}
		let mut insts = std::mem::take(&mut fun.blocks[at].insts);
		insts.retain_mut(|inst| {
			inst.kind.map_values(cre, |val| {
				let old = subst.of(val);
				let new = answers.of(old);
				changed |= new != old;
				new
			});
			let pure = facts.is_pure(cre, &inst.kind);
			let old = match inst.kind {
				Expr::HeapLoad {
					target,
					kind,
					volatile: false,
				} if !pure => memory.read(cre, target, kind),
				_ if pure => known.get(&key(cre, &inst.kind)).copied(),
				_ => None,
			};
			if let Some(old) = old {
				subst.0.insert(inst.dest.unwrap(), old);
				changed = true;
				return false;
			}
			if pure {
				known.insert(key(cre, &inst.kind), inst.dest.unwrap().into());
			}
			match inst.kind {
				Expr::HeapLoad {
					target,
					kind,
					volatile: false,
				} if !pure => memory.know(cre, target, kind, inst.dest.unwrap().into()),
				Expr::HeapStore {
					target,
					kind,
					value,
					volatile: false,
				} => {
					if memory
						.read(cre, target, kind)
						.is_some_and(|old| crate::fold::same_value(old, value))
					{
						changed = true;
						return false;
					}
					memory.forget(|other| facts.may_be_same(cre, target, other));
					memory.know(cre, target, kind, value);
				}
				Expr::HeapStore { .. }
				| Expr::Call { .. }
				| Expr::CallIndirect { .. }
				| Expr::Syscall { .. }
				| Expr::Barrier(_)
				| Expr::AtomicFence(_)
				| Expr::Atomic { .. } => memory = Memory::default(),
				Expr::Simd { .. } if inst.dest.is_none() => memory = Memory::default(),
				_ => {}
			}
			true
		});
		fun.blocks[at].insts = insts;
		if !answers.0.is_empty() {
			let mut new = |val: Value| {
				let old = subst.of(val);
				changed |= answers.of(old) != old;
				answers.of(old)
			};
			fun.blocks[at].term.map_value(&mut new);
			for to in fun.blocks[at].term.next() {
				for phi in &mut fun.blocks[to].phis {
					phi
						.args
						.iter_mut()
						.filter(|it| it.0 == at)
						.for_each(|it| it.1 = new(it.1));
				}
			}
		}
		stack
			.extend((below[at].iter()).map(|&to| (to, known.clone(), memory.clone(), answers.clone())));
	}
	fun.replace(cre, &subst);
	changed
}


#[derive(Clone, Default)]
struct Memory(Vec<(Value, qwc_lir::TypeId, Value)>);

impl Memory {
	fn read(&self, cre: &Krate, from: Value, kind: qwc_lir::TypeId) -> Option<Value> {
		(self.0.iter())
			.find(|it| it.0 == from && crate::fun::same_type(cre, it.1, kind))
			.map(|it| it.2)
	}

	fn know(&mut self, _cre: &Krate, at: Value, kind: qwc_lir::TypeId, val: Value) {
		self.0.push((at, kind, val));
	}

	fn forget(&mut self, changed: impl Fn(Value) -> bool) {
		self.0.retain(|it| !changed(it.0));
	}
}

struct Facts {
	params: Vec<qwc_lir::TypeId>,
	made: FxHashMap<SSA, Expr>,
	phis: FxHashMap<SSA, qwc_lir::TypeId>,
	/// The address space of a pointer says what it points to.
	typed: bool,
}

impl Facts {
	/// Notes that `cond` is `yes`, and what follows from it.
	fn answer(
		&self,
		cre: &Krate,
		known: &FxHashMap<Vec<u64>, Value>,
		out: &mut Subst,
		cond: Value,
		yes: bool,
	) {
		let Value::SSA(ssa) = cond else { return };
		if out.0.contains_key(&ssa) {
			return;
		}
		out.0.insert(ssa, Value::Const(Const::Bool(yes)));
		let logic = |op, val| match self.made.get(&ssa) {
			Some(&Expr::IntLogic {
				op: is, lhs, rhs, ..
			}) if is == op && yes == val => vec![lhs, rhs],
			_ => vec![],
		};
		match self.made.get(&ssa) {
			Some(&Expr::IntUnary {
				op: IntUnaryOp::Not,
				val,
				..
			}) => self.answer(cre, known, out, val, !yes),
			Some(expr @ Expr::IntCondition { .. }) => {
				if let Some(&other) = opposite(expr).and_then(|expr| known.get(&key(cre, &expr))) {
					self.answer(cre, known, out, other, !yes);
				}
			}
			_ => {}
		}
		for val in logic(IntLogicOp::And, true)
			.into_iter()
			.chain(logic(IntLogicOp::Or, false))
		{
			self.answer(cre, known, out, val, yes);
		}
		// The dominators of a choice made with it have both values.
		for (&dest, expr) in &self.made {
			if let Expr::Select {
				cond,
				then_val,
				else_val,
				..
			} = *expr
				&& cond == Value::SSA(ssa)
			{
				out
					.0
					.entry(dest)
					.or_insert(if yes { then_val } else { else_val });
			}
		}
	}

	fn space(&self, cre: &Krate, mut val: Value) -> Option<GpuAddrSpace> {
		if !self.typed {
			return None;
		}
		let kind = loop {
			match val {
				Value::Param(idx) => break self.params[idx as usize],
				Value::GlobalRef(id) => match cre.get(id).kind {
					qwc_lir::SymbolKind::Variable { space, .. } => {
						let own = GpuAddrSpace::from_u16(space);
						return own.map(|it| {
							if it == GpuAddrSpace::Function {
								GpuAddrSpace::Private
							} else {
								it
							}
						});
					}
					_ => return None,
				},
				Value::SSA(ssa) => match self.made.get(&ssa) {
					Some(Expr::StackAlloca { .. }) => return Some(GpuAddrSpace::Function),
					Some(Expr::Gep { target, .. } | Expr::GepDyn { target, .. }) => val = *target,
					Some(
						Expr::IntToPtr { kind, .. }
						| Expr::Select { kind, .. }
						| Expr::HeapLoad { kind, .. }
						| Expr::Extract { kind, .. },
					) => break *kind,
					Some(_) => return None,
					None => break *self.phis.get(&ssa)?,
				},
				Value::Const(_) => return None,
			}
		};
		match cre.get(kind).kind {
			TypeKind::Ptr { space, .. } => GpuAddrSpace::from_u16(space),
			_ => None,
		}
	}

	/// Whether `expr` gives the same value wherever it stands.
	fn is_pure(&self, cre: &Krate, expr: &Expr) -> bool {
		match *expr {
			Expr::HeapLoad {
				target,
				volatile: false,
				..
			} => matches!(
				self.space(cre, target),
				Some(GpuAddrSpace::Uniform | GpuAddrSpace::PushConstant | GpuAddrSpace::UniformConstant)
			),
			Expr::Texture { op, .. } => !matches!(op, TexOp::Load | TexOp::Store),
			Expr::StackAlloca { .. }
			| Expr::Phi { .. }
			| Expr::Atomic { .. }
			| Expr::Subgroup { .. }
			| Expr::Simd { .. }
			| Expr::HeapLoad { .. } => false,
			_ => !crate::dead::has_effect(expr),
		}
	}

	/// Whether writing at `a` may change what is at `b`.
	fn may_be_same(&self, cre: &Krate, a: Value, b: Value) -> bool {
		if a == b {
			return true;
		}
		let (va, vb) = (variable_of(&self.made, a), variable_of(&self.made, b));
		if va.is_some() && vb.is_some() && va != vb {
			return false;
		}
		if let (Some(sa), Some(sb)) = (self.space(cre, a), self.space(cre, b))
			&& sa != sb
		{
			use GpuAddrSpace::*;
			return matches!(
				(sa, sb),
				(StorageBuffer, PhysicalStorageBuffer) | (PhysicalStorageBuffer, StorageBuffer)
			);
		}
		!self.are_apart(a, b)
	}

	/// Whether the ways from one address to `a` and `b` part at different numbers.
	fn are_apart(&self, a: Value, b: Value) -> bool {
		let way = |mut val: Value| {
			let mut way = vec![];
			while let Value::SSA(ssa) = val {
				let (target, idx) = match self.made.get(&ssa) {
					Some(Expr::Gep { target, idx, .. }) => (*target, Some(*idx as u128)),
					Some(Expr::GepDyn { target, idx, .. }) => match idx {
						Value::Const(Const::Int { val, .. }) => (*target, Some(*val)),
						_ => (*target, None),
					},
					_ => break,
				};
				way.push((ssa, idx));
				val = target;
			}
			way.reverse();
			(val, way)
		};
		let ((base_a, a), (base_b, b)) = (way(a), way(b));
		if base_a != base_b || !self.typed {
			return false;
		}
		for (&(a, at_a), &(b, at_b)) in a.iter().zip(&b) {
			if a == b {
				continue;
			}
			match (at_a, at_b) {
				(Some(a), Some(b)) if a == b => {}
				(Some(_), Some(_)) => return true,
				_ => return false,
			}
		}
		false
	}
}


/// The comparison that is true when `expr` is not.
pub fn opposite(expr: &Expr) -> Option<Expr> {
	let Expr::IntCondition {
		op,
		flg2,
		kind,
		lhs,
		rhs,
	} = *expr
	else {
		return None;
	};
	use IntConditionOp::*;
	let op = match op {
		Eq => Ne,
		Ne => Eq,
		Lt => GtEq,
		LtEq => Gt,
		Gt => LtEq,
		GtEq => Lt,
	};
	Some(Expr::IntCondition {
		op,
		flg2,
		kind,
		lhs,
		rhs,
	})
}

/// Equal for instructions that give the same value.
fn key(cre: &Krate, expr: &Expr) -> Vec<u64> {
	let mut out = Vec::with_capacity(8);
	let tag = |out: &mut Vec<u64>, nth: u64, rest: &[u64]| {
		out.push(nth);
		out.extend(rest);
	};
	let ty = |id: qwc_lir::TypeId| id.idx() as u64;
	let mut vals = vec![];
	expr.for_each_value(cre, |val| vals.push(val));
	let mut either_way = false;
	match *expr {
		Expr::Gep { kind, idx, .. } => tag(&mut out, 1, &[ty(kind), idx as u64]),
		Expr::GepDyn { kind, .. } => tag(&mut out, 2, &[ty(kind)]),
		Expr::Select { kind, .. } => tag(&mut out, 3, &[ty(kind)]),
		Expr::IntArithmetic {
			op,
			flg,
			flg2,
			kind,
			..
		} => {
			either_way = matches!(op, IntArithmeticOp::Add | IntArithmeticOp::Mul);
			tag(&mut out, 4, &[op as u64, flg as u64, flg2 as u64, ty(kind)]);
		}
		Expr::IntCondition { op, flg2, kind, .. } => {
			either_way = matches!(op, IntConditionOp::Eq | IntConditionOp::Ne);
			tag(&mut out, 5, &[op as u64, flg2 as u64, ty(kind)]);
		}
		Expr::IntLogic { op, kind, .. } => {
			either_way = !matches!(op, IntLogicOp::Shl | IntLogicOp::Shr);
			tag(&mut out, 6, &[op as u64, ty(kind)]);
		}
		Expr::IntUnary { op, kind, .. } => tag(&mut out, 7, &[op as u64, ty(kind)]),
		Expr::IntCast { kind, signed, .. } => tag(&mut out, 8, &[signed as u64, ty(kind)]),
		Expr::IntToPtr { kind, .. } => tag(&mut out, 9, &[ty(kind)]),
		Expr::FloatArithmetic { op, kind, .. } => tag(&mut out, 10, &[op as u64, ty(kind)]),
		Expr::FloatCondition { op, flg, kind, .. } => {
			tag(&mut out, 11, &[op as u64, flg as u64, ty(kind)])
		}
		Expr::FloatUnary { op, kind, .. } => tag(&mut out, 12, &[op as u64, ty(kind)]),
		Expr::FloatCast { kind, .. } => tag(&mut out, 13, &[ty(kind)]),
		Expr::IntToFloatCast { kind, signed, .. } => tag(&mut out, 14, &[signed as u64, ty(kind)]),
		Expr::FloatToIntCast { kind, signed, .. } => tag(&mut out, 15, &[signed as u64, ty(kind)]),
		Expr::Construct { kind, .. } => tag(&mut out, 16, &[ty(kind)]),
		Expr::Extract { kind, idx, .. } => tag(&mut out, 17, &[ty(kind), idx as u64]),
		Expr::Shuffle {
			kind, mask, len, ..
		} => {
			let mask = mask[..len as usize]
				.iter()
				.fold(len as u64, |sum, &it| sum << 8 | it as u64);
			tag(&mut out, 18, &[ty(kind), mask]);
		}
		Expr::Math { op, kind, .. } => tag(&mut out, 19, &[op as u64, ty(kind)]),
		Expr::Texture { op, kind, .. } => tag(&mut out, 20, &[op as u64, ty(kind)]),
		Expr::NonUniform { kind, .. } => tag(&mut out, 21, &[ty(kind)]),
		Expr::ArrayLength { kind, .. } => tag(&mut out, 22, &[ty(kind)]),
		Expr::ReadBuiltin { builtin, kind } => tag(&mut out, 23, &[builtin as u64, ty(kind)]),
		Expr::HeapLoad { kind, .. } => tag(&mut out, 24, &[ty(kind)]),
		_ => unreachable!("not a pure instruction"),
	}
	let mut keys: Vec<Vec<u64>> = vals.into_iter().map(|val| value_key(cre, val)).collect();
	if either_way {
		keys.sort();
	}
	out.extend(keys.into_iter().flatten());
	out
}

fn value_key(cre: &Krate, val: Value) -> Vec<u64> {
	let bits = |nth: u64, val: u128| vec![nth, val as u64, (val >> 64) as u64];
	match val {
		Value::SSA(ssa) => vec![100, ssa.get() as u64],
		Value::Param(idx) => vec![101, idx as u64],
		Value::GlobalRef(id) => vec![102, id.idx() as u64],
		Value::Const(c) => match c {
			Const::Unit => vec![103],
			Const::Bool(val) => vec![104, val as u64],
			Const::Int { bits: size, val } => {
				let mut key = bits(105, val);
				key.push(size as u64);
				key
			}
			Const::F16(val) => bits(106, val.to_bits()),
			Const::F32(val) => bits(107, val.to_bits()),
			Const::F64(val) => bits(108, val.to_bits()),
			Const::F128(val) => bits(109, val.to_bits()),
			Const::Zero(kind) => vec![110, kind.idx() as u64],
			Const::Str(sid) => vec![111, sid.as_u32() as u64],
			Const::Array { kind, rng } | Const::Struct { kind, rng } => {
				let vals = list(cre, rng);
				let mut key = vec![112, kind.idx() as u64, vals.len() as u64];
				key.extend(vals.into_iter().flat_map(|val| value_key(cre, val)));
				key
			}
		},
	}
}
