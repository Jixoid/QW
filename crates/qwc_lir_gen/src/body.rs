// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::borrow::Cow;

use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	Summary,
	msg::{COLUMN_OF_ROW_MAJOR_MATRIX_HAS_NO_ADDRESS, REFERENCE_TO_LAYOUT_X_KEPT_AS_X},
	ret_err,
};
use qwc_lir::{self as lir, PushOkApi, TypeKind, Value};
use qwc_mir::{self as mir, AggregateKind, Operand, Place, Projection, Rvalue, StatementKind};
use qwc_ops as ops;
use qwc_target::DialectOption;
use rustc_hash::FxHashSet;

use crate::{
	Ctx, SymbLow, TypeLow, VariantShape,
	builder::{BlockHandle, FunBuilder, RawMerge, RawTerminator},
};


const UNIT: Value = Value::Const(lir::Const::Unit);


/// Where a local is.
#[derive(Debug, Copy, Clone)]
enum Home {
	/// It has no value to keep.
	Nothing,
	/// Set once and never changed; `None` until then.
	Value(Option<Value>),
	Memory(Value),
}

/// What a place leads to.
#[derive(Debug, Copy, Clone)]
enum At {
	Value(Value),
	Memory(Value),
}


/// Lowers a body, with its drops worked out, to LIR blocks.
pub struct BodyLow<'x, 'h, 'm, 'a> {
	ctx: &'x mut Ctx<'h, 'm, 'a>,
	sum: &'x mut Summary,
	fbld: FunBuilder,
	body: &'x mir::Body,
	homes: Vec<Home>,
	/// Whether a place that is dropped on some paths only still holds its value.
	flags: Vec<(Place, Value)>,
	blocks: Vec<BlockHandle>,
	/// The target is a shader, whose control flow has to be structured.
	shader: bool,
	/// The target has no memory and no branches.
	circuit: bool,
	/// The type of what is returned, and whether a returned pointer has settled its layout.
	ret: (lir::TypeId, bool),
	/// The types of the parameters, for these layouts of what they point to.
	params: Vec<lir::TypeId>,
	/// Where what is being lowered is written.
	span: Span,
}

/// How a walk through the blocks of a circuit ends.
enum Flow {
	Reached,
	Returned(Value),
}

impl<'x, 'h, 'm, 'a> BodyLow<'x, 'h, 'm, 'a> {
	pub fn low(
		ctx: &mut Ctx<'h, 'm, 'a>,
		sum: &mut Summary,
		body: &mir::Body,
		(params, ret): (Vec<lir::TypeId>, lir::TypeId),
	) -> Status<(lir::BlokId, lir::BlokRng, lir::TypeId)> {
		let shader = (ctx.dialect).contains(DialectOption::SPECIFIED_ADDRESS_SPACES);
		let circuit = ctx.dialect.contains(DialectOption::DENY_STACK);
		let mut body = Cow::Borrowed(body);
		if shader && !body.far_jumps.is_empty() {
			body.to_mut().split_far_jumps();
		}
		let is_ret_unit = matches!(ctx.cre.get(ret).kind, TypeKind::Unit);

		let mut it = BodyLow {
			fbld: FunBuilder::new(ctx),
			ctx,
			sum,
			body: &body,
			homes: vec![],
			flags: vec![],
			blocks: vec![],
			shader,
			circuit,
			ret: (ret, false),
			params,
			span: body.span,
		};
		it.make_homes()?;
		if circuit {
			match it.walk(mir::BlockId(0), None)? {
				Flow::Returned(val) => {
					let val = (!is_ret_unit).then_some(val);
					it.fbld.terminate(RawTerminator::Return(val));
				}
				Flow::Reached => it.fbld.terminate(RawTerminator::Unreachable),
			}
		} else {
			it.make_flags();
			it.low_blocks(is_ret_unit)?;
		}
		let ret = it.ret.0;
		let (entry, blocks) = it.fbld.finish(it.ctx.cre);
		Success((entry, blocks, ret))
	}

	fn types(&self) -> &'h mir::Types {
		&self.ctx.mir.types
	}

	fn lir(&mut self, ty: mir::TypeId) -> Status<lir::TypeId> {
		TypeLow::of(self.ctx, self.sum, ty)
	}

	fn is_nothing(&self, ty: mir::TypeId) -> bool {
		matches!(
			self.types().kind(ty),
			mir::TypeKind::Unit | mir::TypeKind::Never
		)
	}


	fn make_homes(&mut self) -> Status<()> {
		let body = self.body;
		let in_memory = self.locals_in_memory();
		for (idx, local) in body.locals.iter().enumerate() {
			let param = (idx < body.param_count as usize).then_some(Value::Param(idx as u32));
			let home = if let Some(global) = local.global {
				let mir::Global::Sym(sym) = global else {
					unreachable!("a template is not lowered")
				};
				Home::Memory(Value::GlobalRef(SymbLow::get(self.ctx, self.sum, sym)?))
			} else if self.is_nothing(local.ty) {
				Home::Nothing
			} else if self.circuit || !in_memory.contains(&(idx as u32)) {
				Home::Value(param)
			} else {
				let ty = self.lir(local.ty)?;
				let slot = self.fbld.build_alloca(ty);
				if let Some(param) = param {
					self.fbld.build_store(slot, ty, param);
				}
				Home::Memory(slot)
			};
			self.homes.push(home);
		}
		Success(())
	}

	/// The locals that are changed, that something points to, or that are too large for a value.
	fn locals_in_memory(&self) -> FxHashSet<u32> {
		let body = self.body;
		let mut memory = FxHashSet::default();
		let mut set = vec![0; body.locals.len()];
		set[..body.param_count as usize].fill(1);

		let direct = |place: &Place| {
			let deref = place.proj.iter().position(|it| *it == Projection::Deref);
			let len = deref.unwrap_or(place.proj.len());
			(place.proj[..len].to_vec(), deref.is_none())
		};
		let read = |memory: &mut FxHashSet<u32>, place: &Place| {
			let (parts, _) = direct(place);
			let in_place =
				|it: &Projection| matches!(it, Projection::Index(_) | Projection::VariantPayload(_));
			if parts.iter().any(in_place) {
				memory.insert(place.local.0);
			}
		};
		let mut write = |memory: &mut FxHashSet<u32>, place: &Place| {
			if place.is_local() {
				set[place.local.0 as usize] += 1;
			} else if direct(place).1 {
				memory.insert(place.local.0);
			}
		};

		for bb in &body.blocks {
			for stmt in &bb.stmts {
				match &stmt.kind {
					StatementKind::Assign { place, rvalue } => {
						write(&mut memory, place);
						read(&mut memory, place);
						if let Some(place) = rvalue.addressed() {
							read(&mut memory, place);
							if direct(place).1 {
								memory.insert(place.local.0);
							}
						}
						if let Rvalue::Reborrow { place, .. } = rvalue {
							read(&mut memory, place);
						}
						rvalue.for_each_operand(|op| {
							if let Some(place) = op.place() {
								read(&mut memory, place);
							}
						});
					}
					StatementKind::Drop { place, .. } if direct(place).1 => {
						memory.insert(place.local.0);
					}
					_ => {}
				}
			}
			if let mir::TerminatorKind::Call {
				dest: Some(dest), ..
			} = &bb.term.kind
			{
				write(&mut memory, dest);
				read(&mut memory, dest);
			}
			bb.term.kind.for_each_operand(|op| {
				if let Some(place) = op.place() {
					read(&mut memory, place);
				}
			});
		}
		for (idx, local) in body.locals.iter().enumerate() {
			// A processor passes a few registers at once; a shader has no other way.
			let limit = if self.shader { usize::MAX } else { 4 };
			if set[idx] != 1 || self.scalars(local.ty).is_none_or(|count| count > limit) {
				memory.insert(idx as u32);
			}
		}
		memory
	}

	/// How many scalars a value of type `ty` is; `None` if it is better kept in memory.
	fn scalars(&self, ty: mir::TypeId) -> Option<usize> {
		let all = |parts: &[mir::TypeId]| parts.iter().map(|&ty| self.scalars(ty)).sum();
		match self.types().kind(ty) {
			mir::TypeKind::Unit | mir::TypeKind::Never => Some(0),
			mir::TypeKind::Variant(_) => None,
			mir::TypeKind::Array(elem, len) if self.shader => {
				Some(self.scalars(*elem)?.saturating_mul(len.known()? as usize))
			}
			mir::TypeKind::Array(..) => None,
			mir::TypeKind::Tuple(parts) => all(parts),
			mir::TypeKind::Struct(it) => match it.role {
				mir::Role::Vector(_) | mir::Role::Matrix(_) | mir::Role::SimdMask(_) => Some(1),
				role if role.is_resource() => Some(1),
				_ => all(&it.fields),
			},
			_ => Some(1),
		}
	}


	fn low_blocks(&mut self, is_ret_unit: bool) -> Status<()> {
		let body = self.body;
		self.blocks.push(BlockHandle(0));
		for _ in 1..body.blocks.len() {
			let bb = self.fbld.create_block();
			self.blocks.push(bb);
		}

		// Each block after those that every way to it goes through, which set what it reads.
		let order = reverse_post_order(body.blocks.len(), |at| {
			let next = body.blocks[at].term.kind.successors();
			next.into_iter().map(|bb| bb.0 as usize).collect()
		});
		let mut reached = vec![false; body.blocks.len()];
		for &at in &order {
			reached[at] = true;
			self.fbld.switch_to(self.blocks[at]);
			self.low_block(&body.blocks[at], is_ret_unit)?;
		}
		for (at, bb) in body.blocks.iter().enumerate() {
			if !reached[at] {
				self.fbld.switch_to(self.blocks[at]);
				// The end of a loop that has no second round is still named by its head.
				self.fbld.terminate(match bb.term.kind {
					mir::TerminatorKind::Goto(to) => RawTerminator::Jump(self.block(to)),
					_ => RawTerminator::Unreachable,
				});
			}
		}
		Success(())
	}

	fn block(&self, id: mir::BlockId) -> BlockHandle {
		self.blocks[id.0 as usize]
	}

	fn low_block(&mut self, bb: &mir::BasicBlock, is_ret_unit: bool) -> Status<()> {
		for stmt in &bb.stmts {
			self.span = stmt.span;
			self.low_stmt(&stmt.kind)?;
		}
		self.span = bb.term.span;

		let term = match &bb.term.kind {
			mir::TerminatorKind::Goto(to) => RawTerminator::Jump(self.block(*to)),
			mir::TerminatorKind::Switch {
				discr,
				then_bb,
				else_bb,
			} => {
				let cond = self.operand(discr)?;
				self.moved(discr);
				RawTerminator::Branch {
					cond,
					then_bb: self.block(*then_bb),
					else_bb: self.block(*else_bb),
				}
			}
			mir::TerminatorKind::Call { target, .. } => {
				self.call(&bb.term.kind)?;
				match target {
					Some(to) => RawTerminator::Jump(self.block(*to)),
					None => RawTerminator::Unreachable,
				}
			}
			mir::TerminatorKind::Return(val) => {
				let val = match val {
					Some(val) if !is_ret_unit => {
						let val = self.operand(val)?;
						self.settle_return(val)?;
						Some(val)
					}
					_ => None,
				};
				RawTerminator::Return(val)
			}
			mir::TerminatorKind::Trap => RawTerminator::Trap,
			mir::TerminatorKind::Unreachable => RawTerminator::Unreachable,
		};
		if let Some(merge) = bb.merge {
			self.fbld.set_merge(match merge {
				mir::MergeInfo::Selection { merge_bb } => RawMerge::Selection {
					merge_bb: self.block(merge_bb),
				},
				mir::MergeInfo::Loop {
					merge_bb,
					continue_bb,
				} => RawMerge::Loop {
					merge_bb: self.block(merge_bb),
					continue_bb: self.block(continue_bb),
				},
			});
		}
		self.fbld.terminate(term);
		Success(())
	}

	/// Works out both ways of every branch from `at` on, up to `stop`, and takes the values of the
	/// right one.
	fn walk(&mut self, mut at: mir::BlockId, stop: Option<mir::BlockId>) -> Status<Flow> {
		let body = self.body;
		loop {
			if Some(at) == stop {
				return Success(Flow::Reached);
			}
			let bb = body.block(at);
			for stmt in &bb.stmts {
				self.low_stmt(&stmt.kind)?;
			}
			match &bb.term.kind {
				mir::TerminatorKind::Goto(to) => {
					assert!(
						!matches!(bb.merge, Some(mir::MergeInfo::Loop { .. })),
						"a circuit has no loops"
					);
					at = *to;
				}
				mir::TerminatorKind::Call { target, .. } => {
					self.call(&bb.term.kind)?;
					match target {
						Some(to) => at = *to,
						None => return Success(Flow::Returned(UNIT)),
					}
				}
				mir::TerminatorKind::Return(val) => {
					let val = match val {
						Some(val) => self.operand(val)?,
						None => UNIT,
					};
					return Success(Flow::Returned(val));
				}
				mir::TerminatorKind::Trap | mir::TerminatorKind::Unreachable => {
					return Success(Flow::Returned(UNIT));
				}
				mir::TerminatorKind::Switch {
					discr,
					then_bb,
					else_bb,
				} => {
					let cond = self.operand(discr)?;
					let Some(mir::MergeInfo::Selection { merge_bb }) = bb.merge else {
						unreachable!("a branch says where its ways meet")
					};
					let before = self.homes.clone();
					let then = self.walk(*then_bb, Some(merge_bb))?;
					let after_then = std::mem::replace(&mut self.homes, before);
					let other = self.walk(*else_bb, Some(merge_bb))?;
					let returned = match (then, other) {
						(Flow::Returned(a), Flow::Returned(b)) => {
							return Success(Flow::Returned(self.choose(cond, a, b)?));
						}
						(Flow::Returned(a), Flow::Reached) => Some((a, true)),
						(Flow::Reached, Flow::Returned(b)) => {
							self.homes = after_then;
							Some((b, false))
						}
						(Flow::Reached, Flow::Reached) => {
							self.choose_homes(cond, after_then)?;
							None
						}
					};
					at = merge_bb;
					if let Some((val, by_then)) = returned {
						let Flow::Returned(rest) = self.walk(at, stop)? else {
							panic!("a circuit cannot return from inside nested branches");
						};
						let (a, b) = if by_then { (val, rest) } else { (rest, val) };
						return Success(Flow::Returned(self.choose(cond, a, b)?));
					}
				}
			}
		}
	}

	fn choose_homes(&mut self, cond: Value, then: Vec<Home>) -> Status<()> {
		for (idx, home) in then.into_iter().enumerate() {
			let (Home::Value(a), Home::Value(b)) = (home, self.homes[idx]) else {
				continue;
			};
			let val = match (a, b) {
				(Some(a), Some(b)) if a != b => {
					let kind = self.lir(self.body.locals[idx].ty)?;
					Some(self.select(kind, cond, a, b))
				}
				_ => a.or(b),
			};
			self.homes[idx] = Home::Value(val);
		}
		Success(())
	}

	/// One of two results of the function.
	fn choose(&mut self, cond: Value, a: Value, b: Value) -> Status<Value> {
		if a == b || matches!(b, UNIT) {
			return Success(a);
		}
		if matches!(a, UNIT) {
			return Success(b);
		}
		let sym = self.body.sym.expect("not a template");
		let mir::SymbolKind::Fun(fun) = &self.ctx.mir.symbol(sym).kind else {
			unreachable!()
		};
		let mir::TypeKind::Fun { ret, .. } = *self.types().kind(fun.sig) else {
			unreachable!()
		};
		let kind = self.lir(ret)?;
		Success(self.select(kind, cond, a, b))
	}


	fn low_stmt(&mut self, stmt: &StatementKind) -> Status<()> {
		match stmt {
			StatementKind::StorageLive(_) | StatementKind::Nop => {}
			StatementKind::StorageDead(local) => self.set_flags(&Place::from_local(*local), false),
			StatementKind::CheckIndex { place, index } => {
				if !self.shader && !self.circuit {
					self.check_index(place, index)?;
				}
			}
			StatementKind::Drop { place, conditional } => {
				self.drop_stmt(place, *conditional)?;
				self.set_flags(place, false);
			}
			StatementKind::Assign { place, rvalue } => {
				self.assign(place, rvalue)?;
				rvalue.for_each_operand(|op| self.moved(op));
				self.set_flags(place, true);
			}
		}
		Success(())
	}

	/// Stops the program unless `index` is inside `place`, an array or what a slice reference is to.
	fn check_index(&mut self, place: &Place, index: &Operand) -> Status<()> {
		let kind = self.ctx.tin.ty_arch_uint();
		let len = match self.types().kind(self.body.place_ty(self.types(), place)) {
			mir::TypeKind::Array(_, len) => self.size(len.known().expect("not in a template")),
			_ => {
				let mut fat = place.clone();
				fat.proj.pop();
				let fat = self.read(&fat)?;
				self.extract(fat, 1, kind)
			}
		};
		let index = self.operand(index)?;
		let outside = self.compare(ops::IntConditionOp::GtEq, kind, index, len);
		self.when(outside, |it| {
			it.fbld.terminate(RawTerminator::Trap);
			Success(())
		})
	}

	/// Does what `then` does only if `cond` holds.
	fn when(&mut self, cond: Value, then: impl FnOnce(&mut Self) -> Status<()>) -> Status<()> {
		let then_bb = self.fbld.create_block();
		let merge_bb = self.fbld.create_block();
		self.fbld.set_merge(RawMerge::Selection { merge_bb });
		self.fbld.terminate(RawTerminator::Branch {
			cond,
			then_bb,
			else_bb: merge_bb,
		});
		self.fbld.switch_to(then_bb);
		then(self)?;
		if !self.fbld.is_current_terminated() {
			self.fbld.terminate(RawTerminator::Jump(merge_bb));
		}
		self.fbld.switch_to(merge_bb);
		Success(())
	}

	/// Does what `each` does with every index below `count`.
	fn repeat(
		&mut self,
		count: u64,
		each: impl FnOnce(&mut Self, Value) -> Status<()>,
	) -> Status<()> {
		let kind = self.ctx.tin.ty_arch_uint();
		let slot = self.fbld.build_alloca(kind);
		let (zero, one, count) = (self.size(0), self.size(1), self.size(count));
		self.fbld.build_store(slot, kind, zero);

		let [head_bb, test_bb, body_bb, continue_bb, merge_bb] =
			std::array::from_fn(|_| self.fbld.create_block());
		self.fbld.terminate(RawTerminator::Jump(head_bb));
		self.fbld.switch_to(head_bb);
		self.fbld.set_merge(RawMerge::Loop {
			merge_bb,
			continue_bb,
		});
		self.fbld.terminate(RawTerminator::Jump(test_bb));

		self.fbld.switch_to(test_bb);
		let index = self.fbld.build_load(slot, kind);
		let cond = self.compare(ops::IntConditionOp::Lt, kind, index, count);
		self.fbld.terminate(RawTerminator::Branch {
			cond,
			then_bb: body_bb,
			else_bb: merge_bb,
		});

		self.fbld.switch_to(body_bb);
		each(self, index)?;
		self.fbld.terminate(RawTerminator::Jump(continue_bb));

		self.fbld.switch_to(continue_bb);
		let next = self.emit(lir::Expr::IntArithmetic {
			op: ops::IntArithmeticOp::Add,
			flg: ops::IntArithmeticFlg::Overflow,
			flg2: lir::IntArithmeticFlg2::Unsigned,
			kind,
			lhs: index,
			rhs: one,
		});
		self.fbld.build_store(slot, kind, next);
		self.fbld.terminate(RawTerminator::Jump(head_bb));
		self.fbld.switch_to(merge_bb);
		Success(())
	}


	fn make_flags(&mut self) {
		let kind = self.ctx.tin.ty_bool();
		for stmt in self.body.blocks.iter().flat_map(|bb| &bb.stmts) {
			if let StatementKind::Drop {
				place,
				conditional: true,
			} = &stmt.kind
				&& self.flag(place).is_none()
			{
				let flag = self.fbld.build_alloca(kind);
				let is_param = place.local.0 < self.body.param_count;
				let val = lir::Const::Bool(is_param).into();
				self.fbld.build_store(flag, kind, val);
				self.flags.push((place.clone(), flag));
			}
		}
	}

	fn flag(&self, place: &Place) -> Option<Value> {
		let mut flags = self.flags.iter();
		flags.find(|(it, _)| it == place).map(|&(_, flag)| flag)
	}

	/// `place` got a value, or lost it.
	fn set_flags(&mut self, place: &Place, val: bool) {
		let kind = self.ctx.tin.ty_bool();
		for (part, flag) in &self.flags {
			if part.local == place.local && part.proj.starts_with(&place.proj) {
				let val = lir::Const::Bool(val).into();
				self.fbld.build_store(*flag, kind, val);
			}
		}
	}

	fn moved(&mut self, op: &Operand) {
		if let Operand::Move(place) = op {
			self.set_flags(place, false);
		}
	}


	fn drop_stmt(&mut self, place: &Place, conditional: bool) -> Status<()> {
		if conditional && let Some(flag) = self.flag(place) {
			let kind = self.ctx.tin.ty_bool();
			let holds = self.fbld.build_load(flag, kind);
			return self.when(holds, |it| it.drop_parts(place, 0));
		}
		self.drop_parts(place, 0)
	}

	/// Drops `place`; a payload, from the projection `from` on, only if the value is that case.
	fn drop_parts(&mut self, place: &Place, from: usize) -> Status<()> {
		let mut rest = place.proj.iter().enumerate().skip(from);
		let payload = rest.find_map(|(at, proj)| match proj {
			Projection::VariantPayload(case) => Some((at, *case)),
			_ => None,
		});
		if let Some((at, case)) = payload {
			let mut whole = place.clone();
			whole.proj.truncate(at);
			let (ptr, ty) = self.address(&whole)?;
			let shape = VariantShape::of(self.ctx, self.sum, ty)?;
			let is_case = shape.is(self.ctx, &mut self.fbld, ptr, case);
			return self.when(is_case, |it| it.drop_parts(place, at + 1));
		}
		let (ptr, ty) = self.address(place)?;
		self.drop_at(ptr, ty)
	}

	/// Drops the value of type `ty` at `ptr`.
	fn drop_at(&mut self, ptr: Value, ty: mir::TypeId) -> Status<()> {
		let types = self.types();
		if let Some(&sym) = self.ctx.mir.drop_fns.get(&ty) {
			let kind = self.lir(ty)?;
			let val = self.fbld.build_load(ptr, kind);
			let args = self.values(&[val]);
			let callee = Value::GlobalRef(SymbLow::get(self.ctx, self.sum, sym)?);
			self.emit(lir::Expr::Call { callee, args });
			return Success(());
		}
		match types.kind(ty) {
			mir::TypeKind::Struct(_) | mir::TypeKind::Tuple(_) => {
				let kind = self.lir(ty)?;
				for (idx, &part) in types.parts(ty).iter().enumerate() {
					if types.needs_drop(part) {
						let ptr = self.gep(ptr, kind, idx as u32);
						self.drop_at(ptr, part)?;
					}
				}
			}
			&mir::TypeKind::Array(elem, len) if types.needs_drop(elem) => {
				let kind = self.lir(elem)?;
				self.repeat(len.known().expect("not in a template"), |it, idx| {
					let ptr = it.emit(lir::Expr::GepDyn {
						target: ptr,
						kind,
						idx,
					});
					it.drop_at(ptr, elem)
				})?;
			}
			mir::TypeKind::Variant(cases) => {
				let shape = VariantShape::of(self.ctx, self.sum, ty)?;
				for (case, &payload) in cases.iter().enumerate() {
					if !types.needs_drop(payload) {
						continue;
					}
					let case = case as u32;
					let is_case = shape.is(self.ctx, &mut self.fbld, ptr, case);
					self.when(is_case, |it| {
						let ptr = match shape.payload_place(it.ctx, &mut it.fbld, ptr, case) {
							Some(ptr) => ptr,
							None => it.nowhere(payload)?,
						};
						it.drop_at(ptr, payload)
					})?;
				}
			}
			_ => {}
		}
		Success(())
	}


	/// Follows `place` to where it is, or to its value if it is in no memory.
	fn follow(&mut self, place: &Place) -> Status<(At, mir::TypeId)> {
		let ty = self.body.local(place.local).ty;
		let at = match self.homes[place.local.0 as usize] {
			Home::Nothing => At::Value(UNIT),
			Home::Memory(ptr) => At::Memory(ptr),
			Home::Value(Some(val)) => At::Value(val),
			Home::Value(None) => panic!("_{} is read before it is set", place.local.0),
		};
		self.follow_from((at, ty), &place.proj, place.volatile)
	}

	/// Follows `proj` from a place of the type `ty`.
	fn follow_from(
		&mut self,
		(mut at, mut ty): (At, mir::TypeId),
		proj: &[Projection],
		volatile: bool,
	) -> Status<(At, mir::TypeId)> {
		let types = self.types();

		// A pointer read through another pointer is a volatile access of its own.
		let mut through_ptr = false;
		for &proj in proj {
			let next = types.project(ty, proj).expect("MIR was verified");
			// The numbers of a column are not side by side in such a matrix.
			if let At::Memory(ptr) = at
				&& self.is_row_major(ptr, ty)?
			{
				let kind = self.lir(ty)?;
				at = At::Value(self.fbld.build_load_as(ptr, kind, volatile));
			}
			at = match (proj, at) {
				(Projection::Deref, at) => {
					let kind = self.lir(ty)?;
					let val = match at {
						At::Value(val) => val,
						At::Memory(ptr) => (self.fbld).build_load_as(ptr, kind, volatile && through_ptr),
					};
					through_ptr = true;
					At::Memory(match self.is_fat(kind) {
						true => self.fat_address(val)?,
						false => val,
					})
				}
				(Projection::Field(idx), At::Memory(ptr)) => {
					let kind = self.lir(ty)?;
					At::Memory(self.gep(ptr, kind, idx))
				}
				(Projection::Field(idx), At::Value(val)) => {
					let kind = self.lir(next)?;
					At::Value(self.extract(val, idx, kind))
				}
				(Projection::ConstIndex(idx), At::Value(val)) => {
					let kind = self.lir(next)?;
					At::Value(self.extract(val, idx as u32, kind))
				}
				(Projection::Index(_) | Projection::ConstIndex(_), at) => {
					let ptr = self.in_memory(at, ty)?;
					let idx = match proj {
						Projection::Index(local) => self.read(&Place::from_local(local))?,
						Projection::ConstIndex(idx) => self.size(idx),
						_ => unreachable!(),
					};
					let kind = self.lir(next)?;
					At::Memory(self.emit(lir::Expr::GepDyn {
						target: ptr,
						kind,
						idx,
					}))
				}
				(Projection::VariantPayload(case), at) => {
					let ptr = self.in_memory(at, ty)?;
					let shape = VariantShape::of(self.ctx, self.sum, ty)?;
					match shape.payload_place(self.ctx, &mut self.fbld, ptr, case) {
						Some(ptr) => At::Memory(ptr),
						None => {
							let kind = self.lir(next)?;
							At::Value(self.zero(kind))
						}
					}
				}
			};
			ty = next;
		}
		Success((at, ty))
	}

	/// Whether `ptr` is of a matrix that is stored as its rows.
	fn is_row_major(&mut self, ptr: Value, ty: mir::TypeId) -> Status<bool> {
		if !self.shader || !self.types().is_matrix(ty) {
			return Success(false);
		}
		Success(self.layout_of(ptr).row_major)
	}

	/// The address of what `at` leads to; of a copy if it is a value.
	fn in_memory(&mut self, at: At, ty: mir::TypeId) -> Status<Value> {
		let val = match at {
			At::Memory(ptr) => return Success(ptr),
			At::Value(val) => val,
		};
		let kind = self.lir(ty)?;
		if !self.shader && self.ctx.cre.get(kind).layout.is_zst() {
			return self.nowhere(ty);
		}
		let slot = self.fbld.build_alloca(kind);
		self.fbld.build_store(slot, kind, val);
		Success(slot)
	}

	/// An address for a value of type `ty`, which takes no memory.
	fn nowhere(&mut self, ty: mir::TypeId) -> Status<Value> {
		let ty = self.lir(ty)?;
		if self.shader {
			return Success(self.fbld.build_alloca(ty));
		}
		let align = self.ctx.cre.get(ty).layout.align().unwrap_or(1);
		let val = self.size(align as u64);
		let kind = self.ctx.tin.ty_ptr(self.ctx.cre, self.sum, 0)?;
		Success(self.emit(lir::Expr::IntToPtr { kind, val }))
	}

	fn address(&mut self, place: &Place) -> Status<(Value, mir::TypeId)> {
		let (at, ty) = self.follow(place)?;
		Success((self.in_memory(at, ty)?, ty))
	}

	fn read(&mut self, place: &Place) -> Status<Value> {
		let (at, ty) = self.follow(place)?;
		if self.is_nothing(ty) {
			return Success(UNIT);
		}
		match at {
			At::Value(val) => Success(val),
			At::Memory(ptr) => {
				let kind = self.lir(ty)?;
				Success(self.fbld.build_load_as(ptr, kind, place.volatile))
			}
		}
	}

	fn write(&mut self, place: &Place, val: Value) -> Status<()> {
		if place.is_local()
			&& let Home::Value(home) = &mut self.homes[place.local.0 as usize]
		{
			*home = Some(val);
			return Success(());
		}
		if self.shader && self.write_in_row_major(place, val)? {
			return Success(());
		}
		let (at, ty) = self.follow(place)?;
		if let At::Memory(ptr) = at
			&& !self.is_nothing(ty)
		{
			let kind = self.lir(ty)?;
			self.expect_layout(val, kind)?;
			self.fbld.build_store_as(ptr, kind, val, place.volatile);
		}
		Success(())
	}

	/// Writes a part of a matrix that is stored as its rows, by way of the whole matrix; `false` if
	/// `place` is no such part.
	fn write_in_row_major(&mut self, place: &Place, val: Value) -> Status<bool> {
		let tys = self.body.place_tys(self.types(), place);
		let Some(len) = (0..place.proj.len()).find(|&len| self.types().is_matrix(tys[len])) else {
			return Success(false);
		};
		let mut whole = place.clone();
		whole.proj.truncate(len);
		let (At::Memory(ptr), ty) = self.follow(&whole)? else {
			return Success(false);
		};
		if !self.is_row_major(ptr, ty)? {
			return Success(false);
		}
		let kind = self.lir(ty)?;
		let slot = self.fbld.build_alloca(kind);
		let before = self.fbld.build_load_as(ptr, kind, place.volatile);
		self.fbld.build_store(slot, kind, before);
		let (at, part) = self.follow_from((At::Memory(slot), ty), &place.proj[len..], false)?;
		let At::Memory(at) = at else { unreachable!() };
		let part = self.lir(part)?;
		self.fbld.build_store(at, part, val);
		let after = self.fbld.build_load(slot, kind);
		self.fbld.build_store_as(ptr, kind, after, place.volatile);
		Success(true)
	}

	/// How the memory that `val` points to is laid out; natural if it is not shared with the host.
	fn layout_of(&self, val: Value) -> lir::StructRule {
		let cre = &*self.ctx.cre;
		let of_type = |ty: lir::TypeId| match cre.get(ty).kind {
			TypeKind::Ptr { rule, .. } => rule,
			_ => lir::StructRule::NATURAL,
		};
		let part = |target, kind, part| {
			lir::ExplicitLayout { cre }.part(self.layout_of(target), kind, part)
		};
		match val {
			Value::Param(idx) => of_type(self.params[idx as usize]),
			Value::SSA(ssa) => match *self.fbld.def(ssa) {
				lir::Expr::Gep { target, kind, idx } => {
					part(target, kind, parts_of(cre, kind).get(idx as usize))
				}
				lir::Expr::GepDyn { target, kind, .. } => part(target, kind, kind),
				lir::Expr::HeapLoad { kind, .. }
				| lir::Expr::Extract { kind, .. }
				| lir::Expr::Select { kind, .. }
				| lir::Expr::IntToPtr { kind, .. }
				| lir::Expr::Math { kind, .. }
				| lir::Expr::Subgroup { kind, .. }
				| lir::Expr::NonUniform { kind, .. } => of_type(kind),
				lir::Expr::Call {
					callee: Value::GlobalRef(symb),
					..
				} => match cre.get(cre.get(symb).ety).kind {
					TypeKind::Fun { ret, .. } => of_type(ret),
					_ => unreachable!(),
				},
				_ => lir::StructRule::NATURAL,
			},
			_ => lir::StructRule::NATURAL,
		}
	}

	/// Checks that `val` may be kept as a `kind`: what a pointer in memory points to has one layout.
	fn expect_layout(&mut self, val: Value, kind: lir::TypeId) -> Status<()> {
		let TypeKind::Ptr { rule, .. } = self.ctx.cre.get(kind).kind else {
			return Success(());
		};
		let found = self.layout_of(val);
		if rule == lir::StructRule::NATURAL || found == rule || matches!(val, Value::Const(_)) {
			return Success(());
		}
		let name = |it: lir::StructRule| {
			let major = if it.row_major { ", matrix: row_major" } else { "" };
			format!("layout: {:?}{major}", it.rule).to_lowercase()
		};
		let msg = REFERENCE_TO_LAYOUT_X_KEPT_AS_X.args(&[&name(found), &name(rule)]);
		ret_err!(self.sum, Message::error(msg, Label::new_pos(self.span)))
	}

	/// The first pointer that is returned gives the layout of what the function returns.
	fn settle_return(&mut self, val: Value) -> Status<()> {
		let TypeKind::Ptr {
			space,
			pointee,
			rule,
		} = self.ctx.cre.get(self.ret.0).kind
		else {
			return Success(());
		};
		if rule == lir::StructRule::NATURAL || matches!(val, Value::Const(_)) {
			return Success(());
		}
		if !self.ret.1 {
			let rule = self.layout_of(val);
			let ty = (self.ctx.tin).ty_ptr_in(self.ctx.cre, self.sum, space, pointee, rule)?;
			self.ret = (ty, true);
		}
		self.expect_layout(val, self.ret.0)
	}

	fn operand(&mut self, op: &Operand) -> Status<Value> {
		match op {
			Operand::Copy(place) | Operand::Move(place) => self.read(place),
			Operand::Const(val) => constant(self.ctx, self.sum, val),
		}
	}

	fn operands(&mut self, all: &[Operand]) -> Status<Vec<Value>> {
		let mut vals = Vec::with_capacity(all.len());
		for op in all {
			vals.push(self.operand(op)?);
		}
		Success(vals)
	}

	fn operand_kind(&mut self, op: &Operand) -> Status<lir::TypeId> {
		self.lir(self.body.operand_ty(self.types(), op))
	}


	fn assign(&mut self, place: &Place, rvalue: &Rvalue) -> Status<()> {
		let ty = self.body.place_ty(self.types(), place);
		let is_value =
			place.is_local() && !matches!(self.homes[place.local.0 as usize], Home::Memory(_));

		match rvalue {
			Rvalue::Aggregate {
				kind: AggregateKind::Variant(case),
				operands,
			} => {
				let shape = VariantShape::of(self.ctx, self.sum, ty)?;
				let val = self.operand(&operands[0])?;
				let payload = self.types().parts(ty)[*case as usize];
				let payload = self.lir(payload)?;
				self.expect_layout(val, payload)?;
				if is_const(self.ctx, val)
					&& let Some(val) = shape.constant(self.ctx, *case, val)
				{
					return self.write(place, val);
				}
				if is_value || place.volatile {
					let slot = self.fbld.build_alloca(shape.ty());
					shape.store(self.ctx, &mut self.fbld, slot, *case, val);
					let val = self.fbld.build_load(slot, shape.ty());
					return self.write(place, val);
				}
				let (slot, _) = self.address(place)?;
				shape.store(self.ctx, &mut self.fbld, slot, *case, val);
				Success(())
			}
			Rvalue::Aggregate { operands, .. } => {
				let vals = self.operands(operands)?;
				self.assign_parts(place, ty, vals, is_value)
			}
			Rvalue::Repeat { items } => {
				let mut vals = vec![];
				for (op, _) in items {
					vals.push(self.operand(op)?);
				}
				self.assign_parts(place, ty, vals, is_value)
			}
			_ => {
				let val = self.rvalue(rvalue, ty)?;
				self.write(place, val)
			}
		}
	}

	/// Sets `place` to the struct, array, vector or matrix with the parts `vals`, repeated as often
	/// as they fit.
	fn assign_parts(
		&mut self,
		place: &Place,
		ty: mir::TypeId,
		vals: Vec<Value>,
		is_value: bool,
	) -> Status<()> {
		let kind = self.lir(ty)?;
		let parts = parts_of(self.ctx.cre, kind);
		for (idx, &val) in vals.iter().enumerate() {
			self.expect_layout(val, parts.get(idx))?;
		}
		let in_parts = matches!(
			self.ctx.cre.get(kind).kind,
			TypeKind::Struct(..) | TypeKind::Array(..)
		);
		let all_const = vals.iter().all(|&val| is_const(self.ctx, val));
		// A shader can neither name nor hold a `()`.
		let has_unit =
			(self.shader) && vals.len() == parts.len() && vals.iter().any(|&val| matches!(val, UNIT));
		let store_parts =
			in_parts && (has_unit || (!is_value && !place.volatile && !all_const)) && !self.circuit;
		if !store_parts {
			let val = aggregate(self.ctx, &mut self.fbld, kind, vals);
			return self.write(place, val);
		}

		let is_own = is_value || place.volatile;
		let slot = match is_own {
			true => self.fbld.build_alloca(kind),
			false => self.address(place)?.0,
		};
		if let &[val] = &vals[..]
			&& let Some(len @ 17..) = parts.repeated()
		{
			let elem = parts.get(0);
			self.repeat(len as u64, |it, idx| {
				let ptr = it.emit(lir::Expr::GepDyn {
					target: slot,
					kind: elem,
					idx,
				});
				it.fbld.build_store(ptr, elem, val);
				Success(())
			})?;
		} else {
			for (idx, val) in vals.into_iter().cycle().take(parts.len()).enumerate() {
				if !matches!(val, UNIT) {
					let ptr = self.gep(slot, kind, idx as u32);
					self.fbld.build_store(ptr, parts.get(idx), val);
				}
			}
		}
		if is_own {
			let val = self.fbld.build_load(slot, kind);
			return self.write(place, val);
		}
		Success(())
	}

	/// The value of `rvalue`, of type `ty`.
	fn rvalue(&mut self, rvalue: &Rvalue, ty: mir::TypeId) -> Status<Value> {
		match rvalue {
			Rvalue::Use(op) => self.operand(op),
			Rvalue::Ref { place, kind, .. } => {
				// `&s.^` of a slice is `s`, with its length.
				let of = self.body.place_ty(self.types(), place);
				if let [base @ .., Projection::Deref] = &place.proj[..]
					&& matches!(
						self.types().kind(of),
						mir::TypeKind::Slice(_) | mir::TypeKind::Str | mir::TypeKind::Dyn(_)
					) {
					let mut whole = place.clone();
					whole.proj.truncate(base.len());
					return self.read(&whole);
				}
				let (at, of) = self.follow(place)?;
				if *kind == mir::BorrowKind::Unique
					&& matches!(at, At::Value(_))
					&& let kind = self.lir(of)?
					&& !self.ctx.cre.get(kind).layout.is_zst()
				{
					let label = Label::new_pos(self.span);
					let msg = COLUMN_OF_ROW_MAJOR_MATRIX_HAS_NO_ADDRESS;
					ret_err!(self.sum, Message::error(msg, label));
				}
				self.in_memory(at, of)
			}
			Rvalue::Reborrow { place, .. } => self.read(place),
			Rvalue::Aggregate { .. } | Rvalue::Repeat { .. } => unreachable!("see `assign`"),
			Rvalue::Unary { op, val } => self.unary(*op, val, ty),
			Rvalue::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs, ty),
			Rvalue::Cast { op, val } => self.cast(*op, val, ty),
			Rvalue::Atomic {
				op,
				order,
				fail_order,
				place,
				args,
			} => {
				let (ptr, of) = self.address(place)?;
				let kind = self.lir(of)?;
				let args = self.operands(args)?;
				let args = self.values(&args);
				Success(self.emit(lir::Expr::Atomic {
					op: *op,
					order: *order,
					fail_order: *fail_order,
					kind,
					ptr,
					args,
				}))
			}
			Rvalue::Op { op, args } => self.operation(*op, args, ty),
		}
	}

	fn unary(&mut self, op: mir::UnaryOp, of: &Operand, ty: mir::TypeId) -> Status<Value> {
		use mir::UnaryOp as U;

		if let U::IsCase(case) = op {
			let of_ty = self.body.operand_ty(self.types(), of);
			let ptr = match of.place() {
				Some(place) => self.address(place)?.0,
				None => {
					let val = self.operand(of)?;
					self.in_memory(At::Value(val), of_ty)?
				}
			};
			let shape = VariantShape::of(self.ctx, self.sum, of_ty)?;
			return Success(shape.is(self.ctx, &mut self.fbld, ptr, case));
		}

		let kind = self.operand_kind(of)?;
		let val = self.operand(of)?;
		let int = |op| lir::Expr::IntUnary { op, kind, val };
		let expr = match op {
			U::IntNeg => int(ops::IntUnaryOp::Neg),
			U::Not => int(ops::IntUnaryOp::Not),
			U::SwapBytes => int(ops::IntUnaryOp::SwapBytes),
			U::IntAbs => {
				if !self.is_signed(kind) {
					return Success(val);
				}
				let negated = self.emit(int(ops::IntUnaryOp::Neg));
				let zero = self.zero(kind);
				let is_negative = self.compare(ops::IntConditionOp::Lt, kind, val, zero);
				return Success(self.select(kind, is_negative, negated, val));
			}
			U::Float(op) => lir::Expr::FloatUnary { op, kind, val },
			U::NonUniform => lir::Expr::NonUniform { kind, val },
			U::SliceData => return self.fat_address(val),
			U::SliceLen => {
				let kind_of_len = self.lir(ty)?;
				if !self.is_fat(kind) {
					// The buffer that holds the elements knows how many they are.
					return Success(self.emit(lir::Expr::ArrayLength {
						target: val,
						kind: kind_of_len,
					}));
				}
				return Success(self.extract(val, 1, kind_of_len));
			}
			U::IsCase(_) => unreachable!(),
		};
		Success(self.emit(expr))
	}

	fn binary(
		&mut self,
		op: mir::BinaryOp,
		lhs: &Operand,
		rhs: &Operand,
		ty: mir::TypeId,
	) -> Status<Value> {
		use mir::BinaryOp as B;

		let kind = self.operand_kind(lhs)?;
		let lhs = self.operand(lhs)?;
		let rhs = self.operand(rhs)?;
		let expr = match op {
			B::Int(op, flg) => lir::Expr::IntArithmetic {
				op,
				flg,
				flg2: match self.is_signed(kind) {
					true => lir::IntArithmeticFlg2::Signed,
					false => lir::IntArithmeticFlg2::Unsigned,
				},
				kind,
				lhs,
				rhs,
			},
			B::Logic(op) => lir::Expr::IntLogic { op, kind, lhs, rhs },
			B::IntCompare(op) => return Success(self.compare(op, kind, lhs, rhs)),
			B::IntMin | B::IntMax => {
				let op = match op {
					B::IntMin => ops::IntConditionOp::Lt,
					_ => ops::IntConditionOp::Gt,
				};
				let cond = self.compare(op, kind, lhs, rhs);
				return Success(self.select(kind, cond, lhs, rhs));
			}
			B::Float(op) => lir::Expr::FloatArithmetic { op, kind, lhs, rhs },
			B::FloatCompare(op) => lir::Expr::FloatCondition {
				op,
				flg: match op {
					ops::FloatConditionOp::Ne => lir::FloatConditionFlg::Unordered,
					_ => lir::FloatConditionFlg::Ordered,
				},
				kind,
				lhs,
				rhs,
			},
			B::Slice => {
				let kind = self.lir(ty)?;
				return Success(aggregate(self.ctx, &mut self.fbld, kind, vec![lhs, rhs]));
			}
		};
		Success(self.emit(expr))
	}

	fn cast(&mut self, op: mir::CastOp, of: &Operand, ty: mir::TypeId) -> Status<Value> {
		use mir::CastOp as C;

		let from = self.operand_kind(of)?;
		let val = self.operand(of)?;
		let kind = self.lir(ty)?;
		let expr = match op {
			C::Int => lir::Expr::IntCast {
				kind,
				val,
				signed: self.is_signed(from),
			},
			C::Float => lir::Expr::FloatCast { kind, val },
			C::IntToFloat => lir::Expr::IntToFloatCast {
				kind,
				val,
				signed: self.is_signed(from),
			},
			C::FloatToInt => lir::Expr::FloatToIntCast {
				kind,
				val,
				signed: self.is_signed(kind),
			},
			C::Same => return Success(val),
			C::ToPtr => match self.ctx.cre.get(from).kind {
				TypeKind::Int(..) => lir::Expr::IntToPtr { kind, val },
				_ if self.is_fat(from) && !self.is_fat(kind) => return self.fat_address(val),
				_ => return Success(val),
			},
			C::ToSlice => {
				let types = self.types();
				let of = self.body.operand_ty(types, of);
				let array = types.project(of, Projection::Deref).expect("a reference");
				let &mir::TypeKind::Array(_, mir::Len::Known(len)) = types.kind(array) else {
					unreachable!()
				};
				let parts = vec![val, self.size(len)];
				return Success(aggregate(self.ctx, &mut self.fbld, kind, parts));
			}
			C::ToDyn(table) => {
				let table = Value::GlobalRef(SymbLow::get(self.ctx, self.sum, table)?);
				let parts = vec![val, table];
				return Success(aggregate(self.ctx, &mut self.fbld, kind, parts));
			}
		};
		Success(self.emit(expr))
	}

	fn operation(&mut self, op: mir::Op, args: &[Operand], ty: mir::TypeId) -> Status<Value> {
		let vals = self.operands(args)?;
		let kind = self.lir(ty)?;
		let expr = match op {
			mir::Op::Syscall => lir::Expr::Syscall {
				nr: vals[0],
				args: self.values(&vals[1..]),
				ret: self.ctx.tin.ty_arch_int(),
			},
			mir::Op::Math(op) => lir::Expr::Math {
				op,
				kind,
				args: self.values(&vals),
			},
			mir::Op::Fence(order) => lir::Expr::AtomicFence(order),
			mir::Op::Simd(op, vec_ty) => lir::Expr::Simd {
				op,
				vec_ty: self.lir(vec_ty)?,
				ret_ty: kind,
				args: self.values(&vals),
			},
			mir::Op::Subgroup(op) => lir::Expr::Subgroup {
				op,
				kind,
				args: self.values(&vals),
			},
			mir::Op::Texture(op) => lir::Expr::Texture {
				op,
				kind,
				args: self.values(&vals),
			},
			mir::Op::Barrier(barrier) => lir::Expr::Barrier(barrier),
			mir::Op::Builtin(builtin) => lir::Expr::ReadBuiltin { builtin, kind },
			mir::Op::Discard => lir::Expr::Demote,
		};
		Success(self.emit(expr))
	}

	fn call(&mut self, term: &mir::TerminatorKind) -> Status<()> {
		let mir::TerminatorKind::Call {
			callee, args, dest, ..
		} = term
		else {
			unreachable!()
		};
		let types = self.types();
		let expr = match callee {
			mir::Callee::Fun(of) => {
				let known = match of {
					Operand::Const(it) => match it.val {
						mir::Const::Fun(sym) => Some(sym),
						_ => None,
					},
					_ => None,
				};
				let callee = match known {
					Some(_) => UNIT,
					None => self.operand(of)?,
				};
				let vals = self.operands(args)?;
				let callee = match known {
					Some(sym) => {
						let layouts: Vec<_> = vals.iter().map(|&val| self.layout_of(val)).collect();
						Value::GlobalRef(SymbLow::get_for(self.ctx, self.sum, sym, &layouts)?)
					}
					None => callee,
				};
				let args = self.values(&vals);
				match callee {
					Value::GlobalRef(_) => lir::Expr::Call { callee, args },
					_ => {
						let sig = self.body.operand_ty(types, of);
						lir::Expr::CallIndirect {
							callee,
							fn_ty: TypeLow::sign(self.ctx, self.sum, sig)?,
							args,
						}
					}
				}
			}
			mir::Callee::Method { slot, sig } => {
				let mut vals = self.operands(args)?;
				let ptr_ty = self.ctx.tin.ty_ptr(self.ctx.cre, self.sum, 0)?;
				let table = self.extract(vals[0], 1, ptr_ty);
				vals[0] = self.extract(vals[0], 0, ptr_ty);

				let this = self.body.operand_ty(types, &args[0]);
				let of = types.project(this, Projection::Deref).expect("a `&dyn`");
				let table_ty = self.lir(of)?;
				let entry = self.gep(table, table_ty, 3 + slot);
				let callee = self.fbld.build_load(entry, ptr_ty);

				// The function takes the address of the value itself.
				let mir::TypeKind::Fun { args: all, ret } = types.kind(*sig) else {
					unreachable!()
				};
				let mut params = vec![ptr_ty];
				for &arg in &all[all.len() + 1 - args.len()..] {
					params.push(self.lir(arg)?);
				}
				let ret = self.lir(*ret)?;
				let fn_ty = (self.ctx.tin).ty_fun(self.ctx.cre, self.sum, &params, ret)?;
				lir::Expr::CallIndirect {
					callee,
					fn_ty,
					args: self.values(&vals),
				}
			}
		};
		let res = self.emit(expr);
		if let mir::Callee::Fun(op) = callee {
			self.moved(op);
		}
		args.iter().for_each(|op| self.moved(op));
		if let Some(dest) = dest {
			self.write(dest, res)?;
			self.set_flags(dest, true);
		}
		Success(())
	}


	fn emit(&mut self, expr: lir::Expr) -> Value {
		self.fbld.emit(expr).map_or(UNIT, Into::into)
	}

	fn values(&mut self, vals: &[Value]) -> lir::ValueRng {
		push_values(self.ctx.cre, vals)
	}

	fn size(&self, val: u64) -> Value {
		size_const(self.ctx, val)
	}

	fn gep(&mut self, target: Value, kind: lir::TypeId, idx: u32) -> Value {
		self.emit(lir::Expr::Gep { target, kind, idx })
	}

	fn select(&mut self, kind: lir::TypeId, cond: Value, a: Value, b: Value) -> Value {
		self.emit(lir::Expr::Select {
			cond,
			then_val: a,
			else_val: b,
			kind,
		})
	}

	fn compare(
		&mut self,
		op: ops::IntConditionOp,
		kind: lir::TypeId,
		lhs: Value,
		rhs: Value,
	) -> Value {
		let flg2 = match self.is_signed(kind) {
			true => lir::IntConditionFlg2::Signed,
			false => lir::IntConditionFlg2::Unsigned,
		};
		self.emit(lir::Expr::IntCondition {
			op,
			flg2,
			kind,
			lhs,
			rhs,
		})
	}

	fn is_signed(&self, kind: lir::TypeId) -> bool {
		match self.ctx.cre.get(kind).kind {
			TypeKind::Vector(elem, _) => self.is_signed(elem),
			TypeKind::Int(_, signed) => signed,
			_ => false,
		}
	}

	/// Whether the reference type `kind` is an address with a length or a table.
	fn is_fat(&self, kind: lir::TypeId) -> bool {
		matches!(self.ctx.cre.get(kind).kind, TypeKind::Struct(..))
	}

	/// The address in the fat pointer `val`.
	fn fat_address(&mut self, val: Value) -> Status<Value> {
		let kind = self.ctx.tin.ty_ptr(self.ctx.cre, self.sum, 0)?;
		Success(self.extract(val, 0, kind))
	}

	/// The part `idx`, of type `kind`, of `val`.
	fn extract(&mut self, val: Value, idx: u32, kind: lir::TypeId) -> Value {
		if matches!(self.ctx.cre.get(kind).kind, TypeKind::Unit) {
			return UNIT;
		}
		match val {
			Value::Const(lir::Const::Struct { rng, .. } | lir::Const::Array { rng, .. }) => {
				let part = self.ctx.cre.extra_get(rng).nth(idx as usize);
				*self.ctx.cre.get(part.expect("a part of a constant"))
			}
			Value::Const(lir::Const::Zero(_)) => self.zero(kind),
			_ => self.emit(lir::Expr::Extract { kind, val, idx }),
		}
	}

	fn zero(&self, kind: lir::TypeId) -> Value {
		match self.ctx.cre.get(kind).kind {
			TypeKind::Unit => UNIT,
			TypeKind::Bool => lir::Const::Bool(false).into(),
			TypeKind::Int(bits, _) => lir::Const::int(bits.get() as u16, 0).into(),
			_ => lir::Const::Zero(kind).into(),
		}
	}
}


/// The types of the parts of a value.
enum Parts {
	Each(Vec<lir::TypeId>),
	Same(lir::TypeId, usize),
}

impl Parts {
	fn len(&self) -> usize {
		match self {
			Parts::Each(parts) => parts.len(),
			Parts::Same(_, len) => *len,
		}
	}

	fn get(&self, idx: usize) -> lir::TypeId {
		match self {
			Parts::Each(parts) => parts[idx],
			Parts::Same(part, _) => *part,
		}
	}

	fn repeated(&self) -> Option<usize> {
		match self {
			Parts::Each(_) => None,
			Parts::Same(_, len) => Some(*len),
		}
	}
}

fn parts_of(cre: &lir::Krate, kind: lir::TypeId) -> Parts {
	match cre.get(kind).kind {
		TypeKind::Struct(fields, _) => Parts::Each(cre.extra_get(fields).collect()),
		TypeKind::Array(elem, len) => Parts::Same(elem, len as usize),
		TypeKind::Vector(elem, len) => Parts::Same(elem, len as usize),
		TypeKind::Matrix { col, cols } => Parts::Same(col, cols as usize),
		other => unreachable!("{other:?} has no parts"),
	}
}

fn push_values(cre: &mut lir::Krate, vals: &[Value]) -> lir::ValueRng {
	let ids: Vec<lir::ValueId> = vals.iter().map(|val| val.push(cre)).collect();
	cre.extra(&ids)
}

/// A value of the type `kind` with the parts `vals`, repeated as often as they fit.
fn aggregate(ctx: &mut Ctx, fbld: &mut FunBuilder, kind: lir::TypeId, vals: Vec<Value>) -> Value {
	if vals.iter().all(|&val| is_const(ctx, val)) {
		return const_aggregate(ctx, kind, vals);
	}
	let args = fill(ctx, kind, vals);
	let expr = lir::Expr::Construct { kind, args };
	fbld.emit(expr).unwrap().into()
}

fn const_aggregate(ctx: &mut Ctx, kind: lir::TypeId, vals: Vec<Value>) -> Value {
	let rng = fill(ctx, kind, vals);
	match ctx.cre.get(kind).kind {
		TypeKind::Array(elem, _) => lir::Const::Array { kind: elem, rng },
		_ => lir::Const::Struct { kind, rng },
	}
	.into()
}

fn fill(ctx: &mut Ctx, kind: lir::TypeId, vals: Vec<Value>) -> lir::ValueRng {
	let len = match ctx.cre.get(kind).kind {
		TypeKind::Array(_, len) => len as usize,
		TypeKind::Vector(_, len) => len as usize,
		_ => vals.len(),
	};
	let ids: Vec<lir::ValueId> = vals.iter().map(|val| val.push(ctx.cre)).collect();
	let ids: Vec<_> = ids.into_iter().cycle().take(len).collect();
	ctx.cre.extra(&ids)
}

/// Whether `val` is known before the program runs; a shader has no addresses.
fn is_const(ctx: &Ctx, val: Value) -> bool {
	match val {
		Value::Const(_) => true,
		Value::GlobalRef(_) => ctx.dialect.is_empty(),
		_ => false,
	}
}

fn size_const(ctx: &Ctx, val: u64) -> Value {
	lir::Const::int(ctx.tin.layinfo.nint.unwrap_or(64), val as u128).into()
}

/// The value of a constant of MIR.
pub fn constant(ctx: &mut Ctx, sum: &mut Summary, it: &mir::Constant) -> Status<Value> {
	use rustc_apfloat::Float;

	let val = match &it.val {
		mir::Const::Unit => lir::Const::Unit,
		mir::Const::Bool(val) => lir::Const::Bool(*val),
		mir::Const::Int { bits, val } => lir::Const::int(*bits, *val),
		mir::Const::Float(val) => match ctx.mir.types.kind(it.ty) {
			mir::TypeKind::Float(16) => lir::Const::F16(Float::from_bits(*val)),
			mir::TypeKind::Float(32) => lir::Const::F32(Float::from_bits(*val)),
			mir::TypeKind::Float(64) => lir::Const::F64(Float::from_bits(*val)),
			mir::TypeKind::Float(128) => lir::Const::F128(Float::from_bits(*val)),
			other => unreachable!("{other:?} is no float"),
		},
		mir::Const::Str(val) => return SymbLow::str(ctx, sum, *val),
		mir::Const::Fun(sym) => return Success(Value::GlobalRef(SymbLow::get(ctx, sum, *sym)?)),
		mir::Const::SizeOf(ty) => {
			let ty = TypeLow::of(ctx, sum, *ty)?;
			let size = ctx.cre.get(ty).layout.aligned_size().unwrap_or(0);
			return Success(size_const(ctx, size));
		}
		mir::Const::AlignOf(ty) => {
			let ty = TypeLow::of(ctx, sum, *ty)?;
			let align = ctx.cre.get(ty).layout.align().unwrap_or(1);
			return Success(size_const(ctx, align as u64));
		}
		mir::Const::Aggregate(AggregateKind::Variant(case), parts) => {
			let shape = VariantShape::of(ctx, sum, it.ty)?;
			let val = constant(ctx, sum, &parts[0])?;
			let val = shape.constant(ctx, *case, val);
			return Success(val.expect("the payload is stored as it is"));
		}
		mir::Const::Aggregate(_, parts) | mir::Const::Repeat(parts) => {
			let kind = TypeLow::of(ctx, sum, it.ty)?;
			let mut vals = vec![];
			for part in parts {
				vals.push(constant(ctx, sum, part)?);
			}
			return Success(const_aggregate(ctx, kind, vals));
		}
		mir::Const::Open => unreachable!("a template is not lowered"),
	};
	Success(val.into())
}

/// The blocks that can be reached from the first, each after those that every way to it goes
/// through.
pub fn reverse_post_order(count: usize, next: impl Fn(usize) -> Vec<usize>) -> Vec<usize> {
	let mut seen = vec![false; count];
	let mut order = vec![];
	let mut stack = vec![(0, next(0).into_iter())];
	seen[0] = true;
	while let Some((at, rest)) = stack.last_mut() {
		match rest.next() {
			Some(to) => {
				if !std::mem::replace(&mut seen[to], true) {
					stack.push((to, next(to).into_iter()));
				}
			}
			None => {
				order.push(*at);
				stack.pop();
			}
		}
	}
	order.reverse();
	order
}
