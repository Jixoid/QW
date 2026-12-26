// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir::{self as lir, Expr, Terminator, TypeKind, Value};
use rspirv::dr::{Builder, Operand};
use rspirv::spirv::{Capability, LoopControl, SelectionControl, StorageClass, Word};
use rustc_hash::FxHashMap;

/// Scope operands
mod scope {
	pub const DEVICE: u32 = 1;
	pub const WORKGROUP: u32 = 2;
	pub const SUBGROUP: u32 = 3;
}

/// Memory semantics operands
mod sem {
	pub const RELAXED: u32 = 0;
	pub const ACQ_REL: u32 = 0x8;
	pub const UNIFORM: u32 = 0x40;
	pub const WORKGROUP: u32 = 0x100;
}

use crate::{
	type_p::TypeLow,
	value_p::{FunCtx, ModCtx, PtrInfo, ValueLow},
};


/// `GLSL.std.450` instruction numbers
mod glsl {
	pub const ROUND: u32 = 1;
	pub const F_ABS: u32 = 4;
	pub const F_SIGN: u32 = 6;
	pub const FLOOR: u32 = 8;
	pub const CEIL: u32 = 9;
	pub const FRACT: u32 = 10;
	pub const SIN: u32 = 13;
	pub const COS: u32 = 14;
	pub const ACOS: u32 = 17;
	pub const ATAN: u32 = 18;
	pub const ATAN2: u32 = 25;
	pub const POW: u32 = 26;
	pub const EXP: u32 = 27;
	pub const EXP2: u32 = 29;
	pub const LOG: u32 = 28;
	pub const LOG2: u32 = 30;
	pub const SQRT: u32 = 31;
	pub const F_MIN: u32 = 37;
	pub const F_MAX: u32 = 40;
	pub const F_CLAMP: u32 = 43;
	pub const F_MIX: u32 = 46;
	pub const STEP: u32 = 48;
	pub const SMOOTH_STEP: u32 = 49;
	pub const FMA: u32 = 50;
	pub const LENGTH: u32 = 66;
	pub const DISTANCE: u32 = 67;
	pub const CROSS: u32 = 68;
	pub const NORMALIZE: u32 = 69;
	pub const REFLECT: u32 = 71;
}


/// The result of one instruction: its id, its SPIR-V type and, for pointers, what it points to
struct Res {
	word: Word,
	ty: Word,
	ptr: Option<PtrInfo>,
}

impl Res {
	fn val(word: Word, ty: Word) -> Option<Self> {
		Some(Self {
			word,
			ty,
			ptr: None,
		})
	}
}


pub struct InstLow;

impl InstLow {
	/// Emits the `OpVariable` of a `StackAlloca`. SPIR-V requires every function variable at the
	/// start of the first block, so these are emitted before anything else
	pub fn low_alloca(
		b: &mut Builder,
		cre: &lir::Krate,
		ty_low: &mut TypeLow,
		fctx: &mut FunCtx,
		id: lir::InstId,
	) -> Result<(), String> {
		let it = cre.get(id);
		let Expr::StackAlloca { kind } = it.kind else {
			return Ok(());
		};
		let Some(dest) = it.dest else {
			return Ok(());
		};

		match cre.get(kind).kind {
			// `()` has no storage.
			TypeKind::Unit => return Ok(()),
			TypeKind::Ptr { .. } => {
				return Err("SPIR-V: a variable cannot hold a pointer (logical addressing)".to_string());
			}
			TypeKind::Image(..) | TypeKind::Sampler => {
				fctx.opaque.insert(dest, None);
				return Ok(());
			}
			_ => {}
		}

		let natural = lir::StructRule::NATURAL;
		let ptr_ty = ty_low.pointer_type(b, cre, kind, StorageClass::Function, natural)?;
		let var_id = b.variable(ptr_ty, None, StorageClass::Function, None);
		fctx.ssa_map.insert(dest, var_id);
		fctx.ssa_ty.insert(dest, ptr_ty);
		fctx
			.ssa_ptr
			.insert(dest, PtrInfo::new(kind, StorageClass::Function));
		Ok(())
	}

	pub fn low_inst(
		b: &mut Builder,
		cre: &lir::Krate,
		ty_low: &mut TypeLow,
		m: &mut ModCtx,
		fctx: &mut FunCtx,
		id: lir::InstId,
	) -> Result<(), String> {
		let it = cre.get(id);
		let err = |e: rspirv::dr::Error| e.to_string();

		macro_rules! val {
			($v:expr, $hint:expr) => {
				ValueLow::low(b, cre, ty_low, m, fctx, &$v, $hint)?
			};
		}

		let res: Option<Res> = match it.kind {
			Expr::Phi { kind, .. } => {
				let ty = ty_low.low(b, cre, kind)?;
				let word = b.phi(ty, None, []).map_err(err)?;
				fctx.phis.push((word, it.kind));
				Some(Res {
					word,
					ty,
					ptr: ptr_info_of_type(cre, kind)?,
				})
			}

			// Emitted up front by `low_alloca`.
			Expr::StackAlloca { .. } => None,

			Expr::HeapStore {
				target,
				kind,
				value,
				..
			} => {
				if is_unit(cre, kind) {
					return Ok(());
				}
				if let Value::SSA(slot) = target
					&& fctx.opaque.contains_key(&slot)
				{
					let val_w = val!(value, Some(kind));
					match fctx.opaque.insert(slot, Some(val_w)) {
						Some(Some(prev)) if prev != val_w => {
							return Err("SPIR-V: a texture or sampler variable can be set only once".to_string());
						}
						_ => return Ok(()),
					}
				}
				let mem = fctx.ptr_info(m, &target);
				let target_ptr = val!(target, None);
				let mut val_w = val!(value, Some(kind));
				// Memory laid out explicitly holds its own copy of the type
				if let Some(mem) = mem
					&& let Some(explicit) = ty_low.explicit_of(b, cre, kind, mem)?
				{
					val_w = b.copy_logical(explicit, None, val_w).map_err(err)?;
				}
				let target_ptr = Self::matrix_place(b, ty_low, cre, kind, mem, target_ptr)?;
				let (access, operands) = Self::access(cre, mem, kind);
				b.store(target_ptr, val_w, access, operands).map_err(err)?;
				None
			}

			Expr::HeapLoad { target, kind, .. } => {
				if is_unit(cre, kind) {
					return Ok(());
				}
				if let Value::SSA(slot) = target
					&& let Some(&stored) = fctx.opaque.get(&slot)
				{
					let word =
						stored.ok_or("SPIR-V: a texture or sampler variable is read before it is set")?;
					let ty = ty_low.low(b, cre, kind)?;
					return Self::bind(fctx, it.dest, Res::val(word, ty));
				}
				let loaded_ptr = ptr_info_of_type(cre, kind)?;
				if loaded_ptr.is_some_and(|p| p.sc != StorageClass::PhysicalStorageBuffer) {
					return Err("SPIR-V: loading a pointer from memory is not supported".to_string());
				}
				let mem = fctx.ptr_info(m, &target);
				let target_ptr = val!(target, None);
				let target_ptr = Self::matrix_place(b, ty_low, cre, kind, mem, target_ptr)?;
				let res_ty = ty_low.low(b, cre, kind)?;
				let explicit = match mem {
					Some(mem) => ty_low.explicit_of(b, cre, kind, mem)?,
					None => None,
				};
				let (access, operands) = Self::access(cre, mem, kind);
				let loaded = b
					.load(
						explicit.unwrap_or(res_ty),
						None,
						target_ptr,
						access,
						operands,
					)
					.map_err(err)?;
				let loaded = match explicit {
					Some(_) => b.copy_logical(res_ty, None, loaded).map_err(err)?,
					None => loaded,
				};
				Some(Res {
					word: loaded,
					ty: res_ty,
					ptr: loaded_ptr,
				})
			}

			Expr::Syscall { .. } => {
				return Err("syscall is not supported on SPIR-V targets".to_string());
			}

			Expr::ReadBuiltin { builtin, kind } => {
				let res_ty = ty_low.low(b, cre, kind)?;
				let var = m.builtins[&builtin];
				Res::val(b.load(res_ty, None, var, None, []).map_err(err)?, res_ty)
			}

			Expr::ArrayLength { target, kind } => {
				let base = fctx
					.ptr_info(m, &target)
					.ok_or("SPIR-V: length of a non-pointer value")?;
				if !matches!(cre.get(base.pointee).kind, TypeKind::RuntimeArray(_)) {
					return Err("SPIR-V: length of a value that is not a runtime array".to_string());
				}
				if !TypeLow::is_explicit(base.sc) {
					return Err(
						"SPIR-V: the length of an array of textures is not known to the shader".to_string(),
					);
				}
				let ptr_w = val!(target, None);
				let u32_ty = ty_low.int_type(b, 32, false);
				let len = b.array_length(u32_ty, None, ptr_w, 0).map_err(err)?;
				let res_ty = ty_low.low(b, cre, kind)?;
				let len = if res_ty == u32_ty {
					len
				} else {
					b.u_convert(res_ty, None, len).map_err(err)?
				};
				Res::val(len, res_ty)
			}

			Expr::Texture { op, kind, args } => {
				let args: Vec<Value> = cre.extra_get(args).map(|id| *cre.get(id)).collect();
				let mut ws = Vec::with_capacity(args.len());
				for v in &args {
					ws.push(val!(*v, None));
				}
				let res_ty = ty_low.low(b, cre, kind)?;
				let res = Self::texture(b, m, ty_low, fctx, op, &args, &ws, res_ty)?;
				res.map(|w| Res::val(w, res_ty)).unwrap_or(None)
			}

			Expr::Barrier(barrier) => {
				// GLSL's `barrier()`, and with buffer memory for `storage_barrier()`
				let (memory, semantics) = match barrier {
					lir::Barrier::Workgroup => (scope::WORKGROUP, sem::ACQ_REL | sem::WORKGROUP),
					lir::Barrier::Storage => (scope::DEVICE, sem::ACQ_REL | sem::WORKGROUP | sem::UNIFORM),
				};
				let u32_ty = ty_low.int_type(b, 32, false);
				let exec = ty_low.constant(b, u32_ty, scope::WORKGROUP.into(), false);
				let memory = ty_low.constant(b, u32_ty, memory.into(), false);
				let semantics = ty_low.constant(b, u32_ty, semantics.into(), false);
				b.control_barrier(exec, memory, semantics).map_err(err)?;
				None
			}

			Expr::AtomicFence(_) => return Err("SPIR-V has no atomic fences".to_string()),
			Expr::Atomic {
				op,
				kind,
				ptr,
				args,
				..
			} => {
				let class = fctx
					.ptr_info(m, &ptr)
					.ok_or("SPIR-V: an atomic operation needs a pointer")?
					.sc;
				let ptr_w = val!(ptr, None);
				let mut ws = vec![];
				for v in cre
					.extra_get(args)
					.map(|id| *cre.get(id))
					.collect::<Vec<_>>()
				{
					ws.push(val!(v, Some(kind)));
				}
				let ty = ty_low.low(b, cre, kind)?;
				let res = Self::atomic(b, m, ty_low, cre, op, kind, ty, class, ptr_w, &ws)?;
				res.map(|w| Res::val(w, ty)).unwrap_or(None)
			}

			Expr::Subgroup { op, kind, args } => {
				let vals: Vec<Value> = cre.extra_get(args).map(|id| *cre.get(id)).collect();
				let mut ws = vec![];
				for v in vals {
					ws.push(val!(v, None));
				}
				let ty = ty_low.low(b, cre, kind)?;
				let res = Self::subgroup(b, m, ty_low, cre, op, kind, ty, &ws)?;
				Res::val(res, ty)
			}

			Expr::NonUniform { kind, val } => {
				let ty = ty_low.low(b, cre, kind)?;
				let val_w = val!(val, Some(kind));
				let res = b.copy_object(ty, None, val_w).map_err(err)?;
				Res::val(res, ty)
			}

			Expr::Demote => {
				m.capability(rspirv::spirv::Capability::DemoteToHelperInvocation);
				// Not a terminator, though rspirv's `demote_to_helper_invocation` ends the block
				let inst = rspirv::dr::Instruction::new(
					rspirv::spirv::Op::DemoteToHelperInvocation,
					None,
					None,
					vec![],
				);
				b.insert_into_block(rspirv::dr::InsertPoint::End, inst)
					.map_err(err)?;
				None
			}

			Expr::IntToPtr { kind, val } => {
				let ptr = ptr_info_of_type(cre, kind)?;
				if !ptr.is_some_and(|p| p.sc == StorageClass::PhysicalStorageBuffer) {
					return Err(
						"SPIR-V: only a physical storage buffer pointer can be made from an integer"
							.to_string(),
					);
				}
				let res_ty = ty_low.low(b, cre, kind)?;
				let val_w = val!(val, None);
				Some(Res {
					word: b.convert_u_to_ptr(res_ty, None, val_w).map_err(err)?,
					ty: res_ty,
					ptr,
				})
			}

			Expr::CallIndirect { .. } => {
				return Err("indirect call is not supported on SPIR-V targets".to_string());
			}

			Expr::Call { callee, args } => {
				let Value::GlobalRef(sym_id) = callee else {
					return Err("SPIR-V: only direct calls are supported".to_string());
				};
				let TypeKind::Fun { args: arg_tys, ret } = cre.get(cre.get(sym_id).ety).kind else {
					return Err("SPIR-V: call to a non-function symbol".to_string());
				};
				let callee_id = val!(callee, None);
				let arg_tys: Vec<_> = cre.extra_get(arg_tys).collect();
				let mut arg_words = Vec::new();
				for (arg_id, arg_ty) in cre.extra_get(args).zip(arg_tys) {
					if is_unit(cre, arg_ty) {
						continue;
					}
					let arg_val = *cre.get(arg_id);
					arg_words.push(val!(arg_val, Some(arg_ty)));
				}

				let ret_ty = ty_low.low(b, cre, ret)?;
				let call_res = b
					.function_call(ret_ty, None, callee_id, arg_words)
					.map_err(err)?;

				if is_unit(cre, ret) {
					None
				} else {
					Some(Res {
						word: call_res,
						ty: ret_ty,
						ptr: ptr_info_of_type(cre, ret)?,
					})
				}
			}

			Expr::Gep { target, kind, idx } => {
				let base = fctx
					.ptr_info(m, &target)
					.ok_or("SPIR-V: field access through a non-pointer value")?;
				let field_ty = match cre.get(kind).kind {
					TypeKind::Struct(fields, _) => cre
						.extra_get(fields)
						.nth(idx as usize)
						.ok_or_else(|| format!("field index {} out of bounds for struct", idx))?,
					TypeKind::Vector(elem, _) | TypeKind::Array(elem, _) => elem,
					TypeKind::Matrix { col, .. } => col,
					other => return Err(format!("GEP target kind is not an aggregate: {:?}", other)),
				};

				let base_w = val!(target, None);
				let u32_ty = ty_low.int_type(b, 32, false);
				let idx_w = ty_low.constant(b, u32_ty, idx as u64, false);
				let rule = lir::ExplicitLayout { cre }.part(base.rule, kind, field_ty);
				let ptr_ty = ty_low.pointer_type(b, cre, field_ty, base.sc, rule)?;
				let res = b
					.access_chain(ptr_ty, None, base_w, vec![idx_w])
					.map_err(err)?;
				Some(Res {
					word: res,
					ty: ptr_ty,
					ptr: Some(PtrInfo {
						pointee: field_ty,
						sc: base.sc,
						rule,
					}),
				})
			}

			Expr::GepDyn { target, kind, idx } => {
				let base = fctx
					.ptr_info(m, &target)
					.ok_or("SPIR-V: indexing through a non-pointer value")?;
				// MIR indexes from the first element; SPIR-V needs a pointer to the array itself.
				let elem = match cre.get(base.pointee).kind {
					TypeKind::Array(elem, _) | TypeKind::Vector(elem, _) | TypeKind::RuntimeArray(elem) => {
						elem
					}
					TypeKind::Matrix { col, .. } => col,
					_ => {
						return Err(
							"SPIR-V: pointer arithmetic is not supported (only array indexing)".to_string(),
						);
					}
				};
				if elem != kind {
					return Err("SPIR-V: indexed element type does not match the array".to_string());
				}

				let base_w = val!(target, None);
				let idx_w = val!(idx, None);
				let rule = lir::ExplicitLayout { cre }.part(base.rule, base.pointee, elem);
				let ptr_ty = ty_low.pointer_type(b, cre, elem, base.sc, rule)?;
				// A runtime array is the only member of the block that holds it
				let mut indices = vec![idx_w];
				if matches!(cre.get(base.pointee).kind, TypeKind::RuntimeArray(_))
					&& TypeLow::is_explicit(base.sc)
				{
					let u32_ty = ty_low.int_type(b, 32, false);
					indices.insert(0, ty_low.constant(b, u32_ty, 0, false));
				}
				let res = b.access_chain(ptr_ty, None, base_w, indices).map_err(err)?;
				if fctx.nonuniform.contains(&idx_w) || fctx.nonuniform.contains(&base_w) {
					Self::mark_nonuniform(b, m, fctx, res);
					let cap = match cre.get(elem).kind {
						TypeKind::Image(lir::ImageDesc {
							format: Some(_), ..
						}) => Some(Capability::StorageImageArrayNonUniformIndexing),
						TypeKind::Image(..) | TypeKind::Sampler => {
							Some(Capability::SampledImageArrayNonUniformIndexing)
						}
						_ if base.sc == StorageClass::StorageBuffer => {
							Some(Capability::StorageBufferArrayNonUniformIndexing)
						}
						_ => None,
					};
					if let Some(cap) = cap {
						m.capability(cap);
					}
				}
				Some(Res {
					word: res,
					ty: ptr_ty,
					ptr: Some(PtrInfo {
						pointee: elem,
						sc: base.sc,
						rule,
					}),
				})
			}

			Expr::Select {
				cond,
				then_val,
				else_val,
				kind,
			} => {
				if is_unit(cre, kind) {
					return Ok(());
				}
				let cond_w = val!(cond, None);
				let then_w = val!(then_val, Some(kind));
				let else_w = val!(else_val, Some(kind));
				let res_ty = ty_low.low(b, cre, kind)?;
				let sel = b
					.select(res_ty, None, cond_w, then_w, else_w)
					.map_err(err)?;
				Some(Res {
					word: sel,
					ty: res_ty,
					ptr: ptr_info_of_type(cre, kind)?,
				})
			}

			Expr::IntArithmetic {
				op,
				flg: _,
				flg2,
				kind,
				lhs,
				rhs,
			} => {
				let lhs_w = val!(lhs, Some(kind));
				let rhs_w = val!(rhs, Some(kind));
				let res_ty = ty_low.low(b, cre, kind)?;

				use lir::IntArithmeticOp::*;
				let res = match op {
					Add => b.i_add(res_ty, None, lhs_w, rhs_w),
					Sub => b.i_sub(res_ty, None, lhs_w, rhs_w),
					Mul => b.i_mul(res_ty, None, lhs_w, rhs_w),
					Div => match flg2 {
						lir::IntArithmeticFlg2::Signed => b.s_div(res_ty, None, lhs_w, rhs_w),
						lir::IntArithmeticFlg2::Unsigned => b.u_div(res_ty, None, lhs_w, rhs_w),
					},
					Rem => match flg2 {
						lir::IntArithmeticFlg2::Signed => b.s_rem(res_ty, None, lhs_w, rhs_w),
						lir::IntArithmeticFlg2::Unsigned => b.u_mod(res_ty, None, lhs_w, rhs_w),
					},
				}
				.map_err(err)?;

				Res::val(res, res_ty)
			}

			Expr::IntCondition {
				op,
				flg2,
				kind,
				lhs,
				rhs,
			} => {
				let lhs_w = val!(lhs, Some(kind));
				let rhs_w = val!(rhs, Some(kind));
				let bool_ty = b.type_bool();
				let is_bool = matches!(cre.get(kind).kind, TypeKind::Bool);

				use lir::{IntConditionFlg2::*, IntConditionOp::*};
				let res = match (op, flg2) {
					(Eq, _) if is_bool => b.logical_equal(bool_ty, None, lhs_w, rhs_w),
					(Ne, _) if is_bool => b.logical_not_equal(bool_ty, None, lhs_w, rhs_w),
					(Eq, _) => b.i_equal(bool_ty, None, lhs_w, rhs_w),
					(Ne, _) => b.i_not_equal(bool_ty, None, lhs_w, rhs_w),
					(Gt, Signed) => b.s_greater_than(bool_ty, None, lhs_w, rhs_w),
					(Gt, Unsigned) => b.u_greater_than(bool_ty, None, lhs_w, rhs_w),
					(GtEq, Signed) => b.s_greater_than_equal(bool_ty, None, lhs_w, rhs_w),
					(GtEq, Unsigned) => b.u_greater_than_equal(bool_ty, None, lhs_w, rhs_w),
					(Lt, Signed) => b.s_less_than(bool_ty, None, lhs_w, rhs_w),
					(Lt, Unsigned) => b.u_less_than(bool_ty, None, lhs_w, rhs_w),
					(LtEq, Signed) => b.s_less_than_equal(bool_ty, None, lhs_w, rhs_w),
					(LtEq, Unsigned) => b.u_less_than_equal(bool_ty, None, lhs_w, rhs_w),
				}
				.map_err(err)?;

				Res::val(res, bool_ty)
			}

			Expr::IntLogic { op, kind, lhs, rhs } => {
				let lhs_w = val!(lhs, Some(kind));
				let res_ty = ty_low.low(b, cre, kind)?;
				let is_bool = matches!(cre.get(kind).kind, TypeKind::Bool);

				use lir::IntLogicOp::*;
				let res = match op {
					And | Or | Xor => {
						let rhs_w = val!(rhs, Some(kind));
						match (op, is_bool) {
							(And, true) => b.logical_and(res_ty, None, lhs_w, rhs_w),
							(Or, true) => b.logical_or(res_ty, None, lhs_w, rhs_w),
							(Xor, true) => b.logical_not_equal(res_ty, None, lhs_w, rhs_w),
							(And, false) => b.bitwise_and(res_ty, None, lhs_w, rhs_w),
							(Or, false) => b.bitwise_or(res_ty, None, lhs_w, rhs_w),
							_ => b.bitwise_xor(res_ty, None, lhs_w, rhs_w),
						}
					}
					// The shift amount may have any integer type.
					Shl => {
						let rhs_w = val!(rhs, None);
						b.shift_left_logical(res_ty, None, lhs_w, rhs_w)
					}
					Shr => {
						let rhs_w = val!(rhs, None);
						if matches!(cre.get(kind).kind, TypeKind::Int(_, true)) {
							b.shift_right_arithmetic(res_ty, None, lhs_w, rhs_w)
						} else {
							b.shift_right_logical(res_ty, None, lhs_w, rhs_w)
						}
					}
				}
				.map_err(err)?;

				Res::val(res, res_ty)
			}

			Expr::IntUnary { op, kind, val } => {
				let val_w = val!(val, Some(kind));
				let res_ty = ty_low.low(b, cre, kind)?;
				let is_bool = matches!(cre.get(kind).kind, TypeKind::Bool);

				let res = match op {
					lir::IntUnaryOp::Not if is_bool => b.logical_not(res_ty, None, val_w),
					lir::IntUnaryOp::Not => b.not(res_ty, None, val_w),
					lir::IntUnaryOp::Neg => b.s_negate(res_ty, None, val_w),
					lir::IntUnaryOp::SwapBytes => {
						return Err("SPIR-V has no byte swap".to_string());
					}
				}
				.map_err(err)?;

				Res::val(res, res_ty)
			}

			Expr::IntCast { kind, val, signed } => {
				let res_ty = ty_low.low(b, cre, kind)?;
				let src_ty = match val {
					lir::Value::Const(lir::Const::Int { bits, .. }) => {
						Some(ty_low.int_type(b, bits as u32, true))
					}
					_ => fctx.value_ty(&val),
				};
				let src_ptr = fctx.ptr_info(m, &val);
				let val_w = val!(val, None);
				let res = match src_ptr {
					Some(p) if p.sc == StorageClass::PhysicalStorageBuffer => {
						b.convert_ptr_to_u(res_ty, None, val_w).map_err(err)?
					}
					Some(_) => {
						return Err(
							"SPIR-V: only a physical storage buffer pointer has an address".to_string(),
						);
					}
					None => Self::int_cast(b, ty_low, val_w, src_ty, res_ty, signed)?,
				};
				Res::val(res, res_ty)
			}

			Expr::FloatArithmetic { op, kind, lhs, rhs } => {
				let lhs_w = val!(lhs, Some(kind));
				let rhs_w = val!(rhs, Some(kind));
				let res_ty = ty_low.low(b, cre, kind)?;

				use lir::FloatArithmeticOp::*;
				let res = match op {
					Add => b.f_add(res_ty, None, lhs_w, rhs_w).map_err(err)?,
					Sub => b.f_sub(res_ty, None, lhs_w, rhs_w).map_err(err)?,
					Mul => b.f_mul(res_ty, None, lhs_w, rhs_w).map_err(err)?,
					Div => b.f_div(res_ty, None, lhs_w, rhs_w).map_err(err)?,
					Rem => b.f_rem(res_ty, None, lhs_w, rhs_w).map_err(err)?,
					Min => Self::glsl(b, m, res_ty, glsl::F_MIN, &[lhs_w, rhs_w])?,
					Max => Self::glsl(b, m, res_ty, glsl::F_MAX, &[lhs_w, rhs_w])?,
				};

				Res::val(res, res_ty)
			}

			Expr::FloatCondition {
				op,
				flg,
				kind,
				lhs,
				rhs,
			} => {
				let lhs_w = val!(lhs, Some(kind));
				let rhs_w = val!(rhs, Some(kind));
				let bool_ty = b.type_bool();

				use lir::{FloatConditionFlg::*, FloatConditionOp::*};
				let res = match (flg, op) {
					(Ordered, Eq) => b.f_ord_equal(bool_ty, None, lhs_w, rhs_w),
					(Ordered, Ne) => b.f_ord_not_equal(bool_ty, None, lhs_w, rhs_w),
					(Ordered, Gt) => b.f_ord_greater_than(bool_ty, None, lhs_w, rhs_w),
					(Ordered, GtEq) => b.f_ord_greater_than_equal(bool_ty, None, lhs_w, rhs_w),
					(Ordered, Lt) => b.f_ord_less_than(bool_ty, None, lhs_w, rhs_w),
					(Ordered, LtEq) => b.f_ord_less_than_equal(bool_ty, None, lhs_w, rhs_w),
					(Unordered, Eq) => b.f_unord_equal(bool_ty, None, lhs_w, rhs_w),
					(Unordered, Ne) => b.f_unord_not_equal(bool_ty, None, lhs_w, rhs_w),
					(Unordered, Gt) => b.f_unord_greater_than(bool_ty, None, lhs_w, rhs_w),
					(Unordered, GtEq) => b.f_unord_greater_than_equal(bool_ty, None, lhs_w, rhs_w),
					(Unordered, Lt) => b.f_unord_less_than(bool_ty, None, lhs_w, rhs_w),
					(Unordered, LtEq) => b.f_unord_less_than_equal(bool_ty, None, lhs_w, rhs_w),
				}
				.map_err(err)?;

				Res::val(res, bool_ty)
			}

			Expr::FloatUnary { op, kind, val } => {
				let val_w = val!(val, Some(kind));
				let res_ty = ty_low.low(b, cre, kind)?;
				let res = match op {
					lir::FloatUnaryOp::Neg => b.f_negate(res_ty, None, val_w).map_err(err)?,
					lir::FloatUnaryOp::Abs => Self::glsl(b, m, res_ty, glsl::F_ABS, &[val_w])?,
					lir::FloatUnaryOp::Sqrt => Self::glsl(b, m, res_ty, glsl::SQRT, &[val_w])?,
					lir::FloatUnaryOp::Floor => Self::glsl(b, m, res_ty, glsl::FLOOR, &[val_w])?,
					lir::FloatUnaryOp::Ceil => Self::glsl(b, m, res_ty, glsl::CEIL, &[val_w])?,
					lir::FloatUnaryOp::Sin => Self::glsl(b, m, res_ty, glsl::SIN, &[val_w])?,
					lir::FloatUnaryOp::Cos => Self::glsl(b, m, res_ty, glsl::COS, &[val_w])?,
					lir::FloatUnaryOp::Exp => Self::glsl(b, m, res_ty, glsl::EXP, &[val_w])?,
					lir::FloatUnaryOp::Exp2 => Self::glsl(b, m, res_ty, glsl::EXP2, &[val_w])?,
					lir::FloatUnaryOp::Log => Self::glsl(b, m, res_ty, glsl::LOG, &[val_w])?,
					lir::FloatUnaryOp::Log2 => Self::glsl(b, m, res_ty, glsl::LOG2, &[val_w])?,
					lir::FloatUnaryOp::Fwidth => b.fwidth(res_ty, None, val_w).map_err(err)?,
					lir::FloatUnaryOp::Dpdx => b.d_pdx(res_ty, None, val_w).map_err(err)?,
					lir::FloatUnaryOp::Dpdy => b.d_pdy(res_ty, None, val_w).map_err(err)?,
				};
				Res::val(res, res_ty)
			}

			Expr::FloatCast { kind, val } => {
				let res_ty = ty_low.low(b, cre, kind)?;
				let src_ty = fctx.value_ty(&val);
				let val_w = val!(val, None);
				let res = if src_ty == Some(res_ty) {
					val_w
				} else {
					b.f_convert(res_ty, None, val_w).map_err(err)?
				};
				Res::val(res, res_ty)
			}

			Expr::IntToFloatCast { kind, val, signed } => {
				let val_w = val!(val, None);
				let res_ty = ty_low.low(b, cre, kind)?;
				let res = if signed {
					b.convert_s_to_f(res_ty, None, val_w)
				} else {
					b.convert_u_to_f(res_ty, None, val_w)
				}
				.map_err(err)?;
				Res::val(res, res_ty)
			}

			Expr::Construct { kind, args } => {
				let mut hints: Vec<_> = match cre.get(kind).kind {
					TypeKind::Vector(elem, _) | TypeKind::Array(elem, _) => vec![elem],
					TypeKind::Matrix { col, .. } => vec![col],
					TypeKind::Struct(fields, _) => cre.extra_get(fields).collect(),
					_ => return Err("SPIR-V: construct of a type without parts".to_string()),
				};
				hints.resize(args.count() as usize, hints[0]);
				let res_ty = ty_low.low(b, cre, kind)?;
				let mut ws = Vec::new();
				for (id, hint) in cre.extra_get(args).zip(hints) {
					ws.push(val!(*cre.get(id), Some(hint)));
				}
				// Constant components make a constant, as image offsets must be
				let res = if cre
					.extra_get(args)
					.all(|id| matches!(cre.get(id), Value::Const(_)))
				{
					b.constant_composite(res_ty, ws)
				} else {
					b.composite_construct(res_ty, None, ws).map_err(err)?
				};
				Res::val(res, res_ty)
			}

			Expr::Extract { kind, val, idx } => {
				let res_ty = ty_low.low(b, cre, kind)?;
				let val_w = val!(val, None);
				let res = b
					.composite_extract(res_ty, None, val_w, [idx])
					.map_err(err)?;
				Some(Res {
					word: res,
					ty: res_ty,
					ptr: ptr_info_of_type(cre, kind)?,
				})
			}

			Expr::Shuffle {
				kind,
				lhs,
				rhs,
				mask,
				len,
			} => {
				let res_ty = ty_low.low(b, cre, kind)?;
				let lhs_w = val!(lhs, None);
				let rhs_w = val!(rhs, None);
				let mask = mask[..len as usize].iter().map(|&m| m as u32);
				let res = b
					.vector_shuffle(res_ty, None, lhs_w, rhs_w, mask)
					.map_err(err)?;
				Some(Res {
					word: res,
					ty: res_ty,
					ptr: ptr_info_of_type(cre, kind)?,
				})
			}

			Expr::Math { op, kind, args } => {
				let res_ty = ty_low.low(b, cre, kind)?;
				let mut ws = Vec::new();
				for id in cre.extra_get(args) {
					ws.push(val!(*cre.get(id), Some(kind)));
				}
				let res = Self::math(b, m, res_ty, op, &ws)?;
				Some(Res {
					word: res,
					ty: res_ty,
					ptr: ptr_info_of_type(cre, kind)?,
				})
			}

			Expr::FloatToIntCast { kind, val, signed } => {
				let val_w = val!(val, None);
				let res_ty = ty_low.low(b, cre, kind)?;
				let res = if signed {
					b.convert_f_to_s(res_ty, None, val_w)
				} else {
					b.convert_f_to_u(res_ty, None, val_w)
				}
				.map_err(err)?;
				Res::val(res, res_ty)
			}

			Expr::Simd { .. } => {
				return Err("SPIR-V: CPU portable SIMD instructions are not supported".to_string());
			}
		};

		if let (Some(dest), Some(res)) = (it.dest, &res)
			&& m.nonuniform.has(fctx.sym, Value::SSA(dest))
		{
			Self::mark_nonuniform(b, m, fctx, res.word);
		}
		Self::bind(fctx, it.dest, res)
	}

	/// An operation on the texture or storage image `ws[0]`.
	#[allow(clippy::too_many_arguments)]
	fn texture(
		b: &mut Builder,
		m: &mut ModCtx,
		ty_low: &mut TypeLow,
		fctx: &FunCtx,
		op: lir::TexOp,
		args: &[Value],
		ws: &[Word],
		res_ty: Word,
	) -> Result<Option<Word>, String> {
		use rspirv::spirv::ImageOperands as IO;
		use lir::TexOp as T;
		let err = |e: rspirv::dr::Error| e.to_string();
		let arg = |i: usize| {
			ws.get(i)
				.copied()
				.ok_or_else(|| format!("SPIR-V: `{op:?}` needs {} arguments", i + 1))
		};
		let img = arg(0)?;
		let img_ty = match args[0] {
			Value::SSA(_) | Value::Param(_) => fctx.value_ty(&args[0]),
			_ => None,
		}
		.ok_or("SPIR-V: a texture operation needs a texture value")?;
		let img_nonuniform = fctx.nonuniform.contains(&img);
		let mut combine = |b: &mut Builder, m: &mut ModCtx| -> Result<Word, String> {
			let sampler = arg(1)?;
			let sampled_ty = ty_low.sampled_image_type(b, img_ty);
			let sampled = b
				.sampled_image(sampled_ty, None, img, sampler)
				.map_err(err)?;
			if img_nonuniform || fctx.nonuniform.contains(&sampler) {
				b.decorate(sampled, rspirv::spirv::Decoration::NonUniform, []);
				m.capability(Capability::ShaderNonUniform);
			}
			Ok(sampled)
		};
		let is_constant = |b: &Builder, w: Word| {
			b.module_ref()
				.types_global_values
				.iter()
				.any(|i| i.result_id == Some(w))
		};

		let res = match op {
			T::Sample => {
				let sampled = combine(b, m)?;
				b.image_sample_implicit_lod(res_ty, None, sampled, arg(2)?, None, [])
					.map_err(err)?
			}
			T::SampleLod => {
				let sampled = combine(b, m)?;
				b.image_sample_explicit_lod(
					res_ty,
					None,
					sampled,
					arg(2)?,
					IO::LOD,
					[Operand::IdRef(arg(3)?)],
				)
				.map_err(err)?
			}
			T::SampleLodOffset => {
				let offset = arg(4)?;
				if !is_constant(b, offset) {
					return Err(
						"SPIR-V: the offset of `sample_lod_offset` must be a constant, as `ivec2 { x: 1, y: 0 }`"
							.to_string(),
					);
				}
				let sampled = combine(b, m)?;
				b.image_sample_explicit_lod(
					res_ty,
					None,
					sampled,
					arg(2)?,
					IO::LOD | IO::CONST_OFFSET,
					[Operand::IdRef(arg(3)?), Operand::IdRef(offset)],
				)
				.map_err(err)?
			}
			T::SampleGrad => {
				let sampled = combine(b, m)?;
				b.image_sample_explicit_lod(
					res_ty,
					None,
					sampled,
					arg(2)?,
					IO::GRAD,
					[Operand::IdRef(arg(3)?), Operand::IdRef(arg(4)?)],
				)
				.map_err(err)?
			}
			T::SampleCmp => {
				let sampled = combine(b, m)?;
				b.image_sample_dref_implicit_lod(res_ty, None, sampled, arg(2)?, arg(3)?, None, [])
					.map_err(err)?
			}
			T::Gather => {
				let comp = arg(3)?;
				if !is_constant(b, comp) {
					return Err("SPIR-V: the component of `gather` must be a constant".to_string());
				}
				let sampled = combine(b, m)?;
				b.image_gather(res_ty, None, sampled, arg(2)?, comp, None, [])
					.map_err(err)?
			}
			T::Fetch => b
				.image_fetch(
					res_ty,
					None,
					img,
					arg(1)?,
					Some(IO::LOD),
					[Operand::IdRef(arg(2)?)],
				)
				.map_err(err)?,
			T::Size => {
				m.capability(Capability::ImageQuery);
				match ws.get(1) {
					Some(&lod) => b
						.image_query_size_lod(res_ty, None, img, lod)
						.map_err(err)?,
					None => b.image_query_size(res_ty, None, img).map_err(err)?,
				}
			}
			T::Load => b
				.image_read(res_ty, None, img, arg(1)?, None, [])
				.map_err(err)?,
			T::Store => {
				b.image_write(img, arg(1)?, arg(2)?, None, [])
					.map_err(err)?;
				return Ok(None);
			}
		};
		Ok(Some(res))
	}

	/// An atomic operation on `ptr`, in the scope of the memory it points into, with relaxed
	/// ordering.
	#[allow(clippy::too_many_arguments)]
	fn atomic(
		b: &mut Builder,
		m: &mut ModCtx,
		ty_low: &mut TypeLow,
		cre: &lir::Krate,
		op: lir::AtomicOp,
		kind: lir::TypeId,
		ty: Word,
		class: StorageClass,
		ptr: Word,
		args: &[Word],
	) -> Result<Option<Word>, String> {
		use lir::AtomicOp as A;
		let err = |e: rspirv::dr::Error| e.to_string();
		let arg = |i: usize| {
			args
				.get(i)
				.copied()
				.ok_or_else(|| format!("SPIR-V: atomic `{op:?}` needs {} arguments", i + 1))
		};
		let signed = match cre.get(kind).kind {
			TypeKind::Int(bits, signed) => {
				if bits.get() == 64 {
					m.capability(Capability::Int64Atomics);
				}
				signed
			}
			_ => return Err("SPIR-V: atomic operations need an integer".to_string()),
		};
		let u32_ty = ty_low.int_type(b, 32, false);
		let memory = match class {
			StorageClass::Workgroup => scope::WORKGROUP,
			_ => scope::DEVICE,
		};
		let memory = ty_low.constant(b, u32_ty, memory.into(), false);
		let relaxed = ty_low.constant(b, u32_ty, sem::RELAXED.into(), false);

		let res = match op {
			A::Load => b.atomic_load(ty, None, ptr, memory, relaxed),
			A::Store => {
				b.atomic_store(ptr, memory, relaxed, arg(0)?).map_err(err)?;
				return Ok(None);
			}
			A::Add => b.atomic_i_add(ty, None, ptr, memory, relaxed, arg(0)?),
			A::Sub => b.atomic_i_sub(ty, None, ptr, memory, relaxed, arg(0)?),
			A::Min if signed => b.atomic_s_min(ty, None, ptr, memory, relaxed, arg(0)?),
			A::Min => b.atomic_u_min(ty, None, ptr, memory, relaxed, arg(0)?),
			A::Max if signed => b.atomic_s_max(ty, None, ptr, memory, relaxed, arg(0)?),
			A::Max => b.atomic_u_max(ty, None, ptr, memory, relaxed, arg(0)?),
			A::And => b.atomic_and(ty, None, ptr, memory, relaxed, arg(0)?),
			A::Or => b.atomic_or(ty, None, ptr, memory, relaxed, arg(0)?),
			A::Xor => b.atomic_xor(ty, None, ptr, memory, relaxed, arg(0)?),
			A::Exchange => b.atomic_exchange(ty, None, ptr, memory, relaxed, arg(0)?),
			A::CompareExchange => {
				b.atomic_compare_exchange(ty, None, ptr, memory, relaxed, relaxed, arg(1)?, arg(0)?)
			}
		};
		res.map(Some).map_err(err)
	}

	/// An operation across the active invocations of the subgroup.
	#[allow(clippy::too_many_arguments)]
	fn subgroup(
		b: &mut Builder,
		m: &mut ModCtx,
		ty_low: &mut TypeLow,
		cre: &lir::Krate,
		op: lir::SubgroupOp,
		kind: lir::TypeId,
		ty: Word,
		args: &[Word],
	) -> Result<Word, String> {
		use lir::SubgroupOp as G;
		use rspirv::spirv::GroupOperation::Reduce;
		let err = |e: rspirv::dr::Error| e.to_string();
		let arg = |i: usize| {
			args
				.get(i)
				.copied()
				.ok_or_else(|| format!("SPIR-V: subgroup `{op:?}` needs {} arguments", i + 1))
		};
		m.capability(Capability::GroupNonUniform);
		m.capability(match op {
			G::Add | G::Min | G::Max => Capability::GroupNonUniformArithmetic,
			G::All | G::Any => Capability::GroupNonUniformVote,
			G::BroadcastFirst => Capability::GroupNonUniformBallot,
			G::Shuffle => Capability::GroupNonUniformShuffle,
			G::Elect => Capability::GroupNonUniform,
		});
		let u32_ty = ty_low.int_type(b, 32, false);
		let exec = ty_low.constant(b, u32_ty, scope::SUBGROUP.into(), false);
		// The scalar kind of the value, for the arithmetic operations
		let elem = match cre.get(kind).kind {
			TypeKind::Vector(elem, _) => cre.get(elem).kind,
			kind => kind,
		};
		let float = matches!(elem, TypeKind::Float(_));
		let signed = matches!(elem, TypeKind::Int(_, true));

		let res = match op {
			G::Add if float => b.group_non_uniform_f_add(ty, None, exec, Reduce, arg(0)?, None),
			G::Add => b.group_non_uniform_i_add(ty, None, exec, Reduce, arg(0)?, None),
			G::Min if float => b.group_non_uniform_f_min(ty, None, exec, Reduce, arg(0)?, None),
			G::Min if signed => b.group_non_uniform_s_min(ty, None, exec, Reduce, arg(0)?, None),
			G::Min => b.group_non_uniform_u_min(ty, None, exec, Reduce, arg(0)?, None),
			G::Max if float => b.group_non_uniform_f_max(ty, None, exec, Reduce, arg(0)?, None),
			G::Max if signed => b.group_non_uniform_s_max(ty, None, exec, Reduce, arg(0)?, None),
			G::Max => b.group_non_uniform_u_max(ty, None, exec, Reduce, arg(0)?, None),
			G::All => b.group_non_uniform_all(ty, None, exec, arg(0)?),
			G::Any => b.group_non_uniform_any(ty, None, exec, arg(0)?),
			G::BroadcastFirst => b.group_non_uniform_broadcast_first(ty, None, exec, arg(0)?),
			G::Shuffle => b.group_non_uniform_shuffle(ty, None, exec, arg(0)?, arg(1)?),
			G::Elect => b.group_non_uniform_elect(ty, None, exec),
		};
		res.map_err(err)
	}

	/// Once for each word: a cast that changes nothing gives the word it was made from.
	pub fn mark_nonuniform(b: &mut Builder, m: &mut ModCtx, fctx: &mut FunCtx, word: Word) {
		if !fctx.nonuniform.insert(word) {
			return;
		}
		b.decorate(word, rspirv::spirv::Decoration::NonUniform, []);
		m.capability(Capability::ShaderNonUniform);
	}

	fn bind(fctx: &mut FunCtx, dest: Option<lir::SSA>, res: Option<Res>) -> Result<(), String> {
		if let (Some(dest), Some(res)) = (dest, res) {
			fctx.ssa_map.insert(dest, res.word);
			fctx.ssa_ty.insert(dest, res.ty);
			if let Some(ptr) = res.ptr {
				fctx.ssa_ptr.insert(dest, ptr);
			}
		}
		Ok(())
	}

	fn math(
		b: &mut Builder,
		m: &mut ModCtx,
		res_ty: Word,
		op: lir::MathOp,
		args: &[Word],
	) -> Result<Word, String> {
		let err = |e: rspirv::dr::Error| e.to_string();
		use lir::MathOp::*;
		let inst = match op {
			Abs => glsl::F_ABS,
			Sqrt => glsl::SQRT,
			Floor => glsl::FLOOR,
			Ceil => glsl::CEIL,
			Round => glsl::ROUND,
			Fract => glsl::FRACT,
			Sign => glsl::F_SIGN,
			Exp => glsl::EXP,
			Exp2 => glsl::EXP2,
			Log => glsl::LOG,
			Log2 => glsl::LOG2,
			Sin => glsl::SIN,
			Cos => glsl::COS,
			Atan => glsl::ATAN,
			Acos => glsl::ACOS,
			Min => glsl::F_MIN,
			Max => glsl::F_MAX,
			Pow => glsl::POW,
			Atan2 => glsl::ATAN2,
			Step => glsl::STEP,
			Clamp => glsl::F_CLAMP,
			Mix => glsl::F_MIX,
			Smoothstep => glsl::SMOOTH_STEP,
			Fma => glsl::FMA,
			Length => glsl::LENGTH,
			Normalize => glsl::NORMALIZE,
			Cross => glsl::CROSS,
			Reflect => glsl::REFLECT,
			Distance => glsl::DISTANCE,

			Dot => return b.dot(res_ty, None, args[0], args[1]).map_err(err),
			MatTimesVec => {
				return b
					.matrix_times_vector(res_ty, None, args[0], args[1])
					.map_err(err);
			}
			VecTimesMat => {
				return b
					.vector_times_matrix(res_ty, None, args[0], args[1])
					.map_err(err);
			}
			MatTimesMat => {
				return b
					.matrix_times_matrix(res_ty, None, args[0], args[1])
					.map_err(err);
			}
			Transpose => return b.transpose(res_ty, None, args[0]).map_err(err),
			Bitcast => return b.bitcast(res_ty, None, args[0]).map_err(err),
		};
		Self::glsl(b, m, res_ty, inst, args)
	}

	fn glsl(
		b: &mut Builder,
		m: &mut ModCtx,
		res_ty: Word,
		inst: u32,
		args: &[Word],
	) -> Result<Word, String> {
		let set = m.glsl(b);
		b.ext_inst(
			res_ty,
			None,
			set,
			inst,
			args.iter().map(|&w| Operand::IdRef(w)),
		)
		.map_err(|e| e.to_string())
	}

	/// `ptr` as the member of a struct when it points at matrices in a physical storage buffer:
	/// only a struct member can say how matrices are laid out.
	fn matrix_place(
		b: &mut Builder,
		ty_low: &mut TypeLow,
		cre: &lir::Krate,
		kind: lir::TypeId,
		mem: Option<PtrInfo>,
		ptr: Word,
	) -> Result<Word, String> {
		let Some(mem) = mem.filter(|p| p.sc == StorageClass::PhysicalStorageBuffer) else {
			return Ok(ptr);
		};
		if !TypeLow::holds_matrices(cre, kind) {
			return Ok(ptr);
		}
		let err = |e: rspirv::dr::Error| e.to_string();
		let holder = ty_low.block(b, cre, kind, mem.rule)?;
		let holder_ptr = b.type_pointer(None, mem.sc, holder);
		let place = ty_low.pointer_type(b, cre, kind, mem.sc, mem.rule)?;
		let u32_ty = ty_low.int_type(b, 32, false);
		let first = ty_low.constant(b, u32_ty, 0, false);
		let ptr = b.bitcast(holder_ptr, None, ptr).map_err(err)?;
		b.access_chain(place, None, ptr, [first]).map_err(err)
	}

	/// The memory operands of an access to `kind` through `mem`: a physical storage buffer access
	/// states its alignment.
	fn access(
		cre: &lir::Krate,
		mem: Option<PtrInfo>,
		kind: lir::TypeId,
	) -> (
		Option<rspirv::spirv::MemoryAccess>,
		Vec<rspirv::dr::Operand>,
	) {
		match mem {
			Some(mem) if mem.sc == StorageClass::PhysicalStorageBuffer => {
				let (align, _) = lir::ExplicitLayout { cre }.align_size(kind, mem.rule);
				(
					Some(rspirv::spirv::MemoryAccess::ALIGNED),
					vec![rspirv::dr::Operand::LiteralBit32(align as u32)],
				)
			}
			_ => (None, vec![]),
		}
	}

	/// Integer conversion. SPIR-V rejects `OpSConvert`/`OpUConvert` between equal widths, and
	/// treats `i32` and `u32` as different types
	fn int_cast(
		b: &mut Builder,
		ty_low: &mut TypeLow,
		val: Word,
		src_ty: Option<Word>,
		dst_ty: Word,
		signed: bool,
	) -> Result<Word, String> {
		let err = |e: rspirv::dr::Error| e.to_string();
		let bool_ty = b.type_bool();

		if src_ty == Some(dst_ty) {
			return Ok(val);
		}

		if src_ty == Some(bool_ty) {
			let (width, _) = ty_low
				.int_info(dst_ty)
				.ok_or("SPIR-V: bool cast to a non-integer")?;
			let one = ty_low.constant(b, dst_ty, 1, width > 32);
			let zero = ty_low.constant(b, dst_ty, 0, width > 32);
			return b.select(dst_ty, None, val, one, zero).map_err(err);
		}

		let src = src_ty.and_then(|t| ty_low.int_info(t));
		let (dst_width, dst_signed) = ty_low
			.int_info(dst_ty)
			.ok_or("SPIR-V: integer cast to a non-integer type")?;

		if let Some((src_width, _)) = src
			&& src_width == dst_width
		{
			return b.bitcast(dst_ty, None, val).map_err(err);
		}

		if signed {
			// `OpSConvert` accepts a result of either signedness
			b.s_convert(dst_ty, None, val).map_err(err)
		} else if !dst_signed {
			b.u_convert(dst_ty, None, val).map_err(err)
		} else {
			// `OpUConvert` needs an unsigned result: convert, then reinterpret
			let unsigned_ty = ty_low.int_type(b, dst_width, false);
			let wide = b.u_convert(unsigned_ty, None, val).map_err(err)?;
			b.bitcast(dst_ty, None, wide).map_err(err)
		}
	}

	#[allow(clippy::too_many_arguments)]
	pub fn low_term(
		b: &mut Builder,
		cre: &lir::Krate,
		ty_low: &mut TypeLow,
		m: &ModCtx,
		fctx: &FunCtx,
		block_map: &FxHashMap<lir::BlokId, Word>,
		blk: &lir::Block,
	) -> Result<(), String> {
		let err = |e: rspirv::dr::Error| e.to_string();
		let label = |bb: &lir::BlokId| {
			block_map
				.get(bb)
				.copied()
				.ok_or_else(|| format!("SPIR-V: undefined block {:?}", bb))
		};

		match blk.merge {
			Some(lir::Merge::Selection { merge_bb }) => {
				b.selection_merge(label(&merge_bb)?, SelectionControl::NONE)
					.map_err(err)?;
			}
			Some(lir::Merge::Loop {
				merge_bb,
				continue_bb,
			}) => {
				b.loop_merge(
					label(&merge_bb)?,
					label(&continue_bb)?,
					LoopControl::NONE,
					vec![],
				)
				.map_err(err)?;
			}
			None => {}
		}

		match &blk.term {
			Terminator::Jump(to) => {
				b.branch(label(to)?).map_err(err)?;
			}

			Terminator::Branch {
				cond,
				then_bb,
				else_bb,
			} => {
				let cond_w = ValueLow::low(b, cre, ty_low, m, fctx, cond, None)?;
				b.branch_conditional(cond_w, label(then_bb)?, label(else_bb)?, vec![])
					.map_err(err)?;
			}

			Terminator::Return(ret_val) if fctx.entry.is_some() => {
				let res = match (fctx.ret_ty, ret_val) {
					(Some(ret_ty), Some(v)) => Some(ValueLow::low(b, cre, ty_low, m, fctx, v, Some(ret_ty))?),
					_ => None,
				};
				let io = &m.entries[&fctx.entry.unwrap()];
				crate::entry_p::EntryLow::write_outputs(b, cre, ty_low, io, res)?;
				b.ret().map_err(err)?;
			}
			Terminator::Return(ret_val) => match (fctx.ret_ty, ret_val) {
				(Some(ret_ty), Some(v)) => {
					let val_w = ValueLow::low(b, cre, ty_low, m, fctx, v, Some(ret_ty))?;
					b.ret_value(val_w).map_err(err)?;
				}
				_ => b.ret().map_err(err)?,
			},

			Terminator::Unreachable | Terminator::Trap => {
				b.unreachable().map_err(err)?;
			}
		}

		Ok(())
	}
}


fn is_unit(cre: &lir::Krate, ty: lir::TypeId) -> bool {
	matches!(cre.get(ty).kind, TypeKind::Unit)
}

/// Pointer info for a value of the given MIR type, when it is a pointer
pub fn ptr_info_of_type(cre: &lir::Krate, ty: lir::TypeId) -> Result<Option<PtrInfo>, String> {
	match cre.get(ty).kind {
		TypeKind::Ptr {
			space,
			pointee,
			rule,
		} => {
			let pointee = pointee
				.ok_or("SPIR-V: pointer without a pointee type (untyped pointers are not supported)")?;
			Ok(Some(PtrInfo {
				pointee,
				sc: crate::type_p::storage_class(space)?,
				rule,
			}))
		}
		_ => Ok(None),
	}
}
