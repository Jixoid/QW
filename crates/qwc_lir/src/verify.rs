// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use rustc_hash::FxHashMap;

use crate::{
	AtomicOp, Block, BlokId, Const, ExplicitLayout, Expr, IntArithmeticFlg, Inst, Krate, Merge,
	StructRule, SymbId, SymbolKind, Terminator, TypeId, TypeKind, TypeRng, Value,
};


/// What is known about the type of a value.
#[derive(Debug, Copy, Clone, PartialEq)]
enum Ty {
	Is(TypeId),
	/// An address of a `to`.
	Address {
		space: Option<u16>,
		to: TypeId,
		rule: StructRule,
	},
	Int(u32),
	Float(u32),
	/// The answer of a comparison of this many lanes.
	Bool(u32),
	Unit,
	Unknown,
}


/// Checks that a crate is well formed, and gives the faults it finds: a value has the type its use
/// takes, it is defined once and before it is used, calls fit their functions, and the blocks of a
/// function lead only to each other.
///
/// `typed` says that an address may only be used as what it points to, as in SPIR-V.
pub fn verify(cre: &Krate, typed: bool) -> Vec<String> {
	let mut faults = vec![];
	for (at, symb) in cre.symbols().enumerate() {
		let SymbolKind::Function { entry, blocks } = symb.kind else {
			continue;
		};
		if blocks.range().is_empty() {
			continue;
		}
		let TypeKind::Fun { args, ret } = cre.get(symb.ety).kind else {
			faults.push(format!("{}: not of a function type", cre.sym_str(symb.name)));
			continue;
		};
		let mut fun = Fun {
			cre,
			typed,
			params: cre.extra_get(args).collect(),
			ret,
			ids: cre.extra_get(blocks).collect(),
			index: FxHashMap::default(),
			vals: FxHashMap::default(),
			faults: vec![],
		};
		fun.check(entry);
		let name = cre.sym_str(symb.name);
		faults.extend((fun.faults.iter()).map(|fault| format!("{name} (@{at}): {fault}")));
	}
	faults
}


struct Fun<'a> {
	cre: &'a Krate,
	typed: bool,
	params: Vec<TypeId>,
	ret: TypeId,
	ids: Vec<BlokId>,
	index: FxHashMap<BlokId, usize>,
	/// The type of each value, with the block and the place in it where it is defined.
	vals: FxHashMap<u32, (Ty, usize, usize)>,
	faults: Vec<String>,
}

impl Fun<'_> {
	fn check(&mut self, entry: BlokId) {
		self.index = (self.ids.iter().enumerate())
			.map(|(at, &id)| (id, at))
			.collect();
		if self.index.get(&entry) != Some(&0) {
			self.fault("the entry is not the first block".into());
			return;
		}
		let cre = self.cre;
		let blocks: Vec<&Block> = self.ids.iter().map(|&id| cre.get(id)).collect();

		for (at, block) in blocks.iter().enumerate() {
			for (pos, id) in cre.extra_get(block.insts).enumerate() {
				let inst = cre.get(id);
				if inst.dest.is_some() != inst.kind.have_result() {
					self.fault(format!("#{at}: {:?} and its result do not fit", inst.kind));
				}
				if let Some(dest) = inst.dest
					&& (self.vals)
						.insert(dest.get(), (Ty::Unknown, at, pos))
						.is_some()
				{
					self.fault(format!("%{} is defined twice", dest.get()));
				}
			}
		}

		let mut next = vec![vec![]; blocks.len()];
		for (at, block) in blocks.iter().enumerate() {
			let to = match block.term {
				Terminator::Jump(to) => vec![to],
				Terminator::Branch {
					then_bb, else_bb, ..
				} => vec![then_bb, else_bb],
				_ => vec![],
			};
			let merges = match block.merge {
				Some(Merge::Selection { merge_bb }) => vec![merge_bb],
				Some(Merge::Loop {
					merge_bb,
					continue_bb,
				}) => vec![merge_bb, continue_bb],
				None => vec![],
			};
			for &id in to.iter().chain(&merges) {
				if !self.index.contains_key(&id) {
					self.fault(format!("#{at} leads out of the function"));
					return;
				}
			}
			next[at] = to.iter().map(|id| self.index[id]).collect();
		}

		let doms = Doms::new(&next);
		for &at in &doms.order {
			for (pos, id) in cre.extra_get(blocks[at].insts).enumerate() {
				self.inst(cre.get(id), at, pos, &doms);
			}
			let end = usize::MAX;
			match blocks[at].term {
				Terminator::Branch { cond, .. } => {
					self.used(cond, at, end, &doms);
					let ty = self.ty(cond);
					if !matches!(ty, Ty::Bool(1) | Ty::Unknown) && !self.is_bool(ty) {
						self.fault(format!("#{at} branches on {}", self.show(ty)));
					}
				}
				Terminator::Return(Some(val)) => {
					self.used(val, at, end, &doms);
					self.expect(val, self.ret, &format!("the return in #{at}"));
				}
				Terminator::Return(None) if !matches!(self.kind(self.ret), TypeKind::Unit) => {
					self.fault(format!("#{at} returns nothing"));
				}
				_ => {}
			}
		}
	}

	fn fault(&mut self, text: String) {
		self.faults.push(text);
	}

	fn kind(&self, ty: TypeId) -> TypeKind {
		self.cre.get(ty).kind
	}

	fn is_bool(&self, ty: Ty) -> bool {
		matches!(ty, Ty::Is(id) if matches!(self.kind(id), TypeKind::Bool))
	}

	fn used(&mut self, val: Value, at: usize, pos: usize, doms: &Doms) {
		match val {
			Value::SSA(ssa) => match self.vals.get(&ssa.get()) {
				None => self.fault(format!("%{} is used but not defined", ssa.get())),
				Some(&(_, block, def)) => {
					let before = match block == at {
						true => def < pos,
						false => doms.dominates(block, at),
					};
					if !before {
						self.fault(format!("%{} is used in #{at} before it is defined", ssa.get()));
					}
				}
			},
			Value::Param(idx) if idx as usize >= self.params.len() => {
				self.fault(format!("there is no parameter {idx}"));
			}
			_ => {}
		}
	}

	fn ty(&self, val: Value) -> Ty {
		match val {
			Value::SSA(ssa) => self.vals.get(&ssa.get()).map_or(Ty::Unknown, |it| it.0),
			Value::Param(idx) => (self.params.get(idx as usize)).map_or(Ty::Unknown, |&ty| Ty::Is(ty)),
			Value::GlobalRef(id) => {
				let symb = self.cre.get(id);
				match symb.kind {
					// A backend puts it where its target keeps such variables.
					SymbolKind::Variable { .. } => Ty::Address {
						space: None,
						to: symb.ety,
						rule: StructRule::NATURAL,
					},
					_ => Ty::Unknown,
				}
			}
			Value::Const(cons) => match cons {
				Const::Unit => Ty::Unit,
				Const::Bool(_) => Ty::Bool(1),
				Const::Int { bits, .. } => Ty::Int(bits as u32),
				Const::F16(_) => Ty::Float(16),
				Const::F32(_) => Ty::Float(32),
				Const::F64(_) => Ty::Float(64),
				Const::F128(_) => Ty::Float(128),
				Const::Struct { kind, .. } | Const::Zero(kind) => Ty::Is(kind),
				Const::Array { .. } | Const::Str(_) => Ty::Unknown,
			},
		}
	}

	fn fits(&self, have: Ty, want: TypeId) -> bool {
		let kind = self.kind(want);
		match have {
			Ty::Unknown => true,
			Ty::Is(have) => self.same(have, want),
			Ty::Unit => matches!(kind, TypeKind::Unit) || self.cre.get(want).layout.is_zst(),
			Ty::Int(bits) => matches!(kind, TypeKind::Int(want, _) if want.get() == bits),
			Ty::Float(bits) => {
				use crate::FloatKind as F;
				matches!(
					(kind, bits),
					(TypeKind::Float(F::F16 | F::BF16), 16)
						| (TypeKind::Float(F::F32), 32)
						| (TypeKind::Float(F::F64), 64)
						| (TypeKind::Float(F::F128), 128)
				)
			}
			Ty::Bool(lanes) => match kind {
				TypeKind::Bool => lanes == 1,
				TypeKind::Vector(elem, len) => {
					len == lanes && matches!(self.kind(elem), TypeKind::Bool)
				}
				_ => false,
			},
			Ty::Address { space, to, rule } => match kind {
				TypeKind::Ptr {
					space: want,
					pointee,
					rule: want_rule,
				} => {
					space.is_none_or(|space| space == want)
						&& (rule == want_rule || pointee.is_none())
						&& pointee.is_none_or(|want| !self.typed || self.same(to, want))
				}
				_ => false,
			},
		}
	}

	/// Whether the types are one. A struct is only the same as itself.
	fn same(&self, a: TypeId, b: TypeId) -> bool {
		if a == b {
			return true;
		}
		match (self.kind(a), self.kind(b)) {
			(TypeKind::Array(a, n), TypeKind::Array(b, m)) => n == m && self.same(a, b),
			(TypeKind::Vector(a, n), TypeKind::Vector(b, m)) => n == m && self.same(a, b),
			(TypeKind::Matrix { col: a, cols: n }, TypeKind::Matrix { col: b, cols: m }) => {
				n == m && self.same(a, b)
			}
			(
				TypeKind::Slice(a) | TypeKind::RuntimeArray(a),
				TypeKind::Slice(b) | TypeKind::RuntimeArray(b),
			) => self.same(a, b),
			(
				TypeKind::Ptr {
					space: s,
					pointee: a,
					rule: r,
				},
				TypeKind::Ptr {
					space: t,
					pointee: b,
					rule: q,
				},
			) => {
				let to = match (a, b) {
					(Some(a), Some(b)) if self.typed => self.same(a, b),
					_ => true,
				};
				s == t && r == q && to
			}
			(TypeKind::Struct(..), TypeKind::Struct(..)) => !self.typed && self.same_fields(a, b),
			(TypeKind::Fun { .. }, TypeKind::Fun { .. }) => true,
			(a, b) => a == b,
		}
	}

	fn same_fields(&self, a: TypeId, b: TypeId) -> bool {
		let (TypeKind::Struct(a, _), TypeKind::Struct(b, _)) = (self.kind(a), self.kind(b)) else {
			return false;
		};
		let of = |rng: TypeRng| self.cre.extra_get(rng).collect::<Vec<_>>();
		let (a, b) = (of(a), of(b));
		a.len() == b.len() && (a.iter().zip(&b)).all(|(&a, &b)| self.same(a, b))
	}

	fn show(&self, ty: Ty) -> String {
		match ty {
			Ty::Is(id) => self.show_id(id),
			Ty::Address { to, .. } => format!("&{}", self.show_id(to)),
			ty => format!("{ty:?}"),
		}
	}

	fn show_id(&self, id: TypeId) -> String {
		let at = id.idx();
		match self.kind(id) {
			TypeKind::Struct(rng, _) => {
				let fields: Vec<_> = (self.cre.extra_get(rng)).map(|f| f.idx()).collect();
				format!("struct ${at} {fields:?}")
			}
			TypeKind::Array(elem, len) => format!("[{}; {len}]", self.show_id(elem)),
			TypeKind::Ptr {
				space,
				pointee: Some(to),
				rule,
			} => format!("ptr({space}, {}, {:?})", self.show_id(to), rule.rule),
			kind => format!("${at} {kind:?}"),
		}
	}

	fn expect(&mut self, val: Value, want: TypeId, what: &str) {
		let have = self.ty(val);
		if !self.fits(have, want) {
			let (have, want) = (self.show(have), self.show_id(want));
			self.fault(format!("{what} takes {want}, not {have} ({val:?})"));
		}
	}

	/// The type of an access through `target` is the one it points to.
	fn access(&mut self, target: Value, kind: TypeId, what: &str) {
		let to = match self.ty(target) {
			Ty::Address { to, .. } => to,
			Ty::Is(id) => match self.kind(id) {
				TypeKind::Ptr {
					pointee: Some(to), ..
				} => to,
				TypeKind::Ptr { pointee: None, .. } => return,
				_ => return self.fault(format!("{what} goes through {}", self.show_id(id))),
			},
			Ty::Unknown => return,
			ty => return self.fault(format!("{what} goes through {}", self.show(ty))),
		};
		if self.typed && !self.same(to, kind) {
			let (to, kind) = (self.show_id(to), self.show_id(kind));
			self.fault(format!("{what} takes {kind} from an address of {to}"));
		}
	}

	fn space_of(&self, target: Value) -> Option<u16> {
		match self.ty(target) {
			Ty::Address { space, .. } => space,
			Ty::Is(id) => match self.kind(id) {
				TypeKind::Ptr { space, .. } => Some(space),
				_ => None,
			},
			_ => None,
		}
	}

	fn part_rule(&self, target: Value, parent: TypeId, part: TypeId) -> StructRule {
		let rule = match self.ty(target) {
			Ty::Address { rule, .. } => rule,
			Ty::Is(id) => match self.kind(id) {
				TypeKind::Ptr { rule, .. } => rule,
				_ => StructRule::NATURAL,
			},
			_ => StructRule::NATURAL,
		};
		ExplicitLayout { cre: self.cre }.part(rule, parent, part)
	}

	fn lanes(&self, kind: TypeId) -> u32 {
		match self.kind(kind) {
			TypeKind::Vector(_, len) => len,
			_ => 1,
		}
	}

	fn call(&mut self, args: crate::ValueRng, fn_ty: TypeId, what: &str) -> Ty {
		let TypeKind::Fun { args: params, ret } = self.kind(fn_ty) else {
			self.fault(format!("{what} calls what is no function"));
			return Ty::Unknown;
		};
		let params: Vec<_> = self.cre.extra_get(params).collect();
		let args: Vec<_> = self.cre.extra_get(args).collect();
		if params.len() != args.len() {
			self.fault(format!("{what} gives {} of {} arguments", args.len(), params.len()));
		}
		for (idx, (arg, param)) in args.into_iter().zip(params).enumerate() {
			self.expect(*self.cre.get(arg), param, &format!("argument {idx} of {what}"));
		}
		Ty::Is(ret)
	}

	fn name(&self, id: SymbId) -> &str {
		self.cre.sym_str(self.cre.get(id).name)
	}

	fn inst(&mut self, inst: &Inst, at: usize, pos: usize, doms: &Doms) {
		let mut used = vec![];
		inst.kind.for_each_value(self.cre, |val| used.push(val));
		for val in used {
			self.used(val, at, pos, doms);
		}

		let dest = inst.dest.map_or(String::new(), |ssa| format!("%{} ", ssa.get()));
		let what = |op: &str| format!("{dest}{op} in #{at}");
		let ty = match inst.kind {
			Expr::StackAlloca { kind } => Ty::Address {
				space: None,
				to: kind,
				rule: StructRule::NATURAL,
			},
			Expr::HeapStore {
				target,
				kind,
				value,
				..
			} => {
				self.access(target, kind, &what("the store"));
				self.expect(value, kind, &what("the store"));
				Ty::Unit
			}
			Expr::HeapLoad { target, kind, .. } => {
				self.access(target, kind, &what("the load"));
				Ty::Is(kind)
			}
			Expr::Gep { target, kind, idx } => {
				self.access(target, kind, &what("the field address"));
				let part = match self.kind(kind) {
					TypeKind::Struct(rng, _) => self.cre.extra_get(rng).nth(idx as usize),
					TypeKind::Array(elem, _)
					| TypeKind::Vector(elem, _)
					| TypeKind::Slice(elem)
					| TypeKind::RuntimeArray(elem) => Some(elem),
					TypeKind::Matrix { col, .. } => Some(col),
					_ => None,
				};
				match part {
					Some(to) => Ty::Address {
						space: self.space_of(target),
						to,
						rule: self.part_rule(target, kind, to),
					},
					None => {
						let kind = self.show_id(kind);
						self.fault(format!("{}: {kind} has no part {idx}", what("the field address")));
						Ty::Unknown
					}
				}
			}
			Expr::GepDyn { target, kind, .. } => Ty::Address {
				space: self.space_of(target),
				to: kind,
				rule: self.part_rule(target, kind, kind),
			},
			Expr::Call { callee, args } => match callee {
				Value::GlobalRef(id) => {
					let name = what(&format!("the call of {}", self.name(id)));
					self.call(args, self.cre.get(id).ety, &name)
				}
				_ => {
					self.fault(format!("{} is of no known function", what("the call")));
					Ty::Unknown
				}
			},
			Expr::CallIndirect { fn_ty, args, .. } => self.call(args, fn_ty, &what("the call")),
			Expr::Select {
				then_val,
				else_val,
				kind,
				..
			} => {
				self.expect(then_val, kind, &what("the select"));
				self.expect(else_val, kind, &what("the select"));
				Ty::Is(kind)
			}
			Expr::IntArithmetic {
				flg,
				kind,
				lhs,
				rhs,
				..
			} => {
				self.expect(lhs, kind, &what("the arithmetic"));
				self.expect(rhs, kind, &what("the arithmetic"));
				match flg {
					IntArithmeticFlg::Checked => Ty::Unknown,
					_ => Ty::Is(kind),
				}
			}
			Expr::FloatArithmetic { kind, lhs, rhs, .. } | Expr::IntLogic { kind, lhs, rhs, .. } => {
				self.expect(lhs, kind, &what("the operation"));
				if !matches!(
					inst.kind,
					Expr::IntLogic {
						op: crate::IntLogicOp::Shl | crate::IntLogicOp::Shr,
						..
					}
				) {
					self.expect(rhs, kind, &what("the operation"));
				}
				Ty::Is(kind)
			}
			Expr::IntCondition { kind, lhs, rhs, .. } | Expr::FloatCondition { kind, lhs, rhs, .. } => {
				self.expect(lhs, kind, &what("the comparison"));
				self.expect(rhs, kind, &what("the comparison"));
				Ty::Bool(self.lanes(kind))
			}
			Expr::IntUnary { kind, val, .. } | Expr::FloatUnary { kind, val, .. } => {
				self.expect(val, kind, &what("the operation"));
				Ty::Is(kind)
			}
			Expr::NonUniform { kind, val } => {
				self.expect(val, kind, &what("the mark"));
				Ty::Is(kind)
			}
			Expr::Syscall { ret, .. } => Ty::Is(ret),
			Expr::Atomic { op, kind, ptr, .. } => {
				self.access(ptr, kind, &what("the atomic operation"));
				match op {
					AtomicOp::CompareExchange => Ty::Unknown,
					_ => Ty::Is(kind),
				}
			}
			Expr::Simd { ret_ty, .. } => Ty::Is(ret_ty),
			Expr::Construct { kind, args } => {
				let parts: Vec<TypeId> = match self.kind(kind) {
					TypeKind::Struct(fields, _) => self.cre.extra_get(fields).collect(),
					TypeKind::Array(elem, len) => vec![elem; len as usize],
					TypeKind::Vector(elem, len) => vec![elem; len as usize],
					TypeKind::Matrix { col, cols } => vec![col; cols as usize],
					_ => vec![],
				};
				if parts.len() != args.count() as usize {
					let (kind, count) = (self.show_id(kind), args.count());
					self.fault(format!("{}: {count} parts for {kind}", what("the value")));
				}
				let vals: Vec<Value> = self.cre.extra_get(args).map(|id| *self.cre.get(id)).collect();
				for (val, part) in vals.into_iter().zip(parts) {
					self.expect(val, part, &what("the value"));
				}
				Ty::Is(kind)
			}
			Expr::ReadBuiltin { kind, .. }
			| Expr::Texture { kind, .. }
			| Expr::Subgroup { kind, .. }
			| Expr::ArrayLength { kind, .. }
			| Expr::IntCast { kind, .. }
			| Expr::IntToPtr { kind, .. }
			| Expr::FloatCast { kind, .. }
			| Expr::IntToFloatCast { kind, .. }
			| Expr::FloatToIntCast { kind, .. }
			| Expr::Extract { kind, .. }
			| Expr::Shuffle { kind, .. }
			| Expr::Math { kind, .. } => Ty::Is(kind),
			Expr::Demote | Expr::Barrier(_) | Expr::AtomicFence(_) => Ty::Unit,
		};
		if let Some(dest) = inst.dest {
			self.vals.insert(dest.get(), (ty, at, pos));
		}
	}
}


/// Which blocks every way to a block goes through.
struct Doms {
	/// The blocks that can be reached, each after the ones that dominate it.
	order: Vec<usize>,
	/// The closest dominator of each block; its own for the entry.
	above: Vec<Option<usize>>,
	rank: Vec<usize>,
}

impl Doms {
	fn new(next: &[Vec<usize>]) -> Self {
		let mut seen = vec![false; next.len()];
		let mut order = vec![];
		let mut stack = vec![(0, 0)];
		seen[0] = true;
		while let Some((at, step)) = stack.pop() {
			match next[at].get(step) {
				Some(&to) => {
					stack.push((at, step + 1));
					if !std::mem::replace(&mut seen[to], true) {
						stack.push((to, 0));
					}
				}
				None => order.push(at),
			}
		}
		order.reverse();

		let mut rank = vec![usize::MAX; next.len()];
		for (pos, &at) in order.iter().enumerate() {
			rank[at] = pos;
		}
		let mut before = vec![vec![]; next.len()];
		for &at in &order {
			for &to in &next[at] {
				before[to].push(at);
			}
		}
		let mut this = Self {
			order,
			above: vec![None; next.len()],
			rank,
		};
		this.above[0] = Some(0);
		let mut changed = true;
		while changed {
			changed = false;
			for pos in 1..this.order.len() {
				let at = this.order[pos];
				let known = before[at].iter().filter(|&&it| this.above[it].is_some());
				let above = known.copied().reduce(|a, b| this.meet(a, b));
				if this.above[at] != above {
					this.above[at] = above;
					changed = true;
				}
			}
		}
		this
	}

	fn meet(&self, mut a: usize, mut b: usize) -> usize {
		while a != b {
			while self.rank[a] > self.rank[b] {
				a = self.above[a].unwrap();
			}
			while self.rank[b] > self.rank[a] {
				b = self.above[b].unwrap();
			}
		}
		a
	}

	fn dominates(&self, a: usize, b: usize) -> bool {
		if self.rank[a] == usize::MAX {
			return false;
		}
		let mut at = b;
		while self.rank[at] > self.rank[a] {
			at = self.above[at].unwrap();
		}
		at == a
	}
}
