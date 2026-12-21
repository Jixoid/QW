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
use qwc_lir::{self as mir, PushOkApi, Value};

use crate::{Ctx, FunBuilder, Niche, TypeLow, VariantEncoding, niche::variant_payloads};


/// The memory form of a variant value, after `niche::low_variant_type`.
pub struct VariantShape {
	enc: VariantEncoding,
	ty: mir::TypeId,
	payloads: Vec<mir::TypeId>,
}

impl VariantShape {
	pub fn of(ctx: &mut Ctx, sum: &mut Summary, hir_ty: hir::TypeId) -> Status<Self> {
		let ty = TypeLow::low(ctx, sum, hir_ty)?;
		let enc = ctx.cmap.cache_variant[&hir_ty];
		let mut payloads = vec![];
		for payload in variant_payloads(ctx, hir_ty) {
			payloads.push(TypeLow::low(ctx, sum, payload)?);
		}
		Success(Self { enc, ty, payloads })
	}

	pub fn ty(&self) -> mir::TypeId {
		self.ty
	}

	fn is_zst(&self, ctx: &Ctx, case: u32) -> bool {
		ctx.cre.get(self.payloads[case as usize]).layout.is_zst()
	}

	/// Writes case `case` with payload `val` into `slot`.
	pub fn store(&self, ctx: &mut Ctx, bbld: &mut FunBuilder, slot: Value, case: u32, val: Value) {
		let payload_ty = self.payloads[case as usize];
		match self.enc {
			VariantEncoding::Uninhabited => {}
			VariantEncoding::Single { .. } => {
				if !self.is_zst(ctx, case) {
					bbld.build_store(slot, payload_ty, val);
				}
			}
			VariantEncoding::Niche {
				data_variant,
				niche,
				payload_count,
			} => {
				if case == data_variant as u32 {
					let (kind, val) = if matches!(ctx.cre.get(payload_ty).kind, mir::TypeKind::Bool)
						&& !matches!(ctx.cre.get(self.ty).kind, mir::TypeKind::Bool)
					{
						(self.ty, Self::int_cast(bbld, self.ty, val))
					} else {
						(payload_ty, val)
					};
					bbld.build_store(slot, kind, val);
				} else {
					let (niche_ty, start) = Self::niche_const(ctx, niche);
					let code = if payload_count > 1 {
						let raw = Self::int_cast(bbld, niche_ty, val);
						Self::int_op(bbld, mir::IntArithmeticOp::Add, niche_ty, raw, start)
					} else {
						start
					};
					let ptr = Self::niche_ptr(ctx, bbld, slot, niche);
					bbld.build_store(ptr, niche_ty, code);
				}
			}
			VariantEncoding::Direct { .. } | VariantEncoding::Tagged { .. } => {
				let (tag_ty, tag) = self.tag(ctx, case);
				let tag_ptr = self.tag_ptr(ctx, bbld, slot);
				bbld.build_store(tag_ptr, tag_ty, tag);
				if !self.is_zst(ctx, case) {
					let ptr = self.payload_ptr(bbld, slot);
					bbld.build_store(ptr, payload_ty, val);
				}
			}
		}
	}

	/// Whether the value in `slot` is case `case`.
	pub fn is(&self, ctx: &mut Ctx, bbld: &mut FunBuilder, slot: Value, case: u32) -> Value {
		match self.enc {
			VariantEncoding::Uninhabited => Value::Const(mir::Const::Bool(false)),
			VariantEncoding::Single { variant } => Value::Const(mir::Const::Bool(case == variant as u32)),
			VariantEncoding::Niche {
				data_variant,
				niche,
				payload_count,
			} => {
				let (niche_ty, start) = Self::niche_const(ctx, niche);
				let ptr = Self::niche_ptr(ctx, bbld, slot, niche);
				let code = bbld.build_load(ptr, niche_ty);
				let is_data = case == data_variant as u32;
				if payload_count > 1 {
					let off = Self::int_op(bbld, mir::IntArithmeticOp::Sub, niche_ty, code, start);
					let count = Self::int_const(niche.size, payload_count);
					let op = if is_data {
						mir::IntConditionOp::GtEq
					} else {
						mir::IntConditionOp::Lt
					};
					Self::int_cmp(bbld, op, niche_ty, off, count)
				} else {
					let op = if is_data {
						mir::IntConditionOp::Ne
					} else {
						mir::IntConditionOp::Eq
					};
					Self::int_cmp(bbld, op, niche_ty, code, start)
				}
			}
			VariantEncoding::Direct { .. } | VariantEncoding::Tagged { .. } => {
				let (tag_ty, tag) = self.tag(ctx, case);
				let tag_ptr = self.tag_ptr(ctx, bbld, slot);
				let found = bbld.build_load(tag_ptr, tag_ty);
				Self::int_cmp(bbld, mir::IntConditionOp::Eq, tag_ty, found, tag)
			}
		}
	}

	/// The payload of the value in `slot`, which is case `case`.
	pub fn payload(&self, ctx: &mut Ctx, bbld: &mut FunBuilder, slot: Value, case: u32) -> Value {
		let payload_ty = self.payloads[case as usize];
		if self.is_zst(ctx, case) {
			return Value::Const(mir::Const::Unit);
		}
		match self.enc {
			VariantEncoding::Uninhabited => Value::Const(mir::Const::Unit),
			VariantEncoding::Single { .. } => bbld.build_load(slot, payload_ty),
			VariantEncoding::Niche {
				data_variant,
				niche,
				..
			} => {
				if case == data_variant as u32 {
					bbld.build_load(slot, payload_ty)
				} else {
					let (niche_ty, start) = Self::niche_const(ctx, niche);
					let ptr = Self::niche_ptr(ctx, bbld, slot, niche);
					let code = bbld.build_load(ptr, niche_ty);
					let raw = Self::int_op(bbld, mir::IntArithmeticOp::Sub, niche_ty, code, start);
					Self::int_cast(bbld, payload_ty, raw)
				}
			}
			VariantEncoding::Direct { .. } | VariantEncoding::Tagged { .. } => {
				let ptr = self.payload_ptr(bbld, slot);
				bbld.build_load(ptr, payload_ty)
			}
		}
	}


	fn has_payload_field(&self, ctx: &Ctx) -> bool {
		matches!(ctx.cre.get(self.ty).kind, mir::TypeKind::Struct(..))
	}

	fn tag(&self, ctx: &Ctx, case: u32) -> (mir::TypeId, Value) {
		let tag_ty = if self.has_payload_field(ctx) {
			let mir::TypeKind::Struct(rng, _) = ctx.cre.get(self.ty).kind else {
				unreachable!()
			};
			ctx.cre.extra_get(rng).next().unwrap()
		} else {
			self.ty
		};
		let tag = match ctx.cre.get(tag_ty).kind {
			mir::TypeKind::Bool => mir::Const::Bool(case == 1),
			mir::TypeKind::Int(bits, _) if bits.get() == 16 => mir::Const::I16(case as u16),
			_ => mir::Const::I8(case as u8),
		};
		(tag_ty, Value::Const(tag))
	}

	fn tag_ptr(&self, ctx: &Ctx, bbld: &mut FunBuilder, slot: Value) -> Value {
		if self.has_payload_field(ctx) {
			Self::gep(bbld, slot, self.ty, 0)
		} else {
			slot
		}
	}

	fn payload_ptr(&self, bbld: &mut FunBuilder, slot: Value) -> Value {
		Self::gep(bbld, slot, self.ty, 1)
	}

	fn gep(bbld: &mut FunBuilder, target: Value, kind: mir::TypeId, idx: u32) -> Value {
		bbld
			.emit(mir::Expr::Gep { target, kind, idx })
			.unwrap()
			.into()
	}

	fn niche_ptr(ctx: &mut Ctx, bbld: &mut FunBuilder, slot: Value, niche: Niche) -> Value {
		if niche.offset == 0 {
			return slot;
		}
		let bytes = mir::Type {
			kind: mir::TypeKind::Array(ctx.tin.ty_u8(), niche.offset + 1),
			layout: mir::Layout::new_sst(niche.offset + 1, 1),
		}
		.push(ctx.cre);
		Self::gep(bbld, slot, bytes, niche.offset as u32)
	}

	fn niche_const(ctx: &Ctx, niche: Niche) -> (mir::TypeId, Value) {
		let ty = match niche.size {
			1 => ctx.tin.ty_u8(),
			2 => ctx.tin.ty_u16(),
			4 => ctx.tin.ty_u32(),
			8 => ctx.tin.ty_u64(),
			_ => ctx.tin.ty_u128(),
		};
		(ty, Self::int_const(niche.size, niche.start))
	}

	fn int_const(size: u8, val: u128) -> Value {
		Value::Const(match size {
			1 => mir::Const::I8(val as u8),
			2 => mir::Const::I16(val as u16),
			4 => mir::Const::I32(val as u32),
			8 => mir::Const::I64(val as u64),
			_ => mir::Const::I128(val),
		})
	}

	fn int_cast(bbld: &mut FunBuilder, kind: mir::TypeId, val: Value) -> Value {
		bbld
			.emit(mir::Expr::IntCast {
				kind,
				val,
				signed: false,
			})
			.unwrap()
			.into()
	}

	fn int_op(
		bbld: &mut FunBuilder,
		op: mir::IntArithmeticOp,
		kind: mir::TypeId,
		lhs: Value,
		rhs: Value,
	) -> Value {
		bbld
			.emit(mir::Expr::IntArithmetic {
				op,
				flg: mir::IntArithmeticFlg::Overflow,
				flg2: mir::IntArithmeticFlg2::Unsigned,
				kind,
				lhs,
				rhs,
			})
			.unwrap()
			.into()
	}

	fn int_cmp(
		bbld: &mut FunBuilder,
		op: mir::IntConditionOp,
		kind: mir::TypeId,
		lhs: Value,
		rhs: Value,
	) -> Value {
		bbld
			.emit(mir::Expr::IntCondition {
				op,
				flg2: mir::IntConditionFlg2::Unsigned,
				kind,
				lhs,
				rhs,
			})
			.unwrap()
			.into()
	}
}
