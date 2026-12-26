// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{
	Status::{self, Success},
	Summary,
};
use qwc_hir as hir;
use qwc_lir::{self as lir, PushOkApi, Value};
use qwc_mir::{self as mir};

use crate::{
	AtomicLow, Ctx, ExprLow, SymbLow,
	builder::{BlockHandle, ExprEmit, FunBuilder, LocalBinding, RawMerge, RawTerminator},
	expr_p::{map_subgroup_op, map_tex_op},
	type_p::TypeLow,
};


/// Lowers a high-level `qwc_mir::Body` (including elaborated `Drop` statements and conditional
/// drop flags) directly into SSA `qwc_lir` basic blocks.
pub fn low_mir_body(
	ctx: &mut Ctx,
	sum: &mut Summary,
	body: &mir::Body,
	is_ret_unit: bool,
	param_tys: &[lir::TypeId],
) -> Status<(lir::BlokId, lir::BlokRng)> {
	let mut fbld = FunBuilder::new(ctx);

	// 1. Pre-create LIR basic block handles matching `body.blocks` 1-to-1.
	let mut bb_handles = Vec::with_capacity(body.blocks.len());
	bb_handles.push(BlockHandle(0));
	for _ in 1..body.blocks.len() {
		bb_handles.push(fbld.create_block());
	}

	// 2. Bind parameters and allocate stack slots for non-ZST locals in entry block (bb0).
	fbld.switch_to(bb_handles[0]);
	let mut local_hir_tys: Vec<hir::TypeId> = Vec::with_capacity(body.locals.len());
	let mut local_lir_tys: Vec<lir::TypeId> = Vec::with_capacity(body.locals.len());

	for (idx, loc) in body.locals.iter().enumerate() {
		local_hir_tys.push(loc.ty);
		let lir_ty = if idx < param_tys.len() {
			param_tys[idx]
		} else {
			TypeLow::low(ctx, sum, loc.ty)?
		};
		local_lir_tys.push(lir_ty);

		if let Some(g_item) = loc.global {
			let gptr = ExprLow::low_global_ref(ctx, sum, g_item)?;
			fbld.set_local_slot(idx as u32, gptr);
		} else if idx < param_tys.len() {
			if fbld.binds_as_value(ctx, lir_ty) {
				fbld.set_local_value(idx as u32, Value::Param(idx as u32));
			} else {
				let slot = fbld.build_alloca(lir_ty);
				fbld.set_local_slot(idx as u32, slot);
				fbld.build_store(slot, lir_ty, Value::Param(idx as u32));
			}
		} else if !is_zst_hir(ctx, loc.ty) {
			let slot = fbld.build_alloca(lir_ty);
			fbld.set_local_slot(idx as u32, slot);
		} else {
			fbld.set_local_value(idx as u32, Value::Const(lir::Const::Unit));
		}
	}

	// 3. Allocate runtime `bool` drop flags for what is moved on some paths only.
	let bool_ty = ctx.tin.ty_bool();
	let flags = DropFlags::new(&mut fbld, body, bool_ty);

	// 4. Lower every MIR basic block in order.
	for (bi, bb) in body.blocks.iter().enumerate() {
		fbld.switch_to(bb_handles[bi]);

		if let Some(m) = bb.merge {
			let raw = match m {
				mir::MergeInfo::Selection { merge_bb } => RawMerge::Selection {
					merge_bb: bb_handles[merge_bb.0 as usize],
				},
				mir::MergeInfo::Loop {
					merge_bb,
					continue_bb,
				} => RawMerge::Loop {
					merge_bb: bb_handles[merge_bb.0 as usize],
					continue_bb: bb_handles[continue_bb.0 as usize],
				},
			};
			fbld.set_merge(raw);
		}

		for stmt in &bb.stmts {
			if fbld.is_current_terminated() {
				break;
			}
			match &stmt.kind {
				mir::StatementKind::StorageLive(_) | mir::StatementKind::Nop => {}

				mir::StatementKind::CheckIndex { place, index } => {
					check_index(ctx, sum, &mut fbld, &local_hir_tys, place, index)?;
				}

				mir::StatementKind::StorageDead(local) => {
					flags.set_in(&mut fbld, &mir::Place::from_local(*local), false);
				}

				mir::StatementKind::Drop { place, conditional } => {
					let mut conts = vec![];
					if *conditional && let Some(flag) = flags.of(place) {
						let cond = fbld.build_load(flag, flags.bool_ty);
						conts.push(enter(&mut fbld, cond));
					}
					// The payload of a case is there only if the value is that case.
					for (at, proj) in place.proj.iter().enumerate() {
						if let mir::Projection::VariantPayload(case) = proj {
							let mut outer = place.clone();
							outer.proj.truncate(at);
							let (ptr, ty) = lower_place_ptr(ctx, sum, &mut fbld, &local_hir_tys, &outer)?;
							let shape = crate::VariantShape::of(ctx, sum, ty)?;
							let is_case = shape.is(ctx, &mut fbld, ptr, *case);
							conts.push(enter(&mut fbld, is_case));
						}
					}
					let (ptr, ty) = lower_place_ptr(ctx, sum, &mut fbld, &local_hir_tys, place)?;
					emit_drop_place(ctx, sum, &mut fbld, ptr, ty)?;
					for cont_bb in conts.into_iter().rev() {
						leave(&mut fbld, cont_bb);
					}
					flags.set_in(&mut fbld, place, false);
				}

				mir::StatementKind::Assign { place, rvalue } => {
					let val = eval_rvalue(ctx, sum, &mut fbld, &local_hir_tys, rvalue)?;
					flags.clear_rvalue(&mut fbld, rvalue);

					if let Some(v) = val {
						store_place(
							ctx,
							sum,
							&mut fbld,
							&local_hir_tys,
							&local_lir_tys,
							place,
							v,
						)?;
					}
					flags.set_in(&mut fbld, place, true);
				}
			}
		}

		if fbld.is_current_terminated() {
			continue;
		}

		match &bb.term.kind {
			mir::TerminatorKind::Goto(target) => {
				fbld.terminate(RawTerminator::Jump(bb_handles[target.0 as usize]));
			}
			mir::TerminatorKind::Switch {
				discr,
				then_bb,
				else_bb,
			} => {
				let cond = eval_operand(ctx, sum, &mut fbld, &local_hir_tys, discr)?
					.unwrap_or(Value::Const(lir::Const::Bool(false)));
				flags.clear(&mut fbld, discr);
				fbld.terminate(RawTerminator::Branch {
					cond,
					then_bb: bb_handles[then_bb.0 as usize],
					else_bb: bb_handles[else_bb.0 as usize],
				});
			}
			mir::TerminatorKind::Call {
				callee,
				args,
				dest,
				target,
				call_expr,
				..
			} => {
				let ret_val = match ctx.src.get(*call_expr).kind {
					hir::ExprKind::IfaceCall {
						iface_ty,
						method_idx,
						fn_ty,
						..
					} => {
						let mut evaled = Vec::with_capacity(args.len());
						for a in args {
							evaled.push(
								eval_operand(ctx, sum, &mut fbld, &local_hir_tys, a)?
									.unwrap_or(Value::Const(lir::Const::Unit)),
							);
							flags.clear(&mut fbld, a);
						}
						let this_ty = operand_hir_ty(ctx, &local_hir_tys, &args[0]);
						let res = emit_iface_call(
							ctx,
							sum,
							&mut fbld,
							evaled[0],
							this_ty,
							iface_ty,
							method_idx,
							fn_ty,
							&evaled[1..],
						)?;
						Some(res)
					}
					_ => {
						let callee_val = eval_operand(ctx, sum, &mut fbld, &local_hir_tys, callee)?.unwrap();
						flags.clear(&mut fbld, callee);
						let mut call_args = Vec::with_capacity(args.len());
						for a in args {
							let v = eval_operand(ctx, sum, &mut fbld, &local_hir_tys, a)?
								.unwrap_or(Value::Const(lir::Const::Unit));
							flags.clear(&mut fbld, a);
							call_args.push(v.push(ctx.cre));
						}
						let args_rng = ctx.cre.extra(&call_args);
						let fn_ty = operand_hir_ty(ctx, &local_hir_tys, callee);
						let res = ExprLow::call_of(ctx, sum, callee_val, fn_ty, args_rng)?
							.emit(&mut fbld)
							.unwrap();
						Some(res.into())
					}
				};

				if let (Some(d), Some(v)) = (dest, ret_val) {
					store_place(ctx, sum, &mut fbld, &local_hir_tys, &local_lir_tys, d, v)?;
					flags.set_in(&mut fbld, d, true);
				}

				if let Some(t) = target {
					fbld.terminate(RawTerminator::Jump(bb_handles[t.0 as usize]));
				} else {
					fbld.terminate(RawTerminator::Unreachable);
				}
			}
			mir::TerminatorKind::Return(val) => {
				let ret_val = if is_ret_unit {
					None
				} else if let Some(op) = val {
					eval_operand(ctx, sum, &mut fbld, &local_hir_tys, op)?
				} else {
					None
				};
				fbld.terminate(RawTerminator::Return(ret_val));
			}
			mir::TerminatorKind::Trap => {
				fbld.terminate(RawTerminator::Trap);
			}
			mir::TerminatorKind::GpuDiscard => {
				lir::Expr::Demote.emit(&mut fbld);
				fbld.terminate(RawTerminator::Unreachable);
			}
			mir::TerminatorKind::Unreachable => {
				fbld.terminate(RawTerminator::Unreachable);
			}
		}
	}

	Success(fbld.finish(ctx.cre, is_ret_unit))
}


fn is_zst_hir(ctx: &Ctx, ty: hir::TypeId) -> bool {
	matches!(ctx.get(ty).kind, hir::TypeKind::Unit | hir::TypeKind::Never)
}

/// Runtime flags that tell whether a local, or a part of it, still holds its value. There is one
/// for each place that is dropped on some paths only.
struct DropFlags {
	bool_ty: lir::TypeId,
	flags: Vec<(mir::Place, Value)>,
}

impl DropFlags {
	fn new(fbld: &mut FunBuilder, body: &mir::Body, bool_ty: lir::TypeId) -> Self {
		let mut this = Self {
			bool_ty,
			flags: vec![],
		};
		for stmt in body.blocks.iter().flat_map(|bb| &bb.stmts) {
			if let mir::StatementKind::Drop {
				place,
				conditional: true,
			} = &stmt.kind
				&& this.of(place).is_none()
			{
				let flag = fbld.build_alloca(bool_ty);
				this.set(fbld, flag, place.local.0 < body.param_count);
				this.flags.push((place.clone(), flag));
			}
		}
		this
	}

	fn of(&self, place: &mir::Place) -> Option<Value> {
		let mut flags = self.flags.iter();
		flags.find(|(p, _)| p == place).map(|&(_, flag)| flag)
	}

	fn set(&self, fbld: &mut FunBuilder, flag: Value, val: bool) {
		fbld.build_store(flag, self.bool_ty, Value::Const(lir::Const::Bool(val)));
	}

	/// `place` got a value, or lost it.
	fn set_in(&self, fbld: &mut FunBuilder, place: &mir::Place, val: bool) {
		for (part, flag) in &self.flags {
			if part.local == place.local && part.proj.starts_with(&place.proj) {
				self.set(fbld, *flag, val);
			}
		}
	}

	/// `op` was moved, if it is a move.
	fn clear(&self, fbld: &mut FunBuilder, op: &mir::Operand) {
		if let mir::Operand::Move(place) = op {
			self.set_in(fbld, place, false);
		}
	}

	fn clear_rvalue(&self, fbld: &mut FunBuilder, rvalue: &mir::Rvalue) {
		match rvalue {
			mir::Rvalue::Use(op) | mir::Rvalue::Unary { op, .. } | mir::Rvalue::Cast { op, .. } => {
				self.clear(fbld, op);
			}
			mir::Rvalue::Binary { lhs, rhs, .. } => {
				self.clear(fbld, lhs);
				self.clear(fbld, rhs);
			}
			mir::Rvalue::Aggregate { operands, .. } | mir::Rvalue::Op { ops: operands, .. } => {
				for op in operands {
					self.clear(fbld, op);
				}
			}
			mir::Rvalue::Ref { .. } | mir::Rvalue::Reborrow { .. } => {}
		}
	}
}

/// Starts the code that runs only if `cond` holds; `leave` ends it.
fn enter(fbld: &mut FunBuilder, cond: Value) -> BlockHandle {
	let then_bb = fbld.create_block();
	let cont_bb = fbld.create_block();
	fbld.terminate(RawTerminator::Branch {
		cond,
		then_bb,
		else_bb: cont_bb,
	});
	fbld.switch_to(then_bb);
	cont_bb
}

fn leave(fbld: &mut FunBuilder, cont_bb: BlockHandle) {
	if !fbld.is_current_terminated() {
		fbld.terminate(RawTerminator::Jump(cont_bb));
	}
	fbld.switch_to(cont_bb);
}

/// Stops the program unless `index` is inside `place`, an array or what a slice reference is to.
fn check_index(
	ctx: &mut Ctx,
	sum: &mut Summary,
	fbld: &mut FunBuilder,
	local_hir_tys: &[hir::TypeId],
	place: &mir::Place,
	index: &mir::Operand,
) -> Status<()> {
	let idx_ty = ctx.tin.ty_arch_uint();
	let ty = place_hir_ty(ctx, local_hir_tys, place);
	let len = if let hir::TypeKind::Array(..) = ctx.get(ty).kind {
		let lir_ty = TypeLow::low(ctx, sum, ty)?;
		let lir::TypeKind::Array(_, count) = ctx.cre.get(lir_ty).kind else {
			return Success(());
		};
		arch_uint_const(ctx, count)
	} else {
		let mut fat = place.clone();
		fat.proj.pop();
		let (ptr, fat_ty) = lower_place_ptr(ctx, sum, fbld, local_hir_tys, &fat)?;
		let fat_ty = TypeLow::low(ctx, sum, fat_ty)?;
		let ptr = if fat.proj.is_empty()
			&& let Some(LocalBinding::Value(val)) = fbld.get_local(fat.local.0)
		{
			let slot = fbld.build_alloca(fat_ty);
			fbld.build_store(slot, fat_ty, val);
			slot
		} else {
			ptr
		};
		let len = lir::Expr::Gep {
			target: ptr,
			kind: fat_ty,
			idx: 1,
		}
		.emit(fbld)
		.unwrap();
		fbld.build_load(len.into(), idx_ty)
	};
	let idx = eval_operand(ctx, sum, fbld, local_hir_tys, index)?.unwrap();
	let outside = lir::Expr::IntCondition {
		op: lir::IntConditionOp::GtEq,
		flg2: lir::IntConditionFlg2::Unsigned,
		kind: idx_ty,
		lhs: idx,
		rhs: len,
	}
	.emit(fbld)
	.unwrap();
	let cont_bb = enter(fbld, outside.into());
	fbld.terminate(RawTerminator::Trap);
	fbld.switch_to(cont_bb);
	Success(())
}

/// Emits runtime `Drop::drop(self)` calls for `hir_ty` stored at `place_ptr`.
fn emit_drop_place(
	ctx: &mut Ctx,
	sum: &mut Summary,
	fbld: &mut FunBuilder,
	place_ptr: Value,
	hir_ty: hir::TypeId,
) -> Status<()> {
	let Some(mir_krate) = ctx.mir else {
		return Success(());
	};
	let ty_node = *ctx.get(hir_ty);

	// 1. Direct `impl T: Drop` -> call `Drop::drop(val)`.
	if let Some(path) = ty_node.path() {
		let drop_item = mir_krate.drop_fns.get(&path).copied();
		if let Some(drop_fn_id) = drop_item {
			let lir_ty = TypeLow::low(ctx, sum, hir_ty)?;
			let val = if is_zst_hir(ctx, hir_ty) {
				Value::Const(lir::Const::Unit)
			} else {
				fbld.build_load(place_ptr, lir_ty)
			};
			let callee = ExprLow::low_global_ref(ctx, sum, drop_fn_id)?;
			let arg_id = val.push(ctx.cre);
			let args = ctx.cre.extra(&[arg_id]);
			lir::Expr::Call { callee, args }.emit(fbld);
			return Success(());
		}
	}

	// 2. Structural field/element drops (structs, tuples, arrays, variants).
	match ty_node.kind {
		hir::TypeKind::Struct(fields) | hir::TypeKind::ItemStruct { fields, .. } => {
			let lir_struct_ty = TypeLow::low(ctx, sum, hir_ty)?;
			let field_tys: Vec<hir::TypeId> = {
				let krate = ctx.get_krate(hir_ty.cid());
				krate
					.extra_get(fields)
					.filter_map(|fid| match *krate.get(fid) {
						hir::Thing::NamedType(_, fty) => Some(fty),
						_ => None,
					})
					.collect()
			};
			for (idx, fty) in field_tys.into_iter().enumerate() {
				if type_needs_drop(ctx, fty) {
					let fptr = fbld
						.emit(lir::Expr::Gep {
							target: place_ptr,
							kind: lir_struct_ty,
							idx: idx as u32,
						})
						.unwrap();
					emit_drop_place(ctx, sum, fbld, fptr.into(), fty)?;
				}
			}
		}
		hir::TypeKind::Tuple(elems) | hir::TypeKind::ItemTuple { fields: elems, .. } => {
			let lir_tuple_ty = TypeLow::low(ctx, sum, hir_ty)?;
			let elem_tys: Vec<hir::TypeId> = ctx.get_krate(hir_ty.cid()).extra_get(elems).collect();
			for (idx, ety) in elem_tys.into_iter().enumerate() {
				if type_needs_drop(ctx, ety) {
					let eptr = fbld
						.emit(lir::Expr::Gep {
							target: place_ptr,
							kind: lir_tuple_ty,
							idx: idx as u32,
						})
						.unwrap();
					emit_drop_place(ctx, sum, fbld, eptr.into(), ety)?;
				}
			}
		}
		hir::TypeKind::Array(elem_hir_ty, _) => {
			if type_needs_drop(ctx, elem_hir_ty) {
				let lir_arr_ty = TypeLow::low(ctx, sum, hir_ty)?;
				if let lir::TypeKind::Array(elem_lir_ty, count) = ctx.cre.get(lir_arr_ty).kind
					&& count > 0
				{
					let idx_ty = ctx.tin.ty_arch_uint();
					let idx_slot = fbld.build_alloca(idx_ty);
					let zero = arch_uint_const(ctx, 0);
					let limit = arch_uint_const(ctx, count);
					let one = arch_uint_const(ctx, 1);
					fbld.build_store(idx_slot, idx_ty, zero);

					let head_bb = fbld.create_block();
					let body_bb = fbld.create_block();
					let exit_bb = fbld.create_block();
					fbld.terminate(RawTerminator::Jump(head_bb));

					fbld.switch_to(head_bb);
					let cur = fbld.build_load(idx_slot, idx_ty);
					let cond = lir::Expr::IntCondition {
						op: lir::IntConditionOp::Lt,
						flg2: lir::IntConditionFlg2::Unsigned,
						kind: idx_ty,
						lhs: cur,
						rhs: limit,
					}
					.emit(fbld)
					.unwrap();
					fbld.terminate(RawTerminator::Branch {
						cond: cond.into(),
						then_bb: body_bb,
						else_bb: exit_bb,
					});

					fbld.switch_to(body_bb);
					let eptr = fbld
						.emit(lir::Expr::GepDyn {
							target: place_ptr,
							kind: elem_lir_ty,
							idx: cur,
						})
						.unwrap();
					emit_drop_place(ctx, sum, fbld, eptr.into(), elem_hir_ty)?;
					let next = lir::Expr::IntArithmetic {
						op: lir::IntArithmeticOp::Add,
						flg: lir::IntArithmeticFlg::Overflow,
						flg2: lir::IntArithmeticFlg2::Unsigned,
						kind: idx_ty,
						lhs: cur,
						rhs: one,
					}
					.emit(fbld)
					.unwrap();
					fbld.build_store(idx_slot, idx_ty, next.into());
					fbld.terminate(RawTerminator::Jump(head_bb));

					fbld.switch_to(exit_bb);
				}
			}
		}
		hir::TypeKind::ItemVariant { .. } => {
			let payloads = variant_payloads(ctx, hir_ty);
			if payloads.iter().any(|&pty| type_needs_drop(ctx, pty)) {
				let shape = crate::VariantShape::of(ctx, sum, hir_ty)?;
				let done_bb = fbld.create_block();
				for (case_idx, pty) in payloads.into_iter().enumerate() {
					if !type_needs_drop(ctx, pty) {
						continue;
					}
					let is_case = shape.is(ctx, fbld, place_ptr, case_idx as u32);
					let drop_bb = fbld.create_block();
					let next_bb = fbld.create_block();
					fbld.terminate(RawTerminator::Branch {
						cond: is_case,
						then_bb: drop_bb,
						else_bb: next_bb,
					});

					fbld.switch_to(drop_bb);
					let pty_lir = TypeLow::low(ctx, sum, pty)?;
					if !is_zst_hir(ctx, pty) && !ctx.cre.get(pty_lir).layout.is_zst() {
						let payload_val = shape.payload(ctx, fbld, place_ptr, case_idx as u32);
						let slot = fbld.build_alloca(pty_lir);
						fbld.build_store(slot, pty_lir, payload_val);
						emit_drop_place(ctx, sum, fbld, slot, pty)?;
					}
					if !fbld.is_current_terminated() {
						fbld.terminate(RawTerminator::Jump(done_bb));
					}

					fbld.switch_to(next_bb);
				}
				fbld.terminate(RawTerminator::Jump(done_bb));
				fbld.switch_to(done_bb);
			}
		}
		_ => {}
	}

	Success(())
}

pub(crate) fn arch_uint_const(ctx: &Ctx, val: u64) -> Value {
	let bits = match ctx.cre.get(ctx.tin.ty_arch_uint()).layout.size() {
		Some(4) => 32,
		_ => 64,
	};
	Value::Const(lir::Const::int(bits, val as u128))
}

fn type_needs_drop(ctx: &Ctx, hir_ty: hir::TypeId) -> bool {
	let mut visiting = rustc_hash::FxHashSet::default();
	type_needs_drop_inner(ctx, hir_ty, &mut visiting)
}

fn type_needs_drop_inner(
	ctx: &Ctx,
	hir_ty: hir::TypeId,
	visiting: &mut rustc_hash::FxHashSet<hir::TypeId>,
) -> bool {
	if !visiting.insert(hir_ty) {
		return false;
	}
	let Some(mir_krate) = ctx.mir else {
		return false;
	};
	let ty_node = *ctx.get(hir_ty);
	if ty_node
		.path()
		.is_some_and(|path| mir_krate.drop_fns.contains_key(&path))
	{
		return true;
	}
	match ty_node.kind {
		hir::TypeKind::Array(elem, _) | hir::TypeKind::Range(elem) => {
			type_needs_drop_inner(ctx, elem, visiting)
		}
		hir::TypeKind::Tuple(elems) | hir::TypeKind::ItemTuple { fields: elems, .. } => ctx
			.get_krate(hir_ty.cid())
			.extra_get(elems)
			.any(|e| type_needs_drop_inner(ctx, e, visiting)),
		hir::TypeKind::Struct(fields) | hir::TypeKind::ItemStruct { fields, .. } => {
			let krate = ctx.get_krate(hir_ty.cid());
			krate.extra_get(fields).any(|fid| match *krate.get(fid) {
				hir::Thing::NamedType(_, fty) => type_needs_drop_inner(ctx, fty, visiting),
				_ => false,
			})
		}
		hir::TypeKind::ItemVariant { .. } => variant_payloads(ctx, hir_ty)
			.into_iter()
			.any(|pty| type_needs_drop_inner(ctx, pty, visiting)),
		_ => false,
	}
}

fn variant_payloads(ctx: &Ctx, ty: hir::TypeId) -> Vec<hir::TypeId> {
	let krate = ctx.get_krate(ty.cid());
	let hir::TypeKind::ItemVariant { cases, .. } = krate.get(ty).kind else {
		unreachable!()
	};
	krate
		.extra_get(cases)
		.map(|id| match *krate.get(id) {
			hir::Thing::Case(_, payload, _) => payload,
			_ => unreachable!(),
		})
		.collect()
}

fn operand_hir_ty(ctx: &Ctx, local_hir_tys: &[hir::TypeId], op: &mir::Operand) -> hir::TypeId {
	match op {
		mir::Operand::Copy(p) | mir::Operand::Move(p) => place_hir_ty(ctx, local_hir_tys, p),
		mir::Operand::Const(Some(eid)) => ctx.src.get(*eid).ety,
		mir::Operand::Const(None) => local_hir_tys[0],
	}
}

fn place_hir_ty(ctx: &Ctx, local_hir_tys: &[hir::TypeId], place: &mir::Place) -> hir::TypeId {
	let mut cur_ty = local_hir_tys[place.local.0 as usize];
	for proj in &place.proj {
		let krate = ctx.get_krate(cur_ty.cid());
		match (proj, krate.get(cur_ty).kind) {
			(
				mir::Projection::Deref,
				hir::TypeKind::Ref { kind, .. } | hir::TypeKind::Ptr { kind, .. },
			) => {
				cur_ty = kind;
			}
			(
				mir::Projection::Field(idx),
				hir::TypeKind::Struct(fields) | hir::TypeKind::ItemStruct { fields, .. },
			) => {
				let fid = krate.extra_get(fields).nth(*idx as usize).unwrap();
				let hir::Thing::NamedType(_, fty) = *ctx.get(fid) else {
					unreachable!()
				};
				cur_ty = fty;
			}
			(
				mir::Projection::Field(idx),
				hir::TypeKind::Tuple(elems) | hir::TypeKind::ItemTuple { fields: elems, .. },
			) => {
				cur_ty = krate.extra_get(elems).nth(*idx as usize).unwrap();
			}
			(
				mir::Projection::Index(_) | mir::Projection::ConstIndex(_),
				hir::TypeKind::Array(elem, _) | hir::TypeKind::Slice(elem),
			) => {
				cur_ty = elem;
			}
			(mir::Projection::VariantPayload(case), hir::TypeKind::ItemVariant { .. }) => {
				cur_ty = variant_payloads(ctx, cur_ty)[*case as usize];
			}
			_ => break,
		}
	}
	cur_ty
}

/// Computes the address (`Value` pointer) of `place` and its HIR type.
fn lower_place_ptr(
	ctx: &mut Ctx,
	sum: &mut Summary,
	fbld: &mut FunBuilder,
	local_hir_tys: &[hir::TypeId],
	place: &mir::Place,
) -> Status<(Value, hir::TypeId)> {
	let mut cur_ty = local_hir_tys[place.local.0 as usize];
	let mut cur_ptr = match fbld.get_local(place.local.0) {
		Some(LocalBinding::StackSlot(slot)) => slot,
		Some(LocalBinding::Value(val)) => {
			if place.proj.is_empty() {
				return Success((val, cur_ty));
			}
			// Spill value to temp slot if we need to project through it.
			let lty = TypeLow::low(ctx, sum, cur_ty)?;
			let slot = fbld.build_alloca(lty);
			fbld.build_store(slot, lty, val);
			slot
		}
		None => panic!("MIR local _{} not bound in LIR builder", place.local.0),
	};

	// A pointer read through another pointer is a volatile access of its own
	let mut through_ptr = false;
	for proj in &place.proj {
		let cur_kind = ctx.get(cur_ty).kind;
		match (proj, cur_kind) {
			(
				mir::Projection::Deref,
				hir::TypeKind::Ref { kind: inner, .. } | hir::TypeKind::Ptr { kind: inner, .. },
			) => {
				let ref_lir_ty = TypeLow::low(ctx, sum, cur_ty)?;
				let ref_val = fbld.build_load_as(cur_ptr, ref_lir_ty, place.volatile && through_ptr);
				through_ptr = true;
				if matches!(
					ctx.get(inner).kind,
					hir::TypeKind::Slice(..) | hir::TypeKind::Str
				) {
					// Fat pointer: extract data pointer (field 0).
					let ptr_ty = ctx.tin.ty_ptr(ctx.cre, sum, 0)?;
					let slot = fbld.build_alloca(ref_lir_ty);
					fbld.build_store(slot, ref_lir_ty, ref_val);
					let f0 = fbld
						.emit(lir::Expr::Gep {
							target: slot,
							kind: ref_lir_ty,
							idx: 0,
						})
						.unwrap();
					cur_ptr = fbld.build_load(f0.into(), ptr_ty);
				} else {
					cur_ptr = ref_val;
				}
				cur_ty = inner;
			}
			(
				mir::Projection::Field(idx),
				hir::TypeKind::Struct(fields) | hir::TypeKind::ItemStruct { fields, .. },
			) => {
				let struct_lir_ty = TypeLow::low(ctx, sum, cur_ty)?;
				let fptr = fbld
					.emit(lir::Expr::Gep {
						target: cur_ptr,
						kind: struct_lir_ty,
						idx: *idx,
					})
					.unwrap();
				cur_ptr = fptr.into();
				let fid = ctx
					.get_krate(cur_ty.cid())
					.extra_get(fields)
					.nth(*idx as usize)
					.unwrap();
				let hir::Thing::NamedType(_, fty) = *ctx.get(fid) else {
					unreachable!()
				};
				cur_ty = fty;
			}
			(
				mir::Projection::Field(idx),
				hir::TypeKind::Tuple(elems) | hir::TypeKind::ItemTuple { fields: elems, .. },
			) => {
				let tup_lir_ty = TypeLow::low(ctx, sum, cur_ty)?;
				let fptr = fbld
					.emit(lir::Expr::Gep {
						target: cur_ptr,
						kind: tup_lir_ty,
						idx: *idx,
					})
					.unwrap();
				cur_ptr = fptr.into();
				cur_ty = ctx
					.get_krate(cur_ty.cid())
					.extra_get(elems)
					.nth(*idx as usize)
					.unwrap();
			}
			(
				mir::Projection::Index(_) | mir::Projection::ConstIndex(_),
				hir::TypeKind::Array(elem, _) | hir::TypeKind::Slice(elem),
			) => {
				let idx_val = match *proj {
					mir::Projection::Index(local) => {
						let idx = mir::Operand::Copy(mir::Place::from_local(local));
						eval_operand(ctx, sum, fbld, local_hir_tys, &idx)?.unwrap()
					}
					mir::Projection::ConstIndex(idx) => arch_uint_const(ctx, idx),
					_ => unreachable!(),
				};
				let elem_lir_ty = TypeLow::low(ctx, sum, elem)?;
				let eptr = fbld
					.emit(lir::Expr::GepDyn {
						target: cur_ptr,
						kind: elem_lir_ty,
						idx: idx_val,
					})
					.unwrap();
				cur_ptr = eptr.into();
				cur_ty = elem;
			}
			(mir::Projection::VariantPayload(case), hir::TypeKind::ItemVariant { .. }) => {
				let shape = crate::VariantShape::of(ctx, sum, cur_ty)?;
				let cty = variant_payloads(ctx, cur_ty)[*case as usize];
				cur_ptr = shape
					.payload_place(ctx, fbld, cur_ptr, *case)
					.unwrap_or(Value::Const(lir::Const::Unit));
				cur_ty = cty;
			}
			_ => panic!("unsupported MIR projection {proj:?} on {cur_kind:?}"),
		}
	}

	Success((cur_ptr, cur_ty))
}

fn store_place(
	ctx: &mut Ctx,
	sum: &mut Summary,
	fbld: &mut FunBuilder,
	local_hir_tys: &[hir::TypeId],
	local_lir_tys: &[lir::TypeId],
	place: &mir::Place,
	val: Value,
) -> Status<()> {
	if place.is_local() {
		let lidx = place.local.0 as usize;
		if is_zst_hir(ctx, local_hir_tys[lidx]) {
			return Success(());
		}
		match fbld.get_local(place.local.0) {
			Some(LocalBinding::StackSlot(slot)) => {
				fbld.build_store(slot, local_lir_tys[lidx], val);
			}
			Some(LocalBinding::Value(_)) => {
				fbld.set_local_value(place.local.0, val);
			}
			None => panic!("MIR local _{} not bound", place.local.0),
		}
		return Success(());
	}
	let (ptr, hty) = lower_place_ptr(ctx, sum, fbld, local_hir_tys, place)?;
	if !is_zst_hir(ctx, hty) {
		let lty = TypeLow::low(ctx, sum, hty)?;
		fbld.build_store_as(ptr, lty, val, place.volatile);
	}
	Success(())
}

fn eval_operands(
	ctx: &mut Ctx,
	sum: &mut Summary,
	fbld: &mut FunBuilder,
	local_hir_tys: &[hir::TypeId],
	ops: &[mir::Operand],
) -> Status<Vec<Value>> {
	let mut vals = Vec::with_capacity(ops.len());
	for op in ops {
		let val = eval_operand(ctx, sum, fbld, local_hir_tys, op)?;
		vals.push(val.unwrap_or(Value::Const(lir::Const::Unit)));
	}
	Success(vals)
}

fn eval_operand(
	ctx: &mut Ctx,
	sum: &mut Summary,
	fbld: &mut FunBuilder,
	local_hir_tys: &[hir::TypeId],
	op: &mir::Operand,
) -> Status<Option<Value>> {
	match op {
		mir::Operand::Const(None) => Success(Some(Value::Const(lir::Const::Unit))),
		mir::Operand::Const(Some(eid)) => ExprLow::low(ctx, sum, fbld, *eid),
		mir::Operand::Copy(place) | mir::Operand::Move(place) => {
			if place.is_local() {
				let lidx = place.local.0 as usize;
				let hty = local_hir_tys[lidx];
				if is_zst_hir(ctx, hty) {
					return Success(Some(Value::Const(lir::Const::Unit)));
				}
				return match fbld.get_local(place.local.0) {
					Some(LocalBinding::Value(v)) => Success(Some(v)),
					Some(LocalBinding::StackSlot(slot)) => {
						let lty = TypeLow::low(ctx, sum, hty)?;
						Success(Some(fbld.build_load(slot, lty)))
					}
					None => panic!("MIR local _{} not bound", place.local.0),
				};
			}
			let (ptr, hty) = lower_place_ptr(ctx, sum, fbld, local_hir_tys, place)?;
			if matches!(ptr, Value::Const(lir::Const::Unit)) || is_zst_hir(ctx, hty) {
				Success(Some(Value::Const(lir::Const::Unit)))
			} else {
				let lty = TypeLow::low(ctx, sum, hty)?;
				Success(Some(fbld.build_load_as(ptr, lty, place.volatile)))
			}
		}
	}
}

fn eval_rvalue(
	ctx: &mut Ctx,
	sum: &mut Summary,
	fbld: &mut FunBuilder,
	local_hir_tys: &[hir::TypeId],
	rv: &mir::Rvalue,
) -> Status<Option<Value>> {
	match rv {
		mir::Rvalue::Use(op) => eval_operand(ctx, sum, fbld, local_hir_tys, op),

		mir::Rvalue::Ref { place, .. } => {
			// `&s.^` of a slice is `s`, with its length.
			if let [base @ .., mir::Projection::Deref] = &place.proj[..]
				&& let ty = place_hir_ty(ctx, local_hir_tys, place)
				&& matches!(
					ctx.get(ty).kind,
					hir::TypeKind::Slice(_) | hir::TypeKind::Str
				) {
				let mut whole = place.clone();
				whole.proj.truncate(base.len());
				let op = mir::Operand::Copy(whole);
				return eval_operand(ctx, sum, fbld, local_hir_tys, &op);
			}
			let (ptr, _) = lower_place_ptr(ctx, sum, fbld, local_hir_tys, place)?;
			Success(Some(ptr))
		}

		mir::Rvalue::Reborrow { place, .. } => eval_operand(
			ctx,
			sum,
			fbld,
			local_hir_tys,
			&mir::Operand::Copy(place.clone()),
		),

		mir::Rvalue::Aggregate { ty, kind, operands } => match kind {
			mir::AggregateKind::Variant(case) => {
				let shape = crate::VariantShape::of(ctx, sum, *ty)?;
				let val = if let Some(op) = operands.first() {
					eval_operand(ctx, sum, fbld, local_hir_tys, op)?.unwrap_or(Value::Const(lir::Const::Unit))
				} else {
					Value::Const(lir::Const::Unit)
				};
				let slot = fbld.build_alloca(shape.ty());
				shape.store(ctx, fbld, slot, *case, val);
				Success(Some(fbld.build_load(slot, shape.ty())))
			}
			mir::AggregateKind::Array => {
				let vals = eval_operands(ctx, sum, fbld, local_hir_tys, operands)?;
				Success(Some(ExprLow::build_seq(ctx, sum, fbld, *ty, vals)?))
			}
			mir::AggregateKind::Struct | mir::AggregateKind::Tuple => {
				let agg_ty = TypeLow::low(ctx, sum, *ty)?;
				if is_zst_hir(ctx, *ty) {
					return Success(Some(Value::Const(lir::Const::Unit)));
				}
				let field_hir_tys: Vec<hir::TypeId> = match ctx.get(*ty).kind {
					hir::TypeKind::Struct(fields) | hir::TypeKind::ItemStruct { fields, .. } => ctx
						.get_krate(ty.cid())
						.extra_get(fields)
						.filter_map(|fid| match *ctx.get(fid) {
							hir::Thing::NamedType(_, fty) => Some(fty),
							_ => None,
						})
						.collect(),
					hir::TypeKind::Tuple(elems) | hir::TypeKind::ItemTuple { fields: elems, .. } => {
						ctx.get_krate(ty.cid()).extra_get(elems).collect()
					}
					_ => Vec::new(),
				};
				let slot = fbld.build_alloca(agg_ty);
				for (i, (op, fty)) in operands.iter().zip(field_hir_tys.iter()).enumerate() {
					let v = eval_operand(ctx, sum, fbld, local_hir_tys, op)?
						.unwrap_or(Value::Const(lir::Const::Unit));
					if !is_zst_hir(ctx, *fty) {
						let f_lir_ty = TypeLow::low(ctx, sum, *fty)?;
						let fptr = fbld
							.emit(lir::Expr::Gep {
								target: slot,
								kind: agg_ty,
								idx: i as u32,
							})
							.unwrap();
						fbld.build_store(fptr.into(), f_lir_ty, v);
					}
				}
				Success(Some(fbld.build_load(slot, agg_ty)))
			}
		},

		mir::Rvalue::Unary { expr, op } => eval_unary(ctx, sum, fbld, local_hir_tys, *expr, op),

		mir::Rvalue::Binary { expr, lhs, rhs } => {
			eval_binary(ctx, sum, fbld, local_hir_tys, *expr, lhs, rhs)
		}

		mir::Rvalue::Cast { expr, op } => eval_cast(ctx, sum, fbld, local_hir_tys, *expr, op),

		mir::Rvalue::Op { expr, ops } => eval_op(ctx, sum, fbld, local_hir_tys, *expr, ops),
	}
}

fn eval_unary(
	ctx: &mut Ctx,
	sum: &mut Summary,
	fbld: &mut FunBuilder,
	local_hir_tys: &[hir::TypeId],
	expr_id: hir::ExprId,
	op: &mir::Operand,
) -> Status<Option<Value>> {
	let it = *ctx.src.get(expr_id);
	let val = eval_operand(ctx, sum, fbld, local_hir_tys, op)?.unwrap();
	let op_hir_ty = operand_hir_ty(ctx, local_hir_tys, op);
	let kind = TypeLow::low(ctx, sum, it.ety)?;

	match it.kind {
		hir::ExprKind::IntNeg(_) => {
			let zero = match ctx.get(op_hir_ty).kind {
				hir::TypeKind::Vector(elem, _) | hir::TypeKind::VScale(elem) => {
					let sz = int_zero(ctx, elem).push(ctx.cre);
					let args = ctx.cre.extra(&[sz]);
					lir::Expr::Simd {
						op: lir::SimdOp::Splat,
						vec_ty: kind,
						ret_ty: kind,
						args,
					}
					.emit(fbld)
					.unwrap()
					.into()
				}
				_ => int_zero(ctx, op_hir_ty),
			};
			let res = lir::Expr::IntArithmetic {
				op: lir::IntArithmeticOp::Sub,
				flg: lir::IntArithmeticFlg::Overflow,
				flg2: lir::IntArithmeticFlg2::Signed,
				kind,
				lhs: zero,
				rhs: val,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::IntNot(_) | hir::ExprKind::BoolNot(_) | hir::ExprKind::IntSwapBytes(_) => {
			let res = lir::Expr::IntUnary {
				op: match it.kind {
					hir::ExprKind::IntSwapBytes(_) => lir::IntUnaryOp::SwapBytes,
					_ => lir::IntUnaryOp::Not,
				},
				kind,
				val,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::IntAbs(_) => {
			let is_signed = matches!(
				ctx.get(op_hir_ty).kind,
				hir::TypeKind::Int(_, true) | hir::TypeKind::ArchInt(true)
			);
			if !is_signed {
				return Success(Some(val));
			}
			let zero = int_zero(ctx, op_hir_ty);
			let neg = lir::Expr::IntArithmetic {
				op: lir::IntArithmeticOp::Sub,
				flg: lir::IntArithmeticFlg::Overflow,
				flg2: lir::IntArithmeticFlg2::Signed,
				kind,
				lhs: zero,
				rhs: val,
			}
			.emit(fbld)
			.unwrap();
			let is_neg = lir::Expr::IntCondition {
				op: lir::IntConditionOp::Lt,
				flg2: lir::IntConditionFlg2::Signed,
				kind,
				lhs: val,
				rhs: zero,
			}
			.emit(fbld)
			.unwrap();
			let slot = fbld.build_alloca(kind);
			let then_bb = fbld.create_block();
			let else_bb = fbld.create_block();
			let merge_bb = fbld.create_block();
			fbld.terminate(RawTerminator::Branch {
				cond: is_neg.into(),
				then_bb,
				else_bb,
			});
			fbld.switch_to(then_bb);
			fbld.build_store(slot, kind, neg.into());
			fbld.terminate(RawTerminator::Jump(merge_bb));
			fbld.switch_to(else_bb);
			fbld.build_store(slot, kind, val);
			fbld.terminate(RawTerminator::Jump(merge_bb));
			fbld.switch_to(merge_bb);
			Success(Some(fbld.build_load(slot, kind)))
		}
		hir::ExprKind::FloatNeg(_) => {
			let res = lir::Expr::FloatUnary {
				op: lir::FloatUnaryOp::Neg,
				kind,
				val,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::FloatAbs(_) => {
			let res = lir::Expr::FloatUnary {
				op: lir::FloatUnaryOp::Abs,
				kind,
				val,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::FloatSqrt(_) => {
			let res = lir::Expr::FloatUnary {
				op: lir::FloatUnaryOp::Sqrt,
				kind,
				val,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::FloatFn(f, _) => {
			let mop = match f {
				hir::FloatFn::Floor => lir::FloatUnaryOp::Floor,
				hir::FloatFn::Ceil => lir::FloatUnaryOp::Ceil,
				hir::FloatFn::Sin => lir::FloatUnaryOp::Sin,
				hir::FloatFn::Cos => lir::FloatUnaryOp::Cos,
				hir::FloatFn::Exp => lir::FloatUnaryOp::Exp,
				hir::FloatFn::Exp2 => lir::FloatUnaryOp::Exp2,
				hir::FloatFn::Log => lir::FloatUnaryOp::Log,
				hir::FloatFn::Log2 => lir::FloatUnaryOp::Log2,
				hir::FloatFn::Fwidth => lir::FloatUnaryOp::Fwidth,
				hir::FloatFn::Dpdx => lir::FloatUnaryOp::Dpdx,
				hir::FloatFn::Dpdy => lir::FloatUnaryOp::Dpdy,
			};
			let res = lir::Expr::FloatUnary { op: mop, kind, val }
				.emit(fbld)
				.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::FatPtrLen(_) => {
			let fatptr = TypeLow::low(ctx, sum, op_hir_ty)?;
			let arch_uint = ctx.tin.ty_arch_uint();
			let slot = fbld.build_alloca(fatptr);
			fbld.build_store(slot, fatptr, val);
			let f1 = fbld
				.emit(lir::Expr::Gep {
					target: slot,
					kind: fatptr,
					idx: 1,
				})
				.unwrap();
			Success(Some(fbld.build_load(f1.into(), arch_uint)))
		}
		hir::ExprKind::FatPtrData(_) => {
			let fatptr = TypeLow::low(ctx, sum, op_hir_ty)?;
			let ptr_ty = ctx.tin.ty_ptr(ctx.cre, sum, 0)?;
			let slot = fbld.build_alloca(fatptr);
			fbld.build_store(slot, fatptr, val);
			let f0 = fbld
				.emit(lir::Expr::Gep {
					target: slot,
					kind: fatptr,
					idx: 0,
				})
				.unwrap();
			Success(Some(fbld.build_load(f0.into(), ptr_ty)))
		}
		hir::ExprKind::StrAsBytes(_) => Success(Some(val)),
		hir::ExprKind::VariantIs { case, .. } => {
			let shape = crate::VariantShape::of(ctx, sum, op_hir_ty)?;
			let slot = fbld.build_alloca(shape.ty());
			fbld.build_store(slot, shape.ty(), val);
			Success(Some(shape.is(ctx, fbld, slot, case)))
		}
		hir::ExprKind::GpuNonUniform(_) => {
			let res = lir::Expr::NonUniform { kind, val }.emit(fbld).unwrap();
			Success(Some(res.into()))
		}
		other => unreachable!("unexpected MIR Unary expr: {other:?}"),
	}
}

fn eval_binary(
	ctx: &mut Ctx,
	sum: &mut Summary,
	fbld: &mut FunBuilder,
	local_hir_tys: &[hir::TypeId],
	expr_id: hir::ExprId,
	lhs_op: &mir::Operand,
	rhs_op: &mir::Operand,
) -> Status<Option<Value>> {
	let it = *ctx.src.get(expr_id);
	let lhs = eval_operand(ctx, sum, fbld, local_hir_tys, lhs_op)?.unwrap();
	let rhs = eval_operand(ctx, sum, fbld, local_hir_tys, rhs_op)?.unwrap();
	let lhs_hir_ty = operand_hir_ty(ctx, local_hir_tys, lhs_op);
	let lhs_lir_ty = TypeLow::low(ctx, sum, lhs_hir_ty)?;
	let scalar_hir_ty = match ctx.get(lhs_hir_ty).kind {
		hir::TypeKind::Vector(e, _) | hir::TypeKind::VScale(e) => e,
		_ => lhs_hir_ty,
	};
	let is_signed = matches!(
		ctx.get(scalar_hir_ty).kind,
		hir::TypeKind::Int(_, true) | hir::TypeKind::ArchInt(true)
	);

	match it.kind {
		hir::ExprKind::IntArithmetic { op, flg, .. }
		| hir::ExprKind::AssignIntArithmetic { op, flg, .. } => {
			let mop = match op {
				hir::IntArithmeticOp::Add => lir::IntArithmeticOp::Add,
				hir::IntArithmeticOp::Sub => lir::IntArithmeticOp::Sub,
				hir::IntArithmeticOp::Mul => lir::IntArithmeticOp::Mul,
				hir::IntArithmeticOp::Div => lir::IntArithmeticOp::Div,
				hir::IntArithmeticOp::Rem => lir::IntArithmeticOp::Rem,
			};
			let flg = match flg {
				hir::IntArithmeticFlg::Overflow => lir::IntArithmeticFlg::Overflow,
				hir::IntArithmeticFlg::Checked => lir::IntArithmeticFlg::Checked,
				hir::IntArithmeticFlg::Saturating => lir::IntArithmeticFlg::Saturating,
			};
			let flg2 = if is_signed {
				lir::IntArithmeticFlg2::Signed
			} else {
				lir::IntArithmeticFlg2::Unsigned
			};
			let res = lir::Expr::IntArithmetic {
				op: mop,
				flg,
				flg2,
				kind: lhs_lir_ty,
				lhs,
				rhs,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::IntLogic { op, .. } | hir::ExprKind::AssignIntLogic { op, .. } => {
			let mop = match op {
				hir::IntLogicOp::And => lir::IntLogicOp::And,
				hir::IntLogicOp::Or => lir::IntLogicOp::Or,
				hir::IntLogicOp::Xor => lir::IntLogicOp::Xor,
				hir::IntLogicOp::Shl => lir::IntLogicOp::Shl,
				hir::IntLogicOp::Shr => lir::IntLogicOp::Shr,
			};
			let res = lir::Expr::IntLogic {
				op: mop,
				kind: lhs_lir_ty,
				lhs,
				rhs,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::IntCondition { op, .. } => {
			let mop = match op {
				hir::IntConditionOp::Eq => lir::IntConditionOp::Eq,
				hir::IntConditionOp::Ne => lir::IntConditionOp::Ne,
				hir::IntConditionOp::Lt => lir::IntConditionOp::Lt,
				hir::IntConditionOp::Gt => lir::IntConditionOp::Gt,
				hir::IntConditionOp::LtEq => lir::IntConditionOp::LtEq,
				hir::IntConditionOp::GtEq => lir::IntConditionOp::GtEq,
			};
			let flg2 = if is_signed {
				lir::IntConditionFlg2::Signed
			} else {
				lir::IntConditionFlg2::Unsigned
			};
			let res = lir::Expr::IntCondition {
				op: mop,
				flg2,
				kind: lhs_lir_ty,
				lhs,
				rhs,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::IntMin(..) | hir::ExprKind::IntMax(..) => {
			let is_min = matches!(it.kind, hir::ExprKind::IntMin(..));
			let flg2 = if is_signed {
				lir::IntConditionFlg2::Signed
			} else {
				lir::IntConditionFlg2::Unsigned
			};
			let cmp = lir::Expr::IntCondition {
				op: if is_min {
					lir::IntConditionOp::Lt
				} else {
					lir::IntConditionOp::Gt
				},
				flg2,
				kind: lhs_lir_ty,
				lhs,
				rhs,
			}
			.emit(fbld)
			.unwrap();
			let slot = fbld.build_alloca(lhs_lir_ty);
			let then_bb = fbld.create_block();
			let else_bb = fbld.create_block();
			let merge_bb = fbld.create_block();
			fbld.terminate(RawTerminator::Branch {
				cond: cmp.into(),
				then_bb,
				else_bb,
			});
			fbld.switch_to(then_bb);
			fbld.build_store(slot, lhs_lir_ty, lhs);
			fbld.terminate(RawTerminator::Jump(merge_bb));
			fbld.switch_to(else_bb);
			fbld.build_store(slot, lhs_lir_ty, rhs);
			fbld.terminate(RawTerminator::Jump(merge_bb));
			fbld.switch_to(merge_bb);
			Success(Some(fbld.build_load(slot, lhs_lir_ty)))
		}
		hir::ExprKind::FloatArithmetic { op, .. } | hir::ExprKind::AssignFloatArithmetic { op, .. } => {
			let mop = match op {
				hir::FloatArithmeticOp::Add => lir::FloatArithmeticOp::Add,
				hir::FloatArithmeticOp::Sub => lir::FloatArithmeticOp::Sub,
				hir::FloatArithmeticOp::Mul => lir::FloatArithmeticOp::Mul,
				hir::FloatArithmeticOp::Div => lir::FloatArithmeticOp::Div,
				hir::FloatArithmeticOp::Rem => lir::FloatArithmeticOp::Rem,
			};
			let res = lir::Expr::FloatArithmetic {
				op: mop,
				kind: lhs_lir_ty,
				lhs,
				rhs,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::FloatMin(..) => {
			let res = lir::Expr::FloatArithmetic {
				op: lir::FloatArithmeticOp::Min,
				kind: lhs_lir_ty,
				lhs,
				rhs,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::FloatMax(..) => {
			let res = lir::Expr::FloatArithmetic {
				op: lir::FloatArithmeticOp::Max,
				kind: lhs_lir_ty,
				lhs,
				rhs,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::FloatCondition { op, .. } => {
			let (mop, flg) = match op {
				hir::FloatConditionOp::Eq => (lir::FloatConditionOp::Eq, lir::FloatConditionFlg::Ordered),
				hir::FloatConditionOp::Ne => (lir::FloatConditionOp::Ne, lir::FloatConditionFlg::Unordered),
				hir::FloatConditionOp::Lt => (lir::FloatConditionOp::Lt, lir::FloatConditionFlg::Ordered),
				hir::FloatConditionOp::Gt => (lir::FloatConditionOp::Gt, lir::FloatConditionFlg::Ordered),
				hir::FloatConditionOp::LtEq => {
					(lir::FloatConditionOp::LtEq, lir::FloatConditionFlg::Ordered)
				}
				hir::FloatConditionOp::GtEq => {
					(lir::FloatConditionOp::GtEq, lir::FloatConditionFlg::Ordered)
				}
			};
			let res = lir::Expr::FloatCondition {
				op: mop,
				flg,
				kind: lhs_lir_ty,
				lhs,
				rhs,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::BoolCondition { op, .. } => {
			let mop = match op {
				hir::BoolConditionOp::Eq => lir::IntConditionOp::Eq,
				hir::BoolConditionOp::Ne => lir::IntConditionOp::Ne,
			};
			let res = lir::Expr::IntCondition {
				op: mop,
				flg2: lir::IntConditionFlg2::Unsigned,
				kind: lhs_lir_ty,
				lhs,
				rhs,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::BoolLogic { op, .. } => {
			let mop = match op {
				hir::BoolLogicOp::And => lir::IntLogicOp::And,
				hir::BoolLogicOp::Or => lir::IntLogicOp::Or,
				hir::BoolLogicOp::Xor => lir::IntLogicOp::Xor,
			};
			let res = lir::Expr::IntLogic {
				op: mop,
				kind: lhs_lir_ty,
				lhs,
				rhs,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::SliceFromRaw { .. } => Success(Some(ExprLow::slice(ctx, sum, fbld, lhs, rhs)?)),
		other => unreachable!("unexpected MIR Binary expr: {other:?}"),
	}
}

fn eval_cast(
	ctx: &mut Ctx,
	sum: &mut Summary,
	fbld: &mut FunBuilder,
	local_hir_tys: &[hir::TypeId],
	expr_id: hir::ExprId,
	op: &mir::Operand,
) -> Status<Option<Value>> {
	let it = *ctx.src.get(expr_id);
	let val = eval_operand(ctx, sum, fbld, local_hir_tys, op)?;
	let src_hir_ty = operand_hir_ty(ctx, local_hir_tys, op);
	let dst_lir_ty = TypeLow::low(ctx, sum, it.ety)?;

	match it.kind {
		hir::ExprKind::IntCast(_) => {
			let v = val.unwrap();
			let src_repr = match ctx.get(src_hir_ty).kind {
				hir::TypeKind::ItemEnum { repr, .. } | hir::TypeKind::ItemFlag { repr, .. } => repr,
				_ => src_hir_ty,
			};
			let signed = match ctx.get(src_repr).kind {
				hir::TypeKind::Int(_, signed) | hir::TypeKind::ArchInt(signed) => signed,
				_ => false,
			};
			let res = lir::Expr::IntCast {
				kind: dst_lir_ty,
				val: v,
				signed,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::FloatCast(_) => {
			let v = val.unwrap();
			let res = lir::Expr::FloatCast {
				kind: dst_lir_ty,
				val: v,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::IntToFloatCast(_) => {
			let v = val.unwrap();
			let signed = match ctx.get(src_hir_ty).kind {
				hir::TypeKind::Int(_, signed) | hir::TypeKind::ArchInt(signed) => signed,
				_ => false,
			};
			let res = lir::Expr::IntToFloatCast {
				kind: dst_lir_ty,
				val: v,
				signed,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::FloatToIntCast(_) => {
			let v = val.unwrap();
			let signed = match ctx.get(it.ety).kind {
				hir::TypeKind::Int(_, signed) | hir::TypeKind::ArchInt(signed) => signed,
				_ => false,
			};
			let res = lir::Expr::FloatToIntCast {
				kind: dst_lir_ty,
				val: v,
				signed,
			}
			.emit(fbld)
			.unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::CastToIfaceRef {
			ref_of_type,
			target_iface,
			..
		} => {
			let data_ptr = val.unwrap();
			let vmt = Value::GlobalRef(SymbLow::get_or_low_vmt(
				ctx,
				sum,
				ref_of_type,
				target_iface,
			)?);
			let ptr_ty = ctx.tin.ty_ptr(ctx.cre, sum, 0)?;
			let fatptr = ctx.tin.ty_fatptr(ctx.cre, sum, 0)?;
			let slot = fbld.build_alloca(fatptr);
			let f0 = fbld
				.emit(lir::Expr::Gep {
					target: slot,
					kind: fatptr,
					idx: 0,
				})
				.unwrap();
			fbld.build_store(f0.into(), ptr_ty, data_ptr);
			let f1 = fbld
				.emit(lir::Expr::Gep {
					target: slot,
					kind: fatptr,
					idx: 1,
				})
				.unwrap();
			fbld.build_store(f1.into(), ptr_ty, vmt);
			Success(Some(fbld.build_load(slot, fatptr)))
		}
		hir::ExprKind::CastToSlice(_) => {
			let len = ExprLow::array_len(ctx, sum, src_hir_ty)?;
			Success(Some(ExprLow::slice(ctx, sum, fbld, val.unwrap(), len)?))
		}
		hir::ExprKind::CastToTrait { .. } => Success(val),
		hir::ExprKind::CastToPtr { .. } => {
			if let hir::TypeKind::Ref { kind: inner, .. } = ctx.get(src_hir_ty).kind
				&& matches!(ctx.get(inner).kind, hir::TypeKind::Str)
				&& let Some(fat_val) = val
			{
				let fatptr = TypeLow::low(ctx, sum, src_hir_ty)?;
				let ptr = ctx.tin.ty_ptr(ctx.cre, sum, 0)?;
				let slot = fbld.build_alloca(fatptr);
				fbld.build_store(slot, fatptr, fat_val);
				let f0 = fbld
					.emit(lir::Expr::Gep {
						target: slot,
						kind: fatptr,
						idx: 0,
					})
					.unwrap();
				Success(Some(fbld.build_load(f0.into(), ptr)))
			} else if matches!(
				ctx.get(src_hir_ty).kind,
				hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(..)
			) && let Some(int_val) = val
			{
				let res = lir::Expr::IntToPtr {
					kind: dst_lir_ty,
					val: int_val,
				}
				.emit(fbld)
				.unwrap();
				Success(Some(res.into()))
			} else {
				Success(val)
			}
		}
		other => unreachable!("unexpected MIR Cast expr: {other:?}"),
	}
}

fn eval_op(
	ctx: &mut Ctx,
	sum: &mut Summary,
	fbld: &mut FunBuilder,
	local_hir_tys: &[hir::TypeId],
	expr_id: hir::ExprId,
	ops: &[mir::Operand],
) -> Status<Option<Value>> {
	let it = *ctx.src.get(expr_id);
	match it.kind {
		hir::ExprKind::Syscall { .. } => {
			let mut vals = Vec::with_capacity(ops.len());
			for op in ops {
				vals.push(eval_operand(ctx, sum, fbld, local_hir_tys, op)?.unwrap());
			}
			let nr = vals[0];
			let rest: Vec<_> = vals.into_iter().skip(1).map(|v| v.push(ctx.cre)).collect();
			let args = ctx.cre.extra(&rest);
			let ret = ctx.tin.ty_arch_int();
			let res = lir::Expr::Syscall { nr, args, ret }.emit(fbld).unwrap();
			Success(Some(res.into()))
		}
		hir::ExprKind::Atomic {
			op,
			order,
			fail_order,
			..
		} => {
			let mut vals = Vec::with_capacity(ops.len());
			for op in ops {
				vals.push(eval_operand(ctx, sum, fbld, local_hir_tys, op)?.unwrap());
			}
			let ptr_ty = operand_hir_ty(ctx, local_hir_tys, &ops[0]);
			let hir::TypeKind::Ref { kind, .. } = ctx.get(ptr_ty).kind else {
				unreachable!()
			};
			let kind = TypeLow::low(ctx, sum, kind)?;
			let atomic = AtomicLow {
				op,
				order,
				fail_order,
			};
			Success(Some(atomic.emit(ctx, fbld, kind, vals[0], &vals[1..])))
		}
		hir::ExprKind::Repeat { .. } => {
			let vals = eval_operands(ctx, sum, fbld, local_hir_tys, ops)?;
			Success(Some(ExprLow::build_seq(ctx, sum, fbld, it.ety, vals)?))
		}
		hir::ExprKind::Simd { op, vec_ty, .. } => {
			let mut vals = Vec::with_capacity(ops.len());
			for op in ops {
				vals.push(eval_operand(ctx, sum, fbld, local_hir_tys, op)?.unwrap());
			}
			let arg_ids: Vec<_> = vals.into_iter().map(|v| v.push(ctx.cre)).collect();
			let args = ctx.cre.extra(&arg_ids);
			let vec_lir_ty = TypeLow::low(ctx, sum, vec_ty)?;
			let ret_lir_ty = TypeLow::low(ctx, sum, it.ety)?;
			let lop = map_simd_op(op);
			let res = lir::Expr::Simd {
				op: lop,
				vec_ty: vec_lir_ty,
				ret_ty: ret_lir_ty,
				args,
			}
			.emit(fbld);
			Success(res.map(Into::into))
		}
		hir::ExprKind::VecMath { op, .. } => {
			let vals = eval_operands(ctx, sum, fbld, local_hir_tys, ops)?;
			Success(Some(ExprLow::vec_math(ctx, sum, fbld, it.ety, op, vals)?))
		}
		hir::ExprKind::Texture { op, .. } => {
			let args = eval_args(ctx, sum, fbld, local_hir_tys, ops)?;
			let kind = TypeLow::low(ctx, sum, it.ety)?;
			let op = map_tex_op(op);
			let res = lir::Expr::Texture { op, kind, args }.emit(fbld);
			Success(res.map(Into::into))
		}
		hir::ExprKind::Subgroup { op, .. } => {
			let args = eval_args(ctx, sum, fbld, local_hir_tys, ops)?;
			let kind = TypeLow::low(ctx, sum, it.ety)?;
			let op = map_subgroup_op(op);
			let res = lir::Expr::Subgroup { op, kind, args }.emit(fbld);
			Success(res.map(Into::into))
		}
		hir::ExprKind::AtomicFence(order) => Success(Some(AtomicLow::fence(fbld, order))),
		other => unreachable!("unexpected MIR Op expr: {other:?}"),
	}
}

fn eval_args(
	ctx: &mut Ctx,
	sum: &mut Summary,
	fbld: &mut FunBuilder,
	local_hir_tys: &[hir::TypeId],
	ops: &[mir::Operand],
) -> Status<lir::ValueRng> {
	let vals = eval_operands(ctx, sum, fbld, local_hir_tys, ops)?;
	let ids: Vec<_> = vals.into_iter().map(|v| v.push(ctx.cre)).collect();
	Success(ctx.cre.extra(&ids))
}

pub(crate) fn map_simd_op(op: hir::SimdOp) -> lir::SimdOp {
	match op {
		hir::SimdOp::Splat => lir::SimdOp::Splat,
		hir::SimdOp::Zero => lir::SimdOp::Zero,
		hir::SimdOp::Lanes => lir::SimdOp::Lanes,
		hir::SimdOp::FromArray => lir::SimdOp::FromArray,
		hir::SimdOp::ToArray => lir::SimdOp::ToArray,
		hir::SimdOp::Load => lir::SimdOp::Load,
		hir::SimdOp::Store => lir::SimdOp::Store,
		hir::SimdOp::LoadMasked => lir::SimdOp::LoadMasked,
		hir::SimdOp::StoreMasked => lir::SimdOp::StoreMasked,
		hir::SimdOp::WhileLt => lir::SimdOp::WhileLt,
		hir::SimdOp::Eq => lir::SimdOp::Eq,
		hir::SimdOp::Ne => lir::SimdOp::Ne,
		hir::SimdOp::Lt => lir::SimdOp::Lt,
		hir::SimdOp::Le => lir::SimdOp::Le,
		hir::SimdOp::Gt => lir::SimdOp::Gt,
		hir::SimdOp::Ge => lir::SimdOp::Ge,
		hir::SimdOp::Select => lir::SimdOp::Select,
		hir::SimdOp::Any => lir::SimdOp::Any,
		hir::SimdOp::All => lir::SimdOp::All,
		hir::SimdOp::ToBitmask => lir::SimdOp::ToBitmask,
		hir::SimdOp::Fma => lir::SimdOp::Fma,
		hir::SimdOp::Abs => lir::SimdOp::Abs,
		hir::SimdOp::Sqrt => lir::SimdOp::Sqrt,
		hir::SimdOp::Min => lir::SimdOp::Min,
		hir::SimdOp::Max => lir::SimdOp::Max,
		hir::SimdOp::ReduceSum => lir::SimdOp::ReduceSum,
		hir::SimdOp::ReduceMin => lir::SimdOp::ReduceMin,
		hir::SimdOp::ReduceMax => lir::SimdOp::ReduceMax,
		hir::SimdOp::ReduceAnd => lir::SimdOp::ReduceAnd,
		hir::SimdOp::ReduceOr => lir::SimdOp::ReduceOr,
		hir::SimdOp::ReduceXor => lir::SimdOp::ReduceXor,
		hir::SimdOp::Extract => lir::SimdOp::Extract,
		hir::SimdOp::Insert => lir::SimdOp::Insert,
	}
}

#[allow(clippy::too_many_arguments)]
fn emit_iface_call(
	ctx: &mut Ctx,
	sum: &mut Summary,
	fbld: &mut FunBuilder,
	fat_val: Value,
	this_hir_ty: hir::TypeId,
	iface_ty: hir::TypeId,
	method_idx: u32,
	fn_ty: hir::TypeId,
	user_args: &[Value],
) -> Status<Value> {
	let fatptr_ty = TypeLow::low(ctx, sum, this_hir_ty)?;
	let ptr_ty = ctx.tin.ty_ptr(ctx.cre, sum, 0)?;

	let slot = fbld.build_alloca(fatptr_ty);
	fbld.build_store(slot, fatptr_ty, fat_val);
	let f0 = fbld
		.emit(lir::Expr::Gep {
			target: slot,
			kind: fatptr_ty,
			idx: 0,
		})
		.unwrap();
	let data_ptr = fbld.build_load(f0.into(), ptr_ty);
	let f1 = fbld
		.emit(lir::Expr::Gep {
			target: slot,
			kind: fatptr_ty,
			idx: 1,
		})
		.unwrap();
	let vmt_ptr = fbld.build_load(f1.into(), ptr_ty);

	let vmt_ty = TypeLow::low(ctx, sum, iface_ty)?;
	let fn_slot = fbld
		.emit(lir::Expr::Gep {
			target: vmt_ptr,
			kind: vmt_ty,
			idx: 3 + method_idx,
		})
		.unwrap();
	let fn_ptr = fbld.build_load(fn_slot.into(), ptr_ty);

	let hir::TypeKind::Fun {
		args: param_rng,
		ret: ret_hir,
		..
	} = ctx.get(fn_ty).kind
	else {
		unreachable!()
	};
	let param_hirs: Vec<hir::TypeId> = {
		let krate = ctx.get_krate(fn_ty.cid());
		krate
			.extra_get(param_rng)
			.map(|pid| {
				let hir::Thing::NamedType(_, pty) = *krate.get(pid) else {
					unreachable!()
				};
				pty
			})
			.collect()
	};
	let mut mir_param_tys = Vec::with_capacity(1 + param_hirs.len());
	mir_param_tys.push(ptr_ty);
	for pty in param_hirs {
		mir_param_tys.push(TypeLow::low(ctx, sum, pty)?);
	}
	let mir_ret_ty = TypeLow::low(ctx, sum, ret_hir)?;
	let mir_args_rng = ctx.cre.extra(&mir_param_tys);
	let mir_fn_ty = lir::Type {
		kind: lir::TypeKind::Fun {
			args: mir_args_rng,
			ret: mir_ret_ty,
		},
		layout: lir::Layout::new_sst(8, 8),
	}
	.push(ctx.cre);

	let mut call_args = Vec::with_capacity(1 + user_args.len());
	call_args.push(data_ptr.push(ctx.cre));
	for &v in user_args {
		call_args.push(v.push(ctx.cre));
	}
	let args_rng = ctx.cre.extra(&call_args);

	let res = lir::Expr::CallIndirect {
		callee: fn_ptr,
		fn_ty: mir_fn_ty,
		args: args_rng,
	}
	.emit(fbld)
	.unwrap();
	Success(res.into())
}

fn int_zero(ctx: &Ctx, ty: hir::TypeId) -> Value {
	match ctx.get(ty).kind {
		hir::TypeKind::Int(bits, _) => Value::Const(lir::Const::int(bits, 0)),
		hir::TypeKind::ArchInt(_) => {
			let bits = match ctx.cre.get(ctx.tin.ty_arch_int()).layout.size() {
				Some(4) => 32,
				_ => 64,
			};
			Value::Const(lir::Const::int(bits, 0))
		}
		_ => Value::Const(lir::Const::int(32, 0)),
	}
}
