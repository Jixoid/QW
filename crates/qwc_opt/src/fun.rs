// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir::{
	self as lir, BlokId, Const, Expr, Inst, Krate, PushOkApi, SSA, SymbId, SymbolKind, TypeId,
	TypeKind, Value, ValueId,
};
use rustc_hash::FxHashMap;


/// A function while it is being changed: blocks are known by their place, and phis are apart from
/// the other instructions.
#[derive(Clone)]
pub struct Fun {
	pub params: Vec<TypeId>,
	pub ret: TypeId,
	/// The first is the entry, which no block leads to.
	pub blocks: Vec<Blk>,
	/// The first number no value has.
	pub next: u32,
}

#[derive(Clone)]
pub struct Blk {
	pub phis: Vec<Phi>,
	pub insts: Vec<Inst>,
	pub term: Term,
	pub merge: Option<Merge>,
}

#[derive(Clone)]
pub struct Phi {
	pub dest: SSA,
	pub kind: TypeId,
	/// The value for each block that leads here.
	pub args: Vec<(usize, Value)>,
}

#[derive(Debug, Copy, Clone, PartialEq)]
pub enum Term {
	Jump(usize),
	Branch { cond: Value, yes: usize, no: usize },
	Return(Option<Value>),
	Unreachable,
	Trap,
}

/// What a block is the head of, in code whose flow has to stay structured.
#[derive(Debug, Copy, Clone, PartialEq)]
pub enum Merge {
	Selection(usize),
	Loop { merge: usize, cont: usize },
}

impl Term {
	pub fn next(&self) -> Vec<usize> {
		match *self {
			Term::Jump(to) => vec![to],
			Term::Branch { yes, no, .. } => vec![yes, no],
			_ => vec![],
		}
	}

	pub fn map_next(&mut self, mut f: impl FnMut(usize) -> usize) {
		match self {
			Term::Jump(to) => *to = f(*to),
			Term::Branch { yes, no, .. } => {
				*yes = f(*yes);
				*no = f(*no);
			}
			_ => {}
		}
	}

	pub fn map_value(&mut self, f: impl FnOnce(Value) -> Value) {
		match self {
			Term::Branch { cond: val, .. } | Term::Return(Some(val)) => *val = f(*val),
			_ => {}
		}
	}

	pub fn value(&self) -> Option<Value> {
		match *self {
			Term::Branch { cond: val, .. } | Term::Return(Some(val)) => Some(val),
			_ => None,
		}
	}
}

impl Merge {
	pub fn targets(&self) -> Vec<usize> {
		match *self {
			Merge::Selection(merge) => vec![merge],
			Merge::Loop { merge, cont } => vec![merge, cont],
		}
	}

	pub fn map(&mut self, mut f: impl FnMut(usize) -> usize) {
		match self {
			Merge::Selection(merge) => *merge = f(*merge),
			Merge::Loop { merge, cont } => {
				*merge = f(*merge);
				*cont = f(*cont);
			}
		}
	}
}

impl Blk {
	pub fn new(term: Term) -> Self {
		Self {
			phis: vec![],
			insts: vec![],
			term,
			merge: None,
		}
	}
}

impl Fun {
	/// The body of `sym`, if it has one.
	pub fn load(cre: &Krate, sym: SymbId) -> Option<Self> {
		let symb = cre.get(sym);
		let SymbolKind::Function { blocks, .. } = symb.kind else {
			return None;
		};
		let TypeKind::Fun { args, ret } = cre.get(symb.ety).kind else {
			return None;
		};
		let ids: Vec<BlokId> = cre.extra_get(blocks).collect();
		if ids.is_empty() {
			return None;
		}
		let index: FxHashMap<_, _> = ids.iter().enumerate().map(|(at, &id)| (id, at)).collect();
		let mut next = 0;
		let blocks = (ids.iter())
			.map(|&id| {
				let blk = cre.get(id);
				let (mut phis, mut insts) = (vec![], vec![]);
				for inst in cre.extra_get(blk.insts).map(|id| *cre.get(id)) {
					next = next.max(inst.dest.map_or(0, |ssa| ssa.get() + 1));
					match inst.kind {
						Expr::Phi { kind, from, args } => phis.push(Phi {
							dest: inst.dest.unwrap(),
							kind,
							args: (cre.extra_get(from).map(|id| index[&id]))
								.zip(cre.extra_get(args).map(|id| *cre.get(id)))
								.collect(),
						}),
						_ => insts.push(inst),
					}
				}
				Blk {
					phis,
					insts,
					term: match blk.term {
						lir::Terminator::Jump(to) => Term::Jump(index[&to]),
						lir::Terminator::Branch {
							cond,
							then_bb,
							else_bb,
						} => Term::Branch {
							cond,
							yes: index[&then_bb],
							no: index[&else_bb],
						},
						lir::Terminator::Return(val) => Term::Return(val),
						lir::Terminator::Unreachable => Term::Unreachable,
						lir::Terminator::Trap => Term::Trap,
					},
					merge: blk.merge.map(|merge| match merge {
						lir::Merge::Selection { merge_bb } => Merge::Selection(index[&merge_bb]),
						lir::Merge::Loop {
							merge_bb,
							continue_bb,
						} => Merge::Loop {
							merge: index[&merge_bb],
							cont: index[&continue_bb],
						},
					}),
				}
			})
			.collect();
		let mut fun = Self {
			params: cre.extra_get(args).collect(),
			ret,
			blocks,
			next,
		};
		fun.compact();
		Some(fun)
	}

	/// Makes this the body of `sym`.
	pub fn store(&self, cre: &mut Krate, sym: SymbId) {
		let ids: Vec<BlokId> = (self.blocks.iter())
			.map(|_| {
				lir::Block {
					insts: lir::Rng::empty(),
					term: lir::Terminator::Unreachable,
					merge: None,
				}
				.push(cre)
			})
			.collect();
		for (blk, &id) in self.blocks.iter().zip(&ids) {
			let mut insts: Vec<lir::InstId> = vec![];
			for phi in &blk.phis {
				let from: Vec<_> = phi.args.iter().map(|it| ids[it.0]).collect();
				let args: Vec<_> = phi.args.iter().map(|it| it.1).collect();
				let kind = Expr::Phi {
					kind: phi.kind,
					from: cre.extra(&from),
					args: values(cre, &args),
				};
				let dest = Some(phi.dest);
				insts.push(Inst { kind, dest }.push(cre));
			}
			insts.extend(blk.insts.iter().map(|inst| inst.push(cre)));
			let block = lir::Block {
				insts: cre.extra(&insts),
				term: match blk.term {
					Term::Jump(to) => lir::Terminator::Jump(ids[to]),
					Term::Branch { cond, yes, no } => lir::Terminator::Branch {
						cond,
						then_bb: ids[yes],
						else_bb: ids[no],
					},
					Term::Return(val) => lir::Terminator::Return(val),
					Term::Unreachable => lir::Terminator::Unreachable,
					Term::Trap => lir::Terminator::Trap,
				},
				merge: blk.merge.map(|merge| match merge {
					Merge::Selection(merge) => lir::Merge::Selection {
						merge_bb: ids[merge],
					},
					Merge::Loop { merge, cont } => lir::Merge::Loop {
						merge_bb: ids[merge],
						continue_bb: ids[cont],
					},
				}),
			};
			*cre.get_mut(id) = block;
		}
		cre.get_mut(sym).kind = SymbolKind::Function {
			entry: ids[0],
			blocks: cre.extra(&ids),
		};
	}

	pub fn fresh(&mut self) -> SSA {
		self.next += 1;
		SSA::new(self.next - 1)
	}

	/// The blocks each block leads to.
	pub fn next(&self) -> Vec<Vec<usize>> {
		self.blocks.iter().map(|blk| blk.term.next()).collect()
	}

	/// The blocks that lead to each block.
	pub fn before(&self) -> Vec<Vec<usize>> {
		let mut before = vec![vec![]; self.blocks.len()];
		for (at, blk) in self.blocks.iter().enumerate() {
			for to in blk.term.next() {
				if !before[to].contains(&at) {
					before[to].push(at);
				}
			}
		}
		before
	}

	/// Takes out the blocks the program does not come to, and puts each after the ones that dominate
	/// it. One that is only the end of a construct stays, empty, and so does the way back to the head
	/// of a loop.
	pub fn compact(&mut self) {
		let count = self.blocks.len();
		let mut reached = vec![false; count];
		self.visit(&mut reached, false);
		for at in 0..count {
			if !reached[at] {
				self.blocks[at] = Blk::new(Term::Unreachable);
			}
		}
		for at in 0..count {
			if let Some(Merge::Loop { cont, .. }) = self.blocks[at].merge
				&& !reached[cont]
			{
				self.blocks[cont].term = Term::Jump(at);
			}
		}

		let mut seen = vec![false; count];
		let mut order = self.visit(&mut seen, true);
		for at in order.clone() {
			for to in self.blocks[at].merge.iter().flat_map(Merge::targets) {
				if !std::mem::replace(&mut seen[to], true) {
					order.push(to);
				}
			}
		}

		let mut place = vec![usize::MAX; count];
		for (to, &at) in order.iter().enumerate() {
			place[at] = to;
		}
		let mut old: Vec<_> = std::mem::take(&mut self.blocks)
			.into_iter()
			.map(Some)
			.collect();
		self.blocks = order.iter().map(|&at| old[at].take().unwrap()).collect();
		for blk in &mut self.blocks {
			blk.term.map_next(|at| place[at]);
			if let Some(merge) = &mut blk.merge {
				merge.map(|at| place[at]);
			}
			for phi in &mut blk.phis {
				phi.args.retain_mut(|it| {
					it.0 = place[it.0];
					it.0 != usize::MAX
				});
			}
		}

		let before = self.before();
		for (blk, before) in self.blocks.iter_mut().zip(&before) {
			for phi in &mut blk.phis {
				phi.args.retain(|it| before.contains(&it.0));
				for &from in before {
					if phi.args.iter().all(|it| it.0 != from) {
						phi.args.push((from, Value::Const(Const::Zero(phi.kind))));
					}
				}
			}
		}
	}

	/// The blocks that can be reached, each after the ones that dominate it; `back` counts the way
	/// back to the head of a loop as reached.
	fn visit(&self, seen: &mut [bool], back: bool) -> Vec<usize> {
		let mut order = vec![];
		let mut stack = vec![(0, false)];
		while let Some((at, done)) = stack.pop() {
			if done {
				order.push(at);
				continue;
			}
			if std::mem::replace(&mut seen[at], true) {
				continue;
			}
			stack.push((at, true));
			let blk = &self.blocks[at];
			// The last one is visited first, and so placed last.
			let mut next = blk.term.next();
			if back && let Some(Merge::Loop { cont, .. }) = blk.merge {
				next.push(cont);
			}
			stack.extend(
				(next.into_iter())
					.filter(|&to| !seen[to])
					.map(|to| (to, false)),
			);
		}
		order.reverse();
		order
	}

	/// Splits block `at` before instruction `pos`, and gives the block of the later part, which keeps
	/// what the block leads to.
	pub fn split(&mut self, at: usize, pos: usize) -> usize {
		let to = self.blocks.len();
		let blk = &mut self.blocks[at];
		let mut rest = Blk::new(std::mem::replace(&mut blk.term, Term::Jump(to)));
		rest.insts = blk.insts.split_off(pos);
		// The head of a loop is where the way back leads; a selection starts at the branch.
		if let Some(Merge::Selection(_)) = blk.merge {
			rest.merge = blk.merge.take();
		}
		for next in rest.term.next() {
			self.renamed(next, at, to);
		}
		self.blocks.push(rest);
		to
	}

	/// What came to `blk` from `old` comes from `new`.
	fn renamed(&mut self, blk: usize, old: usize, new: usize) {
		for phi in &mut self.blocks[blk].phis {
			for arg in &mut phi.args {
				if arg.0 == old {
					arg.0 = new;
				}
			}
		}
	}

	/// Replaces every value that is read.
	pub fn map_values(&mut self, cre: &mut Krate, mut f: impl FnMut(Value) -> Value) {
		for blk in &mut self.blocks {
			(blk.phis.iter_mut().flat_map(|phi| &mut phi.args)).for_each(|it| it.1 = f(it.1));
			(blk.insts.iter_mut()).for_each(|inst| inst.kind.map_values(cre, &mut f));
			blk.term.map_value(&mut f);
		}
	}

	pub fn replace(&mut self, cre: &mut Krate, with: &Subst) {
		if !with.0.is_empty() {
			self.map_values(cre, |val| with.of(val));
		}
	}

	pub fn size(&self) -> usize {
		self
			.blocks
			.iter()
			.map(|blk| blk.phis.len() + blk.insts.len() + 1)
			.sum()
	}
}


/// Values that others take the place of.
#[derive(Clone, Default)]
pub struct Subst(pub FxHashMap<SSA, Value>);

impl Subst {
	pub fn of(&self, mut val: Value) -> Value {
		while let Value::SSA(ssa) = val
			&& let Some(&to) = self.0.get(&ssa)
		{
			val = to;
		}
		val
	}
}


pub fn values(cre: &mut Krate, vals: &[Value]) -> lir::ValueRng {
	let ids: Vec<ValueId> = vals.iter().map(|val| val.push(cre)).collect();
	cre.extra(&ids)
}

pub fn list(cre: &Krate, rng: lir::ValueRng) -> Vec<Value> {
	cre.extra_get(rng).map(|id| *cre.get(id)).collect()
}

pub fn same_type(cre: &Krate, a: TypeId, b: TypeId) -> bool {
	a == b || cre.get(a).kind == cre.get(b).kind
}

/// The types of the parts of a `ty`; `None` for a scalar.
pub fn parts(cre: &Krate, ty: TypeId) -> Option<Vec<TypeId>> {
	Some(match cre.get(ty).kind {
		TypeKind::Struct(fields, _) => cre.extra_get(fields).collect(),
		TypeKind::Array(elem, len) => vec![elem; len as usize],
		TypeKind::Vector(elem, len) => vec![elem; len as usize],
		TypeKind::Matrix { col, cols } => vec![col; cols as usize],
		_ => return None,
	})
}

/// The type of what `expr` makes; `None` for addresses and the results of checked arithmetic.
pub fn result_type(cre: &mut Krate, expr: &Expr) -> Option<TypeId> {
	Some(match *expr {
		Expr::IntCondition { kind, .. } | Expr::FloatCondition { kind, .. } => {
			let elem = scalar_type(cre, TypeKind::Bool)?;
			match cre.get(kind).kind {
				TypeKind::Vector(_, len) => scalar_type(cre, TypeKind::Vector(elem, len))?,
				_ => elem,
			}
		}
		Expr::Call {
			callee: Value::GlobalRef(id),
			..
		} => match cre.get(cre.get(id).ety).kind {
			TypeKind::Fun { ret, .. } => ret,
			_ => return None,
		},
		Expr::IntArithmetic {
			flg: lir::IntArithmeticFlg::Checked,
			..
		}
		| Expr::Atomic {
			op: lir::AtomicOp::CompareExchange,
			..
		} => return None,
		Expr::Simd { ret_ty: kind, .. }
		| Expr::HeapLoad { kind, .. }
		| Expr::ReadBuiltin { kind, .. }
		| Expr::Texture { kind, .. }
		| Expr::Atomic { kind, .. }
		| Expr::Subgroup { kind, .. }
		| Expr::NonUniform { kind, .. }
		| Expr::ArrayLength { kind, .. }
		| Expr::Select { kind, .. }
		| Expr::IntArithmetic { kind, .. }
		| Expr::IntLogic { kind, .. }
		| Expr::IntUnary { kind, .. }
		| Expr::IntCast { kind, .. }
		| Expr::IntToPtr { kind, .. }
		| Expr::FloatArithmetic { kind, .. }
		| Expr::FloatUnary { kind, .. }
		| Expr::FloatCast { kind, .. }
		| Expr::IntToFloatCast { kind, .. }
		| Expr::FloatToIntCast { kind, .. }
		| Expr::Construct { kind, .. }
		| Expr::Extract { kind, .. }
		| Expr::Shuffle { kind, .. }
		| Expr::Math { kind, .. } => kind,
		_ => return None,
	})
}

fn scalar_type(cre: &Krate, kind: TypeKind) -> Option<TypeId> {
	cre.type_ids().find(|&id| cre.get(id).kind == kind)
}

pub fn bool_type(cre: &Krate) -> Option<TypeId> {
	scalar_type(cre, TypeKind::Bool)
}
