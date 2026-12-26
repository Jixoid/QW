// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use inkwell::{
	targets::TargetData,
	AddressSpace,
	types::{AnyTypeEnum, BasicMetadataTypeEnum, BasicType, BasicTypeEnum},
};

use qwc_lir::{FloatKind, Type, TypeId, TypeKind};

use crate::cgen::{CtxI, CtxM};


pub fn any_type_to_basic<'ctx>(any_ty: AnyTypeEnum<'ctx>) -> BasicTypeEnum<'ctx> {
	match any_ty {
		AnyTypeEnum::IntType(t) => t.into(),
		AnyTypeEnum::FloatType(t) => t.into(),
		AnyTypeEnum::PointerType(t) => t.into(),
		AnyTypeEnum::StructType(t) => t.into(),
		AnyTypeEnum::ArrayType(t) => t.into(),
		AnyTypeEnum::VectorType(t) => t.into(),
		_ => panic!("Expected basic type, found {:?}", any_ty),
	}
}


pub struct TypeLow;

impl TypeLow {
	pub fn low<'ctx>(ictx: &CtxI<'ctx, '_>, it: &Type) -> AnyTypeEnum<'ctx> {
		match it.kind {
			TypeKind::Unit => ictx.ctx.struct_type(&[], false).into(),

			TypeKind::Bool => ictx.ctx.bool_type().into(),

			TypeKind::Int(len, ..) => ictx.ctx.custom_width_int_type(len).unwrap().into(),

			TypeKind::Float(fk) => match fk {
				FloatKind::BF16 => ictx.ctx.bf16_type().into(),
				FloatKind::F16 => ictx.ctx.f16_type().into(),
				FloatKind::F32 => ictx.ctx.f32_type().into(),
				FloatKind::F64 => ictx.ctx.f64_type().into(),
				FloatKind::F128 => ictx.ctx.f128_type().into(),
			},

			TypeKind::Ptr {
				space: addrspace, ..
			} => ictx.ctx.ptr_type(AddressSpace::from(addrspace)).into(),

			TypeKind::Array(elem, count) => {
				let elem_ty = Self::low_part(ictx, elem);
				elem_ty.array_type(u32::try_from(count).unwrap()).into()
			}

			TypeKind::Vector(elem, count) => {
				match any_type_to_basic(Self::low(ictx, ictx.cre.get(elem))) {
					BasicTypeEnum::FloatType(t) => t.vec_type(count).into(),
					BasicTypeEnum::IntType(t) => t.vec_type(count).into(),
					BasicTypeEnum::PointerType(t) => t.vec_type(count).into(),
					other => panic!("invalid vector element {other:?}"),
				}
			}

			TypeKind::Matrix { col, cols } => {
				let col_ty = any_type_to_basic(Self::low(ictx, ictx.cre.get(col)));
				col_ty.array_type(cols).into()
			}

			TypeKind::Slice(..) => {
				let ptr_ty = ictx.ctx.ptr_type(AddressSpace::from(0)).into();
				let len_ty = ictx.ctx.i64_type().into();
				ictx.ctx.struct_type(&[ptr_ty, len_ty], false).into()
			}

			TypeKind::RuntimeArray(..) | TypeKind::Image(..) | TypeKind::Sampler => {
				unreachable!("made in GPU dialects only")
			}

			TypeKind::Struct(rng, _) => {
				let mut types: Vec<BasicTypeEnum> = Vec::new();
				for id in ictx.cre.extra_get(rng) {
					types.push(Self::low_part(ictx, id));
				}

				ictx.ctx.struct_type(&types, false).into()
			}

			TypeKind::Fun { args, ret } => {
				let mut param: Vec<BasicMetadataTypeEnum> = Vec::new();
				for id in ictx.cre.extra_get(args) {
					let param_ty = any_type_to_basic(Self::low(ictx, ictx.cre.get(id)));
					param.push(param_ty.into());
				}

				let ret_ty: &Type = ictx.cre.get(ret);
				let fn_ty = match ret_ty.kind {
					TypeKind::Unit => ictx.ctx.void_type().fn_type(&param, false),
					_ => any_type_to_basic(Self::low(ictx, ret_ty)).fn_type(&param, false),
				};

				fn_ty.into()
			}
		}
	}

	/// `id` in memory and inside a struct or array. A `bool` there is a whole byte, since the byte may
	/// hold a niche that has to survive when the outer value is copied; so is each of a vector.
	pub fn low_part<'ctx>(ictx: &CtxI<'ctx, '_>, id: TypeId) -> BasicTypeEnum<'ctx> {
		let it = ictx.cre.get(id);
		match it.kind {
			TypeKind::Bool => ictx.ctx.i8_type().into(),
			TypeKind::Vector(_, count) if Self::is_bools(ictx, id) => {
				ictx.ctx.i8_type().vec_type(count).into()
			}
			_ => any_type_to_basic(Self::low(ictx, it)),
		}
	}

	/// Whether `id` is a vector of `bool`.
	pub fn is_bools(ictx: &CtxI<'_, '_>, id: TypeId) -> bool {
		match ictx.cre.get(id).kind {
			TypeKind::Vector(elem, _) => matches!(ictx.cre.get(elem).kind, TypeKind::Bool),
			_ => false,
		}
	}

	pub fn low_basic_cached<'ctx>(
		uctx: &mut CtxM<'ctx>,
		ictx: &CtxI<'ctx, '_>,
		id: TypeId,
	) -> BasicTypeEnum<'ctx> {
		if let Some(&cached) = uctx.type_cache.get(&id) {
			return cached;
		}

		let ty: &Type = ictx.cre.get(id);

		let basic_ty = any_type_to_basic(Self::low(ictx, ty));

		if let Some(data) = &ictx.data {
			Self::check(ictx, data, id, Self::low_part(ictx, id));
		}
		uctx.type_cache.insert(id, basic_ty);
		basic_ty
	}

	/// LLVM has to lay values out as LIR does.
	fn check<'ctx>(ictx: &CtxI<'ctx, '_>, data: &TargetData, id: TypeId, ty: BasicTypeEnum<'ctx>) {
		let layout = ictx.cre.get(id).layout;
		if let (Some(size), Some(align)) = (layout.aligned_size(), layout.align()) {
			let ours = (size, u64::from(align));
			let theirs = (data.get_abi_size(&ty), u64::from(data.get_abi_alignment(&ty)));
			debug_assert_eq!(ours, theirs, "size and alignment of {id:?}, for LLVM {ty}");
		}
	}
}
