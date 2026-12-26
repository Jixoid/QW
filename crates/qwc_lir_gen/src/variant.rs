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
use qwc_lir::{self as lir, PushOkApi, Value};
use qwc_mir as mir;

use crate::{Ctx, FunBuilder, Niche, TypeLow, VariantEncoding};


/// The memory form of a variant value, after `niche::low_variant_type`.
pub struct VariantShape {
	enc: VariantEncoding,
	ty: lir::TypeId,
	payloads: Vec<lir::TypeId>,
}

impl VariantShape {
	pub fn of(ctx: &mut Ctx, sum: &mut Summary, id: mir::TypeId) -> Status<Self> {
		let ty = TypeLow::of(ctx, sum, id)?;
		let enc = ctx.cmap.types.variants[&id];
		let mut payloads = vec![];
		for payload in ctx.mir.types.parts(id).to_vec() {
			payloads.push(TypeLow::of(ctx, sum, payload)?);
		}
		Success(Self { enc, ty, payloads })
	}

	pub fn ty(&self) -> lir::TypeId {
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
			} => {
				if case == data_variant as u32 {
					let (kind, val) = if matches!(ctx.cre.get(payload_ty).kind, lir::TypeKind::Bool)
						&& !matches!(ctx.cre.get(self.ty).kind, lir::TypeKind::Bool)
					{
						(self.ty, Self::int_cast(bbld, self.ty, val))
					} else {
						(payload_ty, val)
					};
					bbld.build_store(slot, kind, val);
				} else {
					let (niche_ty, start) = Self::niche_const(ctx, niche);
					let ptr = Self::niche_ptr(ctx, bbld, slot, niche);
					bbld.build_store(ptr, niche_ty, start);
				}
			}
			VariantEncoding::Direct { .. } | VariantEncoding::Tagged { .. } => {
				let (tag_ty, tag) = self.tag(ctx, case);
				let tag_ptr = self.tag_ptr(ctx, bbld, slot);
				bbld.build_store(tag_ptr, tag_ty, tag);
				if !self.is_zst(ctx, case) {
					let ptr = self.payload_ptr(ctx, bbld, slot, case);
					bbld.build_store(ptr, payload_ty, val);
				}
			}
		}
	}

	/// Case `case` with the known payload `val`; `None` if the payload is stored as another type.
	pub fn constant(&self, ctx: &mut Ctx, case: u32, val: Value) -> Option<Value> {
		let payload_ty = self.payloads[case as usize];
		match self.enc {
			VariantEncoding::Uninhabited => None,
			VariantEncoding::Single { .. } => Some(val),
			VariantEncoding::Niche {
				data_variant,
				niche,
			} => {
				if case != data_variant as u32 {
					return Self::niche_value(ctx, self.ty, niche);
				}
				Some(match val {
					Value::Const(lir::Const::Bool(b)) if self.ty != payload_ty => {
						lir::Const::int(8, b as u128).into()
					}
					_ => val,
				})
			}
			VariantEncoding::Direct { .. } | VariantEncoding::Tagged { .. } => {
				let (_, tag) = self.tag(ctx, case);
				let lir::TypeKind::Struct(fields, _) = ctx.cre.get(self.ty).kind else {
					return Some(tag);
				};
				let fields: Vec<_> = ctx.cre.extra_get(fields).collect();
				let mut parts = vec![tag.push(ctx.cre)];
				let own = self.payload_field(ctx, case) as usize;
				for (at, field) in fields.into_iter().enumerate().skip(1) {
					let part = if at != own || self.is_zst(ctx, case) {
						lir::Const::Zero(field).into()
					} else if field == payload_ty {
						val
					} else {
						return None;
					};
					parts.push(part.push(ctx.cre));
				}
				let rng = ctx.cre.extra(&parts);
				Some(lir::Const::Struct { kind: self.ty, rng }.into())
			}
		}
	}

	/// A value of the type `ty` with the pattern of `niche` and zeros around it.
	fn niche_value(ctx: &mut Ctx, ty: lir::TypeId, niche: Niche) -> Option<Value> {
		if niche.start == 0 {
			return Some(lir::Const::Zero(ty).into());
		}
		match ctx.cre.get(ty).kind {
			lir::TypeKind::Bool | lir::TypeKind::Int(..) if niche.offset == 0 => {
				Some(lir::Const::int(niche.bits, niche.start).into())
			}
			lir::TypeKind::Struct(fields, _) => {
				let fields: Vec<_> = ctx.cre.extra_get(fields).collect();
				let mut parts = vec![];
				let mut end = 0;
				for field in fields {
					let layout = ctx.cre.get(field).layout;
					let size = layout.aligned_size().unwrap_or(0);
					let start = if size == 0 {
						end
					} else {
						layout.align_to(end)?
					};
					end = start + size;
					let part = if (start..end).contains(&niche.offset) {
						let offset = niche.offset - start;
						Self::niche_value(ctx, field, Niche { offset, ..niche })?
					} else {
						lir::Const::Zero(field).into()
					};
					parts.push(part.push(ctx.cre));
				}
				let rng = ctx.cre.extra(&parts);
				Some(lir::Const::Struct { kind: ty, rng }.into())
			}
			_ => None,
		}
	}

	/// Whether the value in `slot` is case `case`.
	pub fn is(&self, ctx: &mut Ctx, bbld: &mut FunBuilder, slot: Value, case: u32) -> Value {
		match self.enc {
			VariantEncoding::Uninhabited => Value::Const(lir::Const::Bool(false)),
			VariantEncoding::Single { variant } => Value::Const(lir::Const::Bool(case == variant as u32)),
			VariantEncoding::Niche {
				data_variant,
				niche,
			} => {
				let (niche_ty, start) = Self::niche_const(ctx, niche);
				let ptr = Self::niche_ptr(ctx, bbld, slot, niche);
				let code = bbld.build_load(ptr, niche_ty);
				let op = if case == data_variant as u32 {
					lir::IntConditionOp::Ne
				} else {
					lir::IntConditionOp::Eq
				};
				Self::int_cmp(bbld, op, niche_ty, code, start)
			}
			VariantEncoding::Direct { .. } | VariantEncoding::Tagged { .. } => {
				let (tag_ty, tag) = self.tag(ctx, case);
				let tag_ptr = self.tag_ptr(ctx, bbld, slot);
				let found = bbld.build_load(tag_ptr, tag_ty);
				Self::int_cmp(bbld, lir::IntConditionOp::Eq, tag_ty, found, tag)
			}
		}
	}

	/// Where the payload of the value in `slot`, which is case `case`, is; none if it has no size.
	pub fn payload_place(
		&self,
		ctx: &Ctx,
		bbld: &mut FunBuilder,
		slot: Value,
		case: u32,
	) -> Option<Value> {
		if self.is_zst(ctx, case) {
			return None;
		}
		match self.enc {
			VariantEncoding::Uninhabited => None,
			VariantEncoding::Single { .. } | VariantEncoding::Niche { .. } => Some(slot),
			VariantEncoding::Direct { .. } | VariantEncoding::Tagged { .. } => {
				Some(self.payload_ptr(ctx, bbld, slot, case))
			}
		}
	}


	fn has_payload_field(&self, ctx: &Ctx) -> bool {
		matches!(ctx.cre.get(self.ty).kind, lir::TypeKind::Struct(..))
	}

	fn tag(&self, ctx: &Ctx, case: u32) -> (lir::TypeId, Value) {
		let tag_ty = if self.has_payload_field(ctx) {
			let lir::TypeKind::Struct(rng, _) = ctx.cre.get(self.ty).kind else {
				unreachable!()
			};
			ctx.cre.extra_get(rng).next().unwrap()
		} else {
			self.ty
		};
		let tag = match ctx.cre.get(tag_ty).kind {
			lir::TypeKind::Bool => lir::Const::Bool(case == 1),
			lir::TypeKind::Int(bits, _) => lir::Const::int(bits.get() as u16, case as u128),
			_ => lir::Const::int(8, case as u128),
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

	fn payload_ptr(&self, ctx: &Ctx, bbld: &mut FunBuilder, slot: Value, case: u32) -> Value {
		Self::gep(bbld, slot, self.ty, self.payload_field(ctx, case))
	}

	/// The field that holds what `case` carries.
	fn payload_field(&self, ctx: &Ctx, case: u32) -> u32 {
		let lir::TypeKind::Struct(fields, _) = ctx.cre.get(self.ty).kind else {
			unreachable!()
		};
		let own = self.payloads[case as usize];
		let own = (ctx.cre.extra_get(fields).skip(1)).position(|field| field == own);
		own.map_or(1, |at| at as u32 + 1)
	}

	fn gep(bbld: &mut FunBuilder, target: Value, kind: lir::TypeId, idx: u32) -> Value {
		bbld
			.emit(lir::Expr::Gep { target, kind, idx })
			.unwrap()
			.into()
	}

	fn niche_ptr(ctx: &mut Ctx, bbld: &mut FunBuilder, slot: Value, niche: Niche) -> Value {
		if niche.offset == 0 {
			return slot;
		}
		let bytes = lir::Type {
			kind: lir::TypeKind::Array(ctx.tin.ty_u8(), niche.offset + 1),
			layout: lir::Layout::new_sst(niche.offset + 1, 1),
		}
		.push(ctx.cre);
		Self::gep(bbld, slot, bytes, niche.offset as u32)
	}

	fn niche_const(ctx: &mut Ctx, niche: Niche) -> (lir::TypeId, Value) {
		let ty = ctx.tin.ty_int(ctx.cre, niche.bits, false);
		(ty, lir::Const::int(niche.bits, niche.start).into())
	}

	fn int_cast(bbld: &mut FunBuilder, kind: lir::TypeId, val: Value) -> Value {
		bbld
			.emit(lir::Expr::IntCast {
				kind,
				val,
				signed: false,
			})
			.unwrap()
			.into()
	}

	fn int_cmp(
		bbld: &mut FunBuilder,
		op: lir::IntConditionOp,
		kind: lir::TypeId,
		lhs: Value,
		rhs: Value,
	) -> Value {
		bbld
			.emit(lir::Expr::IntCondition {
				op,
				flg2: lir::IntConditionFlg2::Unsigned,
				kind,
				lhs,
				rhs,
			})
			.unwrap()
			.into()
	}
}
