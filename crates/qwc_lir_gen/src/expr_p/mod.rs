// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_comptime::{Evaluator, GetConst};
use qwc_diagnostic::{
	Status::{self, Success},
	Summary,
};
use qwc_hir as hir;
use qwc_lir::{self as mir, PushOkApi, Value};
use qwc_string_interner::Sid;

use crate::{
	AtomicLow, FunBuilder, Ctx, SymbLow,
	builder::{ExprEmit, LoopTargets, RawMerge, RawTerminator},
	type_p::TypeLow,
};

mod bool_p;
mod cast_p;
mod float_p;
mod integer_p;
mod route_p;


pub struct ExprLow;

impl ExprLow {
	/// A reference to the `len` elements from `ptr` on.
	pub fn slice(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		ptr: Value,
		len: Value,
	) -> Status<Value> {
		let fatptr = ctx.tin.ty_fatptrint(ctx.cre, sum, 0)?;
		let fields = [
			(ctx.tin.ty_ptr(ctx.cre, sum, 0)?, ptr),
			(ctx.tin.ty_arch_uint(), len),
		];
		let slot = bbld.build_alloca(fatptr);
		for (idx, (kind, val)) in fields.into_iter().enumerate() {
			let field = bbld
				.emit(mir::Expr::Gep {
					target: slot,
					kind: fatptr,
					idx: idx as u32,
				})
				.unwrap();
			bbld.build_store(field.into(), kind, val);
		}
		Success(bbld.build_load(slot, fatptr))
	}

	/// The length of the array the reference type `ty` refers to.
	pub fn array_len(ctx: &mut Ctx, sum: &mut Summary, ty: hir::TypeId) -> Status<Value> {
		let hir::TypeKind::Ref { kind, .. } = ctx.get(ty).kind else {
			unreachable!()
		};
		let hir::TypeKind::Array(_, len) = ctx.get(kind).kind else {
			unreachable!()
		};
		let len = Evaluator::new(ctx.src, ctx.deps)
			.eval(sum, len)?
			.get_u64(sum)?;
		Success(crate::mir_body::arch_uint_const(ctx, len))
	}

	pub fn low(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		id: hir::ExprId,
	) -> Status<Option<Value>> {
		let it = ctx.src.get(id);

		use hir::ExprKind::*;

		let it = match it.kind {
			// Const
			Const(hir::Const::Array(_, rng)) => {
				let vals = Self::low_items(ctx, sum, bbld, rng)?;
				Some(Self::build_seq(ctx, sum, bbld, it.ety, vals)?)
			}
			Repeat { items, .. } => {
				let vals = Self::low_items(ctx, sum, bbld, items)?;
				Some(Self::build_seq(ctx, sum, bbld, it.ety, vals)?)
			}
			Const(val) => Some(Self::low_const(ctx, sum, bbld, val)?),
			SizeOf(ty) => {
				let mty = TypeLow::low(ctx, sum, ty)?;
				let sz = ctx.cre.get(mty).layout.aligned_size().unwrap_or(0);
				Some(arch_uint_const(ctx, sz))
			}
			AlignOf(ty) => {
				let mty = TypeLow::low(ctx, sum, ty)?;
				let al = ctx.cre.get(mty).layout.align().unwrap_or(1) as u64;
				Some(arch_uint_const(ctx, al))
			}

			// MemRef
			GlobalRef(item) => {
				let val = Self::low_global_ref(ctx, sum, item)?;
				if matches!(ctx.get(item).kind, hir::ItemKind::Variable { .. }) {
					let kind = TypeLow::low(ctx, sum, it.ety)?;
					Some(bbld.build_load(val, kind))
				} else {
					Some(val)
				}
			}
			LocalRef(local) => Some(Self::low_local_ref(ctx, sum, bbld, it, local)?),

			// Ref & Deref
			Ref(expr, _) => Some(Self::low_ref(ctx, sum, bbld, expr)?),
			Deref(expr, volatile) => Some(Self::low_deref(ctx, sum, bbld, it, expr, volatile)?),

			// Variable
			Let { local, init } => {
				Self::low_let(ctx, sum, bbld, local, init)?;
				Some(Value::Const(mir::Const::Unit))
			}

			// Block
			Block { stmt, expr } => Self::low_block(ctx, sum, bbld, stmt, expr)?,

			// Assign
			Assign { lhs, rhs } => {
				Self::low_assign(ctx, sum, bbld, lhs, rhs)?;
				None
			}

			// Loop
			Loop { id, blok, elsb } => Some(Self::low_loop(ctx, sum, bbld, it, id, blok, elsb)?),

			// Route
			Return(val) => {
				route_p::low_return(ctx, sum, bbld, val)?;
				None
			}
			Trap => {
				bbld.terminate(RawTerminator::Trap);
				None
			}
			Break { target, val } => {
				route_p::low_break(ctx, sum, bbld, target, val)?;
				None
			}
			Continue { target } => {
				route_p::low_continue(ctx, sum, bbld, target)?;
				None
			}

			// Branch
			If { cond, then, elsb } => Some(Self::low_if(ctx, sum, bbld, it, cond, then, elsb)?),

			// Call
			Call { callee, args } => Some(Self::low_call(ctx, sum, bbld, callee, args)?),
			Syscall { args } => Some(Self::low_syscall(ctx, sum, bbld, args)?),
			GpuBuiltin(builtin) => {
				let kind = TypeLow::low(ctx, sum, it.ety)?;
				let builtin = SymbLow::builtin(builtin);
				Some(
					mir::Expr::ReadBuiltin { builtin, kind }
						.emit(bbld)
						.unwrap()
						.into(),
				)
			}
			GpuDiscard => {
				mir::Expr::Demote.emit(bbld);
				Some(Value::Const(mir::Const::Unit))
			}
			GpuNonUniform(x) => {
				let kind = TypeLow::low(ctx, sum, it.ety)?;
				let val = ExprLow::low(ctx, sum, bbld, x)?.unwrap();
				Some(
					mir::Expr::NonUniform { kind, val }
						.emit(bbld)
						.unwrap()
						.into(),
				)
			}
			IfaceCall {
				this,
				iface_ty,
				method_idx,
				fn_ty,
				args,
				..
			} => Some(Self::low_iface_call(
				ctx, sum, bbld, this, iface_ty, method_idx, fn_ty, args,
			)?),

			VariantNew { case, payload } => {
				let shape = crate::VariantShape::of(ctx, sum, it.ety)?;
				let val = ExprLow::low(ctx, sum, bbld, payload)?.unwrap_or(Value::Const(mir::Const::Unit));
				let slot = bbld.build_alloca(shape.ty());
				shape.store(ctx, bbld, slot, case, val);
				Some(bbld.build_load(slot, shape.ty()))
			}
			VariantIs { val, case } => {
				let shape = crate::VariantShape::of(ctx, sum, ctx.src.get(val).ety)?;
				let slot = Self::low_place(ctx, sum, bbld, val)?;
				Some(shape.is(ctx, bbld, slot, case))
			}
			VariantPayload { val, case } => {
				let shape = crate::VariantShape::of(ctx, sum, ctx.src.get(val).ety)?;
				let slot = Self::low_place(ctx, sum, bbld, val)?;
				Some(shape.payload(ctx, bbld, slot, case))
			}
			VariantCtor { .. } => unreachable!("a case constructor is only called"),
			FatPtrLen(expr) if Self::is_runtime_array(ctx, sum, expr)? => {
				let target = ExprLow::low(ctx, sum, bbld, expr)?.unwrap();
				let kind = ctx.tin.ty_arch_uint();
				Some(
					mir::Expr::ArrayLength { target, kind }
						.emit(bbld)
						.unwrap()
						.into(),
				)
			}
			FatPtrLen(expr) => {
				let fat_val = ExprLow::low(ctx, sum, bbld, expr)?.unwrap();
				let fatptr = TypeLow::low(ctx, sum, ctx.src.get(expr).ety)?;
				let arch_uint = ctx.tin.ty_arch_uint();
				let slot = bbld.build_alloca(fatptr);
				bbld.build_store(slot, fatptr, fat_val);
				let f1 = bbld
					.emit(mir::Expr::Gep {
						target: slot,
						kind: fatptr,
						idx: 1,
					})
					.unwrap();
				Some(bbld.build_load(f1.into(), arch_uint))
			}
			FatPtrData(expr) => {
				let fat_val = ExprLow::low(ctx, sum, bbld, expr)?.unwrap();
				let fatptr = TypeLow::low(ctx, sum, ctx.src.get(expr).ety)?;
				let ptr_ty = ctx.tin.ty_ptr(ctx.cre, sum, 0)?;
				let slot = bbld.build_alloca(fatptr);
				bbld.build_store(slot, fatptr, fat_val);
				let f0 = bbld
					.emit(mir::Expr::Gep {
						target: slot,
						kind: fatptr,
						idx: 0,
					})
					.unwrap();
				Some(bbld.build_load(f0.into(), ptr_ty))
			}
			StrAsBytes(expr) => ExprLow::low(ctx, sum, bbld, expr)?,
			SliceFromRaw { ptr, len } => {
				let ptr_val = ExprLow::low(ctx, sum, bbld, ptr)?.unwrap();
				let len_val = ExprLow::low(ctx, sum, bbld, len)?.unwrap();
				Some(Self::slice(ctx, sum, bbld, ptr_val, len_val)?)
			}

			// Field
			Field { target, idx } => Some(Self::low_field(ctx, sum, bbld, it, target, idx)?),
			Index { .. } => {
				let elem_ptr = Self::low_lval(ctx, sum, bbld, id)?;
				let elem_ty = TypeLow::low(ctx, sum, it.ety)?;
				let volatile = Self::is_volatile(ctx, id);
				Some(bbld.build_load_as(elem_ptr, elem_ty, volatile))
			}
			CombinatedInit { kind, fields } => {
				Some(Self::low_combinated_init(ctx, sum, bbld, kind, fields)?)
			}

			// Integer
			IntArithmetic { op, flg, lhs, rhs } => Some(integer_p::low_int_arithmetic(
				ctx, sum, bbld, op, flg, lhs, rhs,
			)?),
			AssignIntArithmetic { op, flg, lhs, rhs } => {
				integer_p::low_int_arithmetic_op(ctx, sum, bbld, op, flg, lhs, rhs)?;
				None
			}
			IntNeg(val) => Some(integer_p::low_int_neg(ctx, sum, bbld, val)?),
			IntNot(val) => Some(integer_p::low_int_not(ctx, sum, bbld, val)?),
			IntSwapBytes(val) => Some(integer_p::low_int_swap_bytes(ctx, sum, bbld, val)?),
			IntAbs(val) => Some(integer_p::low_int_abs(ctx, sum, bbld, val)?),
			IntMin(lhs, rhs) => Some(integer_p::low_int_minmax(ctx, sum, bbld, true, lhs, rhs)?),
			IntMax(lhs, rhs) => Some(integer_p::low_int_minmax(ctx, sum, bbld, false, lhs, rhs)?),

			IntLogic { op, lhs, rhs } => Some(integer_p::low_int_logic(ctx, sum, bbld, op, lhs, rhs)?),
			AssignIntLogic { op, lhs, rhs } => {
				integer_p::low_assign_int_logic(ctx, sum, bbld, op, lhs, rhs)?;
				None
			}

			IntCondition { op, lhs, rhs } => {
				Some(integer_p::low_int_condition(ctx, sum, bbld, op, lhs, rhs)?)
			}

			// Float
			FloatArithmetic { op, lhs, rhs } => {
				Some(float_p::low_float_arithmetic(ctx, sum, bbld, op, lhs, rhs)?)
			}
			AssignFloatArithmetic { op, lhs, rhs } => {
				float_p::low_float_arithmetic_op(ctx, sum, bbld, op, lhs, rhs)?;
				None
			}
			FloatNeg(val) => Some(float_p::low_float_neg(ctx, sum, bbld, val)?),
			FloatAbs(val) => Some(float_p::low_float_unary(
				ctx,
				sum,
				bbld,
				mir::FloatUnaryOp::Abs,
				val,
			)?),
			FloatSqrt(val) => Some(float_p::low_float_unary(
				ctx,
				sum,
				bbld,
				mir::FloatUnaryOp::Sqrt,
				val,
			)?),
			VecMath { op, args } => Some(Self::low_vec_math(ctx, sum, bbld, it.ety, op, args)?),
			Texture { op, args } => {
				let kind = TypeLow::low(ctx, sum, it.ety)?;
				let mut vals = vec![];
				for id in ctx.src.extra_get(args) {
					vals.push(ExprLow::low(ctx, sum, bbld, id)?.unwrap().push(ctx.cre));
				}
				use hir::TexOp as H;
				use mir::TexOp as M;
				let op = match op {
					H::Sample => M::Sample,
					H::SampleLod => M::SampleLod,
					H::SampleLodOffset => M::SampleLodOffset,
					H::SampleGrad => M::SampleGrad,
					H::SampleCmp => M::SampleCmp,
					H::Gather => M::Gather,
					H::Fetch => M::Fetch,
					H::Size => M::Size,
					H::Load => M::Load,
					H::Store => M::Store,
				};
				let args = ctx.cre.extra(&vals);
				let res = mir::Expr::Texture { op, kind, args }.emit(bbld);
				Some(res.map_or(Value::Const(mir::Const::Unit), Into::into))
			}
			GpuBarrier(barrier) => {
				let barrier = match barrier {
					hir::Barrier::Workgroup => mir::Barrier::Workgroup,
					hir::Barrier::Storage => mir::Barrier::Storage,
				};
				mir::Expr::Barrier(barrier).emit(bbld);
				Some(Value::Const(mir::Const::Unit))
			}
			Atomic {
				op,
				order,
				fail_order,
				args,
			} => {
				let args: Vec<hir::ExprId> = ctx.src.extra_get(args).collect();
				let place: &hir::Expr = ctx.src.get(args[0]);
				let (kind, ptr) = match ctx.get(place.ety).kind {
					hir::TypeKind::Ref { kind, .. } => {
						(kind, ExprLow::low(ctx, sum, bbld, args[0])?.unwrap())
					}
					_ => (place.ety, ExprLow::low_lval(ctx, sum, bbld, args[0])?),
				};
				let kind = TypeLow::low(ctx, sum, kind)?;
				let mut vals = vec![];
				for &id in &args[1..] {
					vals.push(ExprLow::low(ctx, sum, bbld, id)?.unwrap());
				}
				Some(
					AtomicLow {
						op,
						order,
						fail_order,
					}
					.emit(ctx, bbld, kind, ptr, &vals),
				)
			}
			AtomicFence(order) => Some(AtomicLow::fence(bbld, order)),
			Subgroup { op, args } => {
				let kind = TypeLow::low(ctx, sum, it.ety)?;
				let mut vals = vec![];
				for id in ctx.src.extra_get(args) {
					vals.push(ExprLow::low(ctx, sum, bbld, id)?.unwrap().push(ctx.cre));
				}
				use hir::SubgroupOp as H;
				use mir::SubgroupOp as G;
				let op = match op {
					H::Add => G::Add,
					H::Min => G::Min,
					H::Max => G::Max,
					H::All => G::All,
					H::Any => G::Any,
					H::BroadcastFirst => G::BroadcastFirst,
					H::Shuffle => G::Shuffle,
					H::Elect => G::Elect,
				};
				let args = ctx.cre.extra(&vals);
				Some(
					mir::Expr::Subgroup { op, kind, args }
						.emit(bbld)
						.unwrap()
						.into(),
				)
			}
			FloatFn(op, val) => {
				let op = match op {
					hir::FloatFn::Floor => mir::FloatUnaryOp::Floor,
					hir::FloatFn::Ceil => mir::FloatUnaryOp::Ceil,
					hir::FloatFn::Sin => mir::FloatUnaryOp::Sin,
					hir::FloatFn::Cos => mir::FloatUnaryOp::Cos,
					hir::FloatFn::Exp => mir::FloatUnaryOp::Exp,
					hir::FloatFn::Exp2 => mir::FloatUnaryOp::Exp2,
					hir::FloatFn::Log => mir::FloatUnaryOp::Log,
					hir::FloatFn::Log2 => mir::FloatUnaryOp::Log2,
					hir::FloatFn::Fwidth => mir::FloatUnaryOp::Fwidth,
					hir::FloatFn::Dpdx => mir::FloatUnaryOp::Dpdx,
					hir::FloatFn::Dpdy => mir::FloatUnaryOp::Dpdy,
				};
				Some(float_p::low_float_unary(ctx, sum, bbld, op, val)?)
			}
			FloatMin(lhs, rhs) => Some(float_p::low_float_minmax(
				ctx,
				sum,
				bbld,
				mir::FloatArithmeticOp::Min,
				lhs,
				rhs,
			)?),
			FloatMax(lhs, rhs) => Some(float_p::low_float_minmax(
				ctx,
				sum,
				bbld,
				mir::FloatArithmeticOp::Max,
				lhs,
				rhs,
			)?),

			FloatCondition { op, lhs, rhs } => {
				Some(float_p::low_float_condition(ctx, sum, bbld, op, lhs, rhs)?)
			}

			// Logic
			BoolCondition { op, lhs, rhs } => {
				Some(bool_p::low_bool_condition(ctx, sum, bbld, op, lhs, rhs)?)
			}
			BoolLogic { op, lhs, rhs } => Some(bool_p::low_bool_logic(ctx, sum, bbld, op, lhs, rhs)?),
			BoolNot(val) => Some(bool_p::low_bool_not(ctx, sum, bbld, val)?),

			// Cast
			IntCast(expr) => Some(cast_p::low_cast_int(ctx, sum, bbld, it, expr)?),
			FloatCast(expr) => Some(cast_p::low_cast_float(ctx, sum, bbld, it, expr)?),

			IntToFloatCast(expr) => Some(cast_p::low_cast_int_to_float(ctx, sum, bbld, it, expr)?),
			FloatToIntCast(expr) => Some(cast_p::low_cast_float_to_int(ctx, sum, bbld, it, expr)?),

			CastToIfaceRef {
				ref_of_expr,
				ref_of_type,
				target_iface,
			} => Some(cast_p::low_cast_to_iface_ref(
				ctx,
				sum,
				bbld,
				ref_of_expr,
				ref_of_type,
				target_iface,
			)?),
			CastToSlice(expr) => {
				let ptr = ExprLow::low(ctx, sum, bbld, expr)?.unwrap();
				let len = Self::array_len(ctx, sum, ctx.src.get(expr).ety)?;
				Some(Self::slice(ctx, sum, bbld, ptr, len)?)
			}
			CastToTrait { expr, target_trait } => {
				cast_p::low_cast_to_trait(ctx, sum, bbld, expr, target_trait)?
			}
			CastToPtr { expr } => {
				let val = ExprLow::low(ctx, sum, bbld, expr)?;
				let src_ety = ctx.src.get(expr).ety;
				if let hir::TypeKind::Ref { kind: inner, .. } = ctx.get(src_ety).kind
					&& matches!(ctx.get(inner).kind, hir::TypeKind::Str)
					&& let Some(fat_val) = val
				{
					let fatptr = TypeLow::low(ctx, sum, src_ety)?;
					let ptr = ctx.tin.ty_ptr(ctx.cre, sum, 0)?;
					let slot = bbld.build_alloca(fatptr);
					bbld.build_store(slot, fatptr, fat_val);
					let f0 = bbld
						.emit(mir::Expr::Gep {
							target: slot,
							kind: fatptr,
							idx: 0,
						})
						.unwrap();
					Some(bbld.build_load(f0.into(), ptr))
				} else if matches!(
					ctx.get(src_ety).kind,
					hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(..)
				) && let Some(int_val) = val
				{
					let ptr_ty = TypeLow::low(ctx, sum, it.ety)?;
					let res = bbld
						.emit(mir::Expr::IntToPtr {
							kind: ptr_ty,
							val: int_val,
						})
						.unwrap();
					Some(res.into())
				} else {
					val
				}
			}

			Simd { op, vec_ty, args } => {
				let arg_exprs: Vec<_> = ctx.get_krate(args.cid()).extra_get(args).collect();
				let mut arg_ids = Vec::with_capacity(arg_exprs.len());
				for a in arg_exprs {
					let val = Self::low(ctx, sum, bbld, a)?.unwrap();
					arg_ids.push(val.push(ctx.cre));
				}
				let args_rng = ctx.cre.extra(&arg_ids);
				let vec_lir_ty = TypeLow::low(ctx, sum, vec_ty)?;
				let ret_lir_ty = TypeLow::low(ctx, sum, it.ety)?;
				let lop = crate::mir_body::map_simd_op(op);
				mir::Expr::Simd {
					op: lop,
					vec_ty: vec_lir_ty,
					ret_ty: ret_lir_ty,
					args: args_rng,
				}
				.emit(bbld)
				.map(Into::into)
			}

			Error => unreachable!(
				"HIR `Error` expression reached MIR lowering without a reported diagnostic (at {:?})",
				ctx.src.get(id).pos
			),

			c => todo!("{c:#?}"),
		};

		Success(it)
	}


	fn low_items(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		rng: hir::ExprRng,
	) -> Status<Vec<Value>> {
		let ids: Vec<_> = ctx.src.extra_get(rng).collect();
		let mut vals = Vec::with_capacity(ids.len());
		for id in ids {
			vals.push(Self::low(ctx, sum, bbld, id)?.unwrap_or(mir::Const::Unit.into()));
		}
		Success(vals)
	}

	/// An array or a vector `ety` filled with `vals`, repeated as often as they fit.
	pub(crate) fn build_seq(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		ety: hir::TypeId,
		vals: Vec<Value>,
	) -> Status<Value> {
		let seq_ty = TypeLow::low(ctx, sum, ety)?;
		let all_const = vals.iter().all(|&v| Self::is_const(ctx, v));

		let (elem_ty, len) = match ctx.cre.get(seq_ty).kind {
			mir::TypeKind::Array(elem, len) => (elem, len as usize),
			mir::TypeKind::Vector(_, len) => {
				let args = Self::repeat_vals(ctx, vals, len as usize);
				if all_const {
					return Success(
						mir::Const::Struct {
							kind: seq_ty,
							rng: args,
						}
						.into(),
					);
				}
				return Success(
					mir::Expr::Construct { kind: seq_ty, args }
						.emit(bbld)
						.unwrap()
						.into(),
				);
			}
			_ => unreachable!(),
		};

		if all_const {
			let rng = Self::repeat_vals(ctx, vals, len);
			return Success(mir::Const::Array { kind: elem_ty, rng }.into());
		}

		let slot = bbld.build_alloca(seq_ty);
		for (i, val) in vals.into_iter().cycle().take(len).enumerate() {
			let elem_ptr = bbld
				.emit(mir::Expr::Gep {
					target: slot,
					kind: seq_ty,
					idx: i as u32,
				})
				.unwrap();
			bbld.build_store(elem_ptr.into(), elem_ty, val);
		}
		Success(bbld.build_load(slot, seq_ty))
	}

	/// Whether `val` is known before the program runs; a shader has no addresses.
	fn is_const(ctx: &Ctx, val: Value) -> bool {
		match val {
			Value::Const(_) => true,
			Value::GlobalRef(_) => ctx.dialect.is_empty(),
			_ => false,
		}
	}

	fn repeat_vals(ctx: &mut Ctx, vals: Vec<Value>, len: usize) -> mir::ValueRng {
		let ids: Vec<mir::ValueId> = vals.into_iter().map(|v| v.push(ctx.cre)).collect();
		let ids: Vec<_> = ids.into_iter().cycle().take(len).collect();
		ctx.cre.extra(&ids)
	}

	// Const
	fn low_const(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		val: hir::Const,
	) -> Status<Value> {
		use hir::Const::*;

		let this = match val {
			Unit => mir::Const::Unit.into(),

			Bool(b) => mir::Const::Bool(b).into(),
			Char(c) => mir::Const::int(32, c.to_u32() as u128).into(),

			U8(_) | I8(_) => mir::Const::int(8, val.int_bits().unwrap()).into(),
			U16(_) | I16(_) => mir::Const::int(16, val.int_bits().unwrap()).into(),
			U32(_) | I32(_) => mir::Const::int(32, val.int_bits().unwrap()).into(),
			U64(_) | I64(_) => mir::Const::int(64, val.int_bits().unwrap()).into(),
			U128(_) | I128(_) => mir::Const::int(128, val.int_bits().unwrap()).into(),
			Int { bits, val, .. } => mir::Const::int(bits, val).into(),

			F16(fp) => mir::Const::F16(fp).into(),
			F32(fp) => mir::Const::F32(fp).into(),
			F64(fp) => mir::Const::F64(fp).into(),
			F128(fp) => mir::Const::F128(fp).into(),

			Array(..) => unreachable!("lowered with its type"),

			Str(sid) => Self::low_const_str(ctx, sum, bbld, sid)?,
		};

		Success(this)
	}

	fn low_const_str(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		sid: Sid,
	) -> Status<Value> {
		let fatptr = ctx.tin.ty_fatptrint(ctx.cre, sum, 0)?;
		let ptr = ctx.tin.ty_ptr(ctx.cre, sum, 0)?;
		let aint = ctx.tin.ty_arch_int();
		let byte_len = ctx.sin.str(sid).len();

		// The data ends with a NUL that the length does not count, for C functions.
		let arr_kind = mir::TypeKind::Array(ctx.tin.ty_u8(), byte_len as u64 + 1);
		let arr_ty = mir::Type {
			kind: arr_kind,
			layout: crate::layout::Layouter::layout(sum, &arr_kind, ctx.tin.layinfo, ctx.cre)?,
		}
		.push(ctx.cre);

		let str_sym = mir::Symbol {
			name: ctx.cre.sym(&format!("qw_str_{}", sid.as_u32())),
			kind: mir::SymbolKind::Variable {
				value: Some(mir::Const::Str(sid).into()),
				ism: false,
				space: 0,
			},
			stat: mir::SymbolStat::Private,
			ety: arr_ty,
			shader: None,
		}
		.push(ctx.cre);

		let len_const = mir::Const::int(ctx.tin.layinfo.nint.unwrap(), byte_len as u128);

		let slot = bbld.build_alloca(fatptr);

		let f0 = bbld
			.emit(mir::Expr::Gep {
				target: slot,
				kind: fatptr,
				idx: 0,
			})
			.unwrap();
		bbld.build_store(f0.into(), ptr, Value::GlobalRef(str_sym));
		let f1 = bbld
			.emit(mir::Expr::Gep {
				target: slot,
				kind: fatptr,
				idx: 1,
			})
			.unwrap();
		bbld.build_store(f1.into(), aint, len_const.into());

		let fat_val = bbld.build_load(slot, fatptr);

		Success(fat_val)
	}

	// MemRef
	pub(crate) fn low_global_ref(
		ctx: &mut Ctx,
		sum: &mut Summary,
		item: hir::ItemId,
	) -> Status<Value> {
		let item = SymbLow::low(ctx, sum, item)?.unwrap();


		// Post
		let this = Value::GlobalRef(item);

		Success(this)
	}

	fn low_local_ref(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		it: &hir::Expr,
		local: u32,
	) -> Status<Value> {
		let binding = bbld.get_local(local).expect("local variable not found");
		match binding {
			crate::builder::LocalBinding::Value(val) => Success(val),
			crate::builder::LocalBinding::StackSlot(target) => {
				let kind = TypeLow::low(ctx, sum, it.ety)?;
				let this = bbld.build_load(target, kind);
				Success(this)
			}
		}
	}


	// Ref & Deref
	fn low_ref(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		expr: hir::ExprId,
	) -> Status<Value> {
		let expr_obj = ctx.src.get(expr);
		if expr_obj.category.is_lvalue() || Self::has_place(ctx, bbld, expr) {
			let target = Self::low_lval(ctx, sum, bbld, expr)?;
			Success(target)
		} else {
			let val = ExprLow::low(ctx, sum, bbld, expr)?.unwrap();
			let ty = TypeLow::low(ctx, sum, expr_obj.ety)?;
			let slot = bbld.build_alloca(ty);
			bbld.build_store(slot, ty, val);
			Success(slot)
		}
	}

	fn low_deref(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		it: &hir::Expr,
		expr: hir::ExprId,
		volatile: bool,
	) -> Status<Value> {
		let ptr_val = ExprLow::low(ctx, sum, bbld, expr)?.unwrap();
		let target_ty = TypeLow::low(ctx, sum, it.ety)?;
		let val = bbld.build_load_as(ptr_val, target_ty, volatile);

		Success(val)
	}


	// Variable
	fn low_let(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		local: u32,
		init: hir::ExprId,
	) -> Status<()> {
		let init_hir = ctx.src.get(init);
		let ty = TypeLow::low(ctx, sum, init_hir.ety)?;

		if bbld.dialect.contains(qwc_target::DialectOption::DENY_STACK) || bbld.binds_as_value(ctx, ty)
		{
			let val = ExprLow::low(ctx, sum, bbld, init)?.unwrap();
			bbld.set_local_value(local, val);
		} else {
			let slot = bbld.build_alloca(ty);
			bbld.set_local_slot(local, slot);

			if let hir::ExprKind::CombinatedInit { kind, fields } = init_hir.kind {
				let kind = TypeLow::low(ctx, sum, kind)?;
				Self::low_combinated_init_into(ctx, sum, bbld, slot, kind, fields)?;
			} else {
				let val = ExprLow::low(ctx, sum, bbld, init)?.unwrap();
				bbld.build_store(slot, ty, val);
			}
		}

		Success(())
	}


	// Block
	fn low_block(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		stmt: hir::ExprRng,
		expr: Option<hir::ExprId>,
	) -> Status<Option<Value>> {
		for id in ctx.src.extra_get(stmt) {
			if bbld.is_current_terminated() {
				return Success(None);
			}
			ExprLow::low(ctx, sum, bbld, id)?;
		}

		if bbld.is_current_terminated() {
			return Success(None);
		}

		let ret = match expr {
			Some(id) => ExprLow::low(ctx, sum, bbld, id)?,
			None => None,
		};

		Success(Some(ret.unwrap_or_else(|| mir::Const::Unit.into())))
	}


	// Assign
	fn low_assign(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		lhs: hir::ExprId,
		rhs: hir::ExprId,
	) -> Status<()> {
		let target = Self::low_lval(ctx, sum, bbld, lhs)?;
		let rhs_hir = ctx.src.get(rhs);

		if let hir::ExprKind::CombinatedInit { kind, fields } = rhs_hir.kind
			&& !Self::is_volatile(ctx, lhs)
		{
			let kind = TypeLow::low(ctx, sum, kind)?;
			Self::low_combinated_init_into(ctx, sum, bbld, target, kind, fields)?;
		} else {
			let kind = TypeLow::low(ctx, sum, ctx.src.get(lhs).ety)?;
			let value = ExprLow::low(ctx, sum, bbld, rhs)?.unwrap();

			let volatile = Self::is_volatile(ctx, lhs);
			bbld.build_store_as(target, kind, value, volatile);
		}

		Success(())
	}


	// Loop
	fn low_loop(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		it: &hir::Expr,
		id: hir::LoopId,
		blok: hir::ExprId,
		elsb: Option<hir::ExprId>,
	) -> Status<Value> {
		let loop_ty = TypeLow::low(ctx, sum, it.ety)?;

		let is_unit_or_never = matches!(ctx.cre.get(loop_ty).kind, mir::TypeKind::Unit);

		let result_slot = (!is_unit_or_never).then(|| bbld.build_alloca(loop_ty));

		// header -> body -> ... -> continue -> header, `break` -> exit
		let header_bb = bbld.create_block();
		let body_bb = bbld.create_block();
		let continue_bb = bbld.create_block();
		let exit_bb = bbld.create_block();

		bbld.terminate(RawTerminator::Jump(header_bb));

		bbld.switch_to(header_bb);
		bbld.set_merge(RawMerge::Loop {
			merge_bb: exit_bb,
			continue_bb,
		});
		bbld.terminate(RawTerminator::Jump(body_bb));

		bbld.switch_to(continue_bb);
		bbld.terminate(RawTerminator::Jump(header_bb));

		bbld.enter_loop(
			id,
			LoopTargets {
				continue_bb,
				exit_bb,
				result_slot: result_slot.map(|v| {
					if let Value::SSA(v) = v {
						v
					} else {
						unreachable!()
					}
				}),
				result_ty: loop_ty,
			},
		);

		// Lower body
		bbld.switch_to(body_bb);
		// The body's own value is `()` (HIR checks it); a loop only yields values through `break`.
		ExprLow::low(ctx, sum, bbld, blok)?;
		if !bbld.is_current_terminated() {
			bbld.terminate(RawTerminator::Jump(continue_bb));
		}

		bbld.leave_loop(id);

		// If else block is present
		if let Some(elsb) = elsb {
			let else_bb = bbld.create_block();
			bbld.switch_to(else_bb);

			let else_val = ExprLow::low(ctx, sum, bbld, elsb)?;
			if !bbld.is_current_terminated() {
				if let (Some(slot), Some(val)) = (result_slot, else_val) {
					bbld.build_store(slot, loop_ty, val);
				}
				bbld.terminate(RawTerminator::Jump(exit_bb));
			}
		}

		// Switch to exit_bb
		bbld.switch_to(exit_bb);

		if let Some(slot) = result_slot {
			let dest = bbld.build_load(slot, loop_ty);
			Success(dest)
		} else {
			Success(Value::Const(mir::Const::Unit))
		}
	}

	fn has_place(ctx: &Ctx, bbld: &FunBuilder, mut id: hir::ExprId) -> bool {
		loop {
			id = match ctx.src.get(id).kind {
				hir::ExprKind::LocalRef(local) => {
					return matches!(
						bbld.get_local(local),
						Some(crate::builder::LocalBinding::StackSlot(_))
					);
				}
				hir::ExprKind::Deref(..) => return true,
				hir::ExprKind::Field { target, .. } => target,
				hir::ExprKind::VariantPayload { val, .. } => val,
				_ => return false,
			};
		}
	}

	/// Whether an access to the place `id` is volatile (reaches memory through a volatile deref).
	pub fn is_volatile(ctx: &Ctx, mut id: hir::ExprId) -> bool {
		loop {
			let it: &hir::Expr = ctx.src.get(id);
			id = match it.kind {
				hir::ExprKind::Deref(_, true) => return true,
				hir::ExprKind::Deref(inner, false) => inner,
				hir::ExprKind::Index { volatile: true, .. } => return true,
				hir::ExprKind::Field { target, .. } | hir::ExprKind::Index { target, .. } => target,
				_ => return false,
			};
		}
	}

	pub fn low_lval(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		id: hir::ExprId,
	) -> Status<Value> {
		let it = ctx.src.get(id);

		use hir::ExprKind::*;

		match it.kind {
			LocalRef(local) => {
				let binding = bbld.get_local(local).expect("local variable not found");
				match binding {
					crate::builder::LocalBinding::StackSlot(target) => Success(target),
					crate::builder::LocalBinding::Value(_) => panic!("cannot take lvalue of pure SSA value"),
				}
			}

			GlobalRef(item) => Self::low_global_ref(ctx, sum, item),

			Field { target, idx } => {
				let target_ptr = Self::low_lval(ctx, sum, bbld, target)?;
				let struct_ty = TypeLow::low(ctx, sum, ctx.src.get(target).ety)?;
				let field_ptr = bbld
					.emit(mir::Expr::Gep {
						target: target_ptr,
						kind: struct_ty,
						idx,
					})
					.unwrap();
				Success(field_ptr.into())
			}

			Index { target, index, .. } => {
				let target_hir_ty = ctx.src.get(target).ety;
				let elem_ty = TypeLow::low(ctx, sum, it.ety)?;
				let idx_val = ExprLow::low(ctx, sum, bbld, index)?.unwrap();

				let base_ptr = match ctx.get(target_hir_ty).kind {
					hir::TypeKind::Array(..) => Self::low_lval(ctx, sum, bbld, target)?,
					hir::TypeKind::Ref { kind: inner, .. } | hir::TypeKind::Ptr { kind: inner, .. } => {
						let inner_kind = ctx.get(inner).kind;
						match inner_kind {
							hir::TypeKind::Array(..) => ExprLow::low(ctx, sum, bbld, target)?.unwrap(),
							hir::TypeKind::Slice(..) if Self::is_runtime_array(ctx, sum, target)? => {
								ExprLow::low(ctx, sum, bbld, target)?.unwrap()
							}
							hir::TypeKind::Slice(..) => {
								let fat_val = ExprLow::low(ctx, sum, bbld, target)?.unwrap();
								let fatptr = TypeLow::low(ctx, sum, target_hir_ty)?;
								let ptr_ty = ctx.tin.ty_ptr(ctx.cre, sum, 0)?;
								let slot = bbld.build_alloca(fatptr);
								bbld.build_store(slot, fatptr, fat_val);
								let f0 = bbld
									.emit(mir::Expr::Gep {
										target: slot,
										kind: fatptr,
										idx: 0,
									})
									.unwrap();
								bbld.build_load(f0.into(), ptr_ty)
							}
							_ => unreachable!(),
						}
					}
					_ => unreachable!(),
				};

				let elem_ptr = bbld
					.emit(mir::Expr::GepDyn {
						target: base_ptr,
						kind: elem_ty,
						idx: idx_val,
					})
					.unwrap();
				Success(elem_ptr.into())
			}

			Deref(inner, _) => {
				let ptr_val = ExprLow::low(ctx, sum, bbld, inner)?.unwrap();
				Success(ptr_val)
			}

			VariantPayload { val, case } => {
				let shape = crate::VariantShape::of(ctx, sum, ctx.src.get(val).ety)?;
				let slot = Self::low_place(ctx, sum, bbld, val)?;
				let place = shape.payload_place(ctx, bbld, slot, case);
				Success(place.unwrap_or(Value::Const(mir::Const::Unit)))
			}

			_ if it.category == hir::ExprCategory::RValue => {
				let kind = TypeLow::low(ctx, sum, it.ety)?;
				let val = Self::low(ctx, sum, bbld, id)?.unwrap_or(mir::Const::Unit.into());
				let slot = bbld.build_alloca(kind);
				bbld.build_store(slot, kind, val);
				Success(slot)
			}

			_ => panic!("unexpected lvalue expression: {:?}", it.kind),
		}
	}


	// Branch
	fn low_if(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		it: &hir::Expr,
		cond: hir::ExprId,
		then: hir::ExprId,
		elsb: Option<hir::ExprId>,
	) -> Status<Value> {
		let if_ty = TypeLow::low(ctx, sum, it.ety)?;

		let is_unit_or_never = matches!(ctx.cre.get(if_ty).kind, mir::TypeKind::Unit);

		if bbld.dialect.contains(qwc_target::DialectOption::DENY_STACK) {
			let cond_val = ExprLow::low(ctx, sum, bbld, cond)?.expect("condition must produce a value");
			let then_val = ExprLow::low(ctx, sum, bbld, then)?.unwrap_or(Value::Const(mir::Const::Unit));
			let else_val = if let Some(elsb_id) = elsb {
				ExprLow::low(ctx, sum, bbld, elsb_id)?.unwrap_or(Value::Const(mir::Const::Unit))
			} else {
				Value::Const(mir::Const::Unit)
			};

			if is_unit_or_never {
				return Success(Value::Const(mir::Const::Unit));
			}

			let res = bbld
				.emit(mir::Expr::Select {
					cond: cond_val,
					then_val,
					else_val,
					kind: if_ty,
				})
				.unwrap();

			return Success(res.into());
		}

		let result_slot = (!is_unit_or_never).then(|| bbld.build_alloca(if_ty));

		let cond_val = ExprLow::low(ctx, sum, bbld, cond)?.expect("condition must produce a value");

		let then_bb = bbld.create_block();
		let merge_bb = bbld.create_block();
		let else_bb = if elsb.is_some() {
			bbld.create_block()
		} else {
			merge_bb
		};

		bbld.set_merge(RawMerge::Selection { merge_bb });
		bbld.terminate(RawTerminator::Branch {
			cond: cond_val,
			then_bb,
			else_bb,
		});

		// Lower then
		bbld.switch_to(then_bb);
		let then_val = ExprLow::low(ctx, sum, bbld, then)?;
		let mut merge_reachable = false;
		if !bbld.is_current_terminated() {
			if let (Some(slot), Some(val)) = (result_slot, then_val) {
				bbld.build_store(slot, if_ty, val);
			}
			bbld.terminate(RawTerminator::Jump(merge_bb));
			merge_reachable = true;
		}

		if let Some(elsb_id) = elsb {
			bbld.switch_to(else_bb);
			let else_val = ExprLow::low(ctx, sum, bbld, elsb_id)?;
			if !bbld.is_current_terminated() {
				if let (Some(slot), Some(val)) = (result_slot, else_val) {
					bbld.build_store(slot, if_ty, val);
				}
				bbld.terminate(RawTerminator::Jump(merge_bb));
				merge_reachable = true;
			}
		} else {
			merge_reachable = true;
		}

		// Switch to merge_bb
		bbld.switch_to(merge_bb);
		if !merge_reachable {
			bbld.terminate(RawTerminator::Unreachable);
			return Success(Value::Const(mir::Const::Unit));
		}

		if let Some(slot) = result_slot {
			let dest = bbld.build_load(slot, if_ty);
			Success(dest)
		} else {
			Success(Value::Const(mir::Const::Unit))
		}
	}


	/// `Splat` builds the vector from copies of its scalar; the rest are `Math`.
	fn low_vec_math(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		ety: hir::TypeId,
		op: hir::VecOp,
		args: hir::ExprRng,
	) -> Status<Value> {
		let kind = TypeLow::low(ctx, sum, ety)?;
		let mut vals = vec![];
		for id in ctx.src.extra_get(args) {
			vals.push(ExprLow::low(ctx, sum, bbld, id)?.unwrap().push(ctx.cre));
		}

		use hir::VecOp as V;
		let op = match op {
			V::Splat => {
				let mir::TypeKind::Vector(_, len) = ctx.cre.get(kind).kind else {
					unreachable!()
				};
				let args = ctx.cre.extra(&vec![vals[0]; len as usize]);
				return Success(
					mir::Expr::Construct { kind, args }
						.emit(bbld)
						.unwrap()
						.into(),
				);
			}
			V::Dot => mir::MathOp::Dot,
			V::Cross => mir::MathOp::Cross,
			V::Length => mir::MathOp::Length,
			V::Normalize => mir::MathOp::Normalize,
			V::Distance => mir::MathOp::Distance,
			V::Reflect => mir::MathOp::Reflect,
			V::Min => mir::MathOp::Min,
			V::Max => mir::MathOp::Max,
			V::Clamp => mir::MathOp::Clamp,
			V::MatTimesVec => mir::MathOp::MatTimesVec,
			V::VecTimesMat => mir::MathOp::VecTimesMat,
			V::MatTimesMat => mir::MathOp::MatTimesMat,
			V::Transpose => mir::MathOp::Transpose,
			V::Bitcast => mir::MathOp::Bitcast,
		};
		let args = ctx.cre.extra(&vals);
		Success(
			mir::Expr::Math { op, kind, args }
				.emit(bbld)
				.unwrap()
				.into(),
		)
	}

	/// Whether the slice reference `expr` is a pointer to a runtime array rather than a fat pointer.
	fn is_runtime_array(ctx: &mut Ctx, sum: &mut Summary, expr: hir::ExprId) -> Status<bool> {
		let ty = TypeLow::low(ctx, sum, ctx.src.get(expr).ety)?;
		let mir::TypeKind::Ptr {
			pointee: Some(p), ..
		} = ctx.cre.get(ty).kind
		else {
			return Success(false);
		};
		Success(matches!(
			ctx.cre.get(p).kind,
			mir::TypeKind::RuntimeArray(_)
		))
	}

	fn low_syscall(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		args: hir::ExprRng,
	) -> Status<Value> {
		let mut vals = Vec::with_capacity(args.count() as usize);
		for id in ctx.src.extra_get(args) {
			vals.push(ExprLow::low(ctx, sum, bbld, id)?.unwrap());
		}
		let nr = vals[0];
		let rest: Vec<_> = vals.into_iter().skip(1).map(|v| v.push(ctx.cre)).collect();
		let args = ctx.cre.extra(&rest);
		let ret = ctx.tin.ty_arch_int();

		Success(
			mir::Expr::Syscall { nr, args, ret }
				.emit(bbld)
				.unwrap()
				.into(),
		)
	}


	// Call
	fn low_call(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		callee: hir::ExprId,
		args: hir::ExprRng,
	) -> Status<Value> {
		let fn_ty = ctx.src.get(callee).ety;
		let callee = ExprLow::low(ctx, sum, bbld, callee)?.unwrap();

		let args = {
			let mut vec = vec![];

			for id in ctx.src.extra_get(args) {
				let it = ExprLow::low(ctx, sum, bbld, id)?.unwrap();
				vec.push(it.push(ctx.cre));
			}

			ctx.cre.extra(&vec)
		};


		// Post
		let this = Self::call_of(ctx, sum, callee, fn_ty, args)?
			.emit(bbld)
			.unwrap();

		Success(this.into())
	}

	/// A call of `callee`: a known function, or a pointer to one of the type `fn_ty`.
	pub(crate) fn call_of(
		ctx: &mut Ctx,
		sum: &mut Summary,
		callee: Value,
		fn_ty: hir::TypeId,
		args: mir::ValueRng,
	) -> Status<mir::Expr> {
		Success(match callee {
			Value::GlobalRef(_) => mir::Expr::Call { callee, args },
			_ => mir::Expr::CallIndirect {
				callee,
				fn_ty: TypeLow::low_sign(ctx, sum, fn_ty)?,
				args,
			},
		})
	}

	#[allow(clippy::too_many_arguments)]
	fn low_iface_call(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		this_expr: hir::ExprId,
		iface_ty: hir::TypeId,
		method_idx: u32,
		fn_ty: hir::TypeId,
		args: hir::ExprRng,
	) -> Status<Value> {
		let fat_val = ExprLow::low(ctx, sum, bbld, this_expr)?.unwrap();
		let fatptr_ty = TypeLow::low(ctx, sum, ctx.src.get(this_expr).ety)?;
		let ptr_ty = ctx.tin.ty_ptr(ctx.cre, sum, 0)?;

		// Extract data_ptr (field 0) and vmt_ptr (field 1) from fat pointer
		let slot = bbld.build_alloca(fatptr_ty);
		bbld.build_store(slot, fatptr_ty, fat_val);
		let f0 = bbld
			.emit(mir::Expr::Gep {
				target: slot,
				kind: fatptr_ty,
				idx: 0,
			})
			.unwrap();
		let data_ptr = bbld.build_load(f0.into(), ptr_ty);
		let f1 = bbld
			.emit(mir::Expr::Gep {
				target: slot,
				kind: fatptr_ty,
				idx: 1,
			})
			.unwrap();
		let vmt_ptr = bbld.build_load(f1.into(), ptr_ty);

		// Load function pointer from VMT[3 + method_idx]
		let vmt_ty = TypeLow::low(ctx, sum, iface_ty)?;
		let fn_slot = bbld
			.emit(mir::Expr::Gep {
				target: vmt_ptr,
				kind: vmt_ty,
				idx: 3 + method_idx,
			})
			.unwrap();
		let fn_ptr = bbld.build_load(fn_slot.into(), ptr_ty);

		// Build MIR function signature: (ptr, ...user_param_tys) -> ret_ty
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
		let mir_fn_ty = mir::Type {
			kind: mir::TypeKind::Fun {
				args: mir_args_rng,
				ret: mir_ret_ty,
			},
			layout: mir::Layout::new_sst(8, 8),
		}
		.push(ctx.cre);

		// Evaluate arguments: [data_ptr, ...user_args]
		let mut call_args = Vec::new();
		call_args.push(data_ptr.push(ctx.cre));
		for id in ctx.src.extra_get(args) {
			let v = ExprLow::low(ctx, sum, bbld, id)?.unwrap();
			call_args.push(v.push(ctx.cre));
		}
		let call_args_rng = ctx.cre.extra(&call_args);

		let res = mir::Expr::CallIndirect {
			callee: fn_ptr,
			fn_ty: mir_fn_ty,
			args: call_args_rng,
		}
		.emit(bbld)
		.unwrap();

		Success(res.into())
	}


	// Field Create
	fn low_combinated_init_into(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		target_ptr: Value,
		kind: mir::TypeId,
		fields: hir::ExprRng,
	) -> Status<()> {
		for (idx, field_id) in ctx.src.extra_get(fields).enumerate() {
			let field_val = ExprLow::low(ctx, sum, bbld, field_id)?.unwrap();
			let field_hir = ctx.src.get(field_id);
			let field_ty = TypeLow::low(ctx, sum, field_hir.ety)?;

			let field_ptr = bbld
				.emit(mir::Expr::Gep {
					target: target_ptr,
					kind,
					idx: idx as u32,
				})
				.unwrap();

			bbld.build_store(field_ptr.into(), field_ty, field_val);
		}

		Success(())
	}

	fn low_combinated_init(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		kind: hir::TypeId,
		fields: hir::ExprRng,
	) -> Status<Value> {
		let kind = TypeLow::low(ctx, sum, kind)?;

		let mut vals = Vec::new();
		let mut field_tys = Vec::new();
		let mut all_const = true;

		for field_id in ctx.src.extra_get(fields) {
			let field_val = ExprLow::low(ctx, sum, bbld, field_id)?.unwrap();
			let field_ty = TypeLow::low(ctx, sum, ctx.src.get(field_id).ety)?;
			all_const &= Self::is_const(ctx, field_val);
			vals.push(field_val);
			field_tys.push(field_ty);
		}

		if all_const {
			let ids: Vec<mir::ValueId> = vals
				.into_iter()
				.map(|v| v.push(ctx.cre) as mir::ValueId)
				.collect();
			let rng = ctx.cre.extra(&ids);
			return Success(mir::Const::Struct { kind, rng }.into());
		}

		let slot = bbld.build_alloca(kind);
		for (idx, (field_val, field_ty)) in vals.into_iter().zip(field_tys).enumerate() {
			let field_ptr = bbld
				.emit(mir::Expr::Gep {
					target: slot,
					kind,
					idx: idx as u32,
				})
				.unwrap();
			bbld.build_store(field_ptr.into(), field_ty, field_val);
		}

		let val = bbld.build_load(slot, kind);

		Success(val)
	}


	// Field Access
	/// Where the value of `id` is: its place, or a fresh stack slot if it has none.
	fn low_place(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		id: hir::ExprId,
	) -> Status<Value> {
		if Self::has_place(ctx, bbld, id) {
			return Self::low_lval(ctx, sum, bbld, id);
		}
		let ty = TypeLow::low(ctx, sum, ctx.src.get(id).ety)?;
		let val = ExprLow::low(ctx, sum, bbld, id)?.unwrap();
		let slot = bbld.build_alloca(ty);
		bbld.build_store(slot, ty, val);
		Success(slot)
	}

	fn low_field(
		ctx: &mut Ctx,
		sum: &mut Summary,
		bbld: &mut FunBuilder,
		it: &hir::Expr,
		target: hir::ExprId,
		idx: u32,
	) -> Status<Value> {
		let target_expr = ctx.src.get(target);
		let struct_ty = TypeLow::low(ctx, sum, target_expr.ety)?;
		let field_ty = TypeLow::low(ctx, sum, it.ety)?;

		let target_ptr = if target_expr.category.is_lvalue() {
			Self::low_lval(ctx, sum, bbld, target)?
		} else {
			let target_val = ExprLow::low(ctx, sum, bbld, target)?.unwrap();
			let slot = bbld.build_alloca(struct_ty);
			bbld.build_store(slot, struct_ty, target_val);
			slot
		};

		let field_ptr = bbld
			.emit(mir::Expr::Gep {
				target: target_ptr,
				kind: struct_ty,
				idx,
			})
			.unwrap();
		let volatile = Self::is_volatile(ctx, target);
		let val = bbld.build_load_as(field_ptr.into(), field_ty, volatile);
		Success(val)
	}
}

fn arch_uint_const(ctx: &Ctx, val: u64) -> Value {
	let bits = ctx.tin.layinfo.nint.unwrap_or(64);
	Value::Const(mir::Const::int(bits, val as u128))
}
