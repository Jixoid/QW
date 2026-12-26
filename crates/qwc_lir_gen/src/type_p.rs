// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{
	Message,
	Status::{self, Success},
	Summary,
	msg::{THE_ADDRESS_SPACE_MUST_BE_SPECIFIED, THERE_ARE_NO_ADDRESS_SPACES_IN_THIS_DIALECT},
	ret_err,
};
use qwc_hir as hir;
use qwc_lir::{self as lir, PushOkApi};
use qwc_mir::{self as mir, Len, Role, TypeKind};
use qwc_target::DialectOption;

use crate::{Ctx, Layouter};


pub struct TypeLow;

impl TypeLow {
	pub fn low(ctx: &mut Ctx, sum: &mut Summary, id: hir::TypeId) -> Status<lir::TypeId> {
		let id = ctx.conv.ty(id);
		Self::of(ctx, sum, id)
	}

	pub fn of(ctx: &mut Ctx, sum: &mut Summary, id: mir::TypeId) -> Status<lir::TypeId> {
		if let Some(&id) = ctx.cmap.cache_type.get(&id) {
			return Success(id);
		}
		ctx.cmap.lowering_types.insert(id);
		let ty = Self::of_uncached(ctx, sum, id);
		ctx.cmap.lowering_types.remove(&id);
		let ty = ty?;
		ctx.cmap.cache_type.insert(id, ty);
		if let Some(name) = ctx.conv.types.get(id).name {
			ctx.cre.name_type(ty, name);
		}
		Success(ty)
	}

	fn of_uncached(ctx: &mut Ctx, sum: &mut Summary, id: mir::TypeId) -> Status<lir::TypeId> {
		let ty = match ctx.conv.types.kind(id).clone() {
			TypeKind::Unit | TypeKind::Never => ctx.tin.ty_unit(),
			TypeKind::Bool => ctx.tin.ty_bool(),
			TypeKind::Char => ctx.tin.ty_u32(),
			TypeKind::Int { bits, signed } => ctx.tin.ty_int(ctx.cre, bits, signed),
			TypeKind::Size { signed: true } => ctx.tin.ty_arch_int(),
			TypeKind::Size { signed: false } => ctx.tin.ty_arch_uint(),
			TypeKind::Float(bits) => match bits {
				16 => ctx.tin.ty_f16(),
				32 => ctx.tin.ty_f32(),
				64 => ctx.tin.ty_f64(),
				128 => ctx.tin.ty_f128(),
				_ => unreachable!(),
			},

			TypeKind::Ref { to, space, .. } | TypeKind::Ptr { to, space, .. } => {
				Self::pointer(ctx, sum, to, space)?
			}

			TypeKind::Struct(it) => match it.role {
				role if role.is_resource() => Self::resource(ctx, sum, role)?,
				Role::SimdMask(of) => {
					let of = Self::of(ctx, sum, of)?;
					let lir::TypeKind::Vector(_, count) = ctx.cre.get(of).kind else {
						unreachable!("type::SimdMask expects vector type argument")
					};
					let bool_ty = ctx.tin.ty_bool();
					ctx.tin.ty_of(ctx.cre, sum, lir::TypeKind::Vector(bool_ty, count))?
				}
				Role::Vector(len) => {
					let elem = Self::of(ctx, sum, it.fields[0])?;
					ctx.tin.ty_of(ctx.cre, sum, lir::TypeKind::Vector(elem, len))?
				}
				Role::Matrix(cols) => {
					let col = Self::of(ctx, sum, it.fields[0])?;
					ctx.tin.ty_of(ctx.cre, sum, lir::TypeKind::Matrix { col, cols })?
				}
				_ => Self::structure(ctx, sum, &it.fields, it.repr)?,
			},
			TypeKind::Tuple(parts) => Self::structure(ctx, sum, &parts, mir::Repr::default())?,
			TypeKind::Trait { slots } => Self::vmt(ctx, sum, slots)?,
			TypeKind::Dyn(of) => Self::of(ctx, sum, of)?,
			TypeKind::Enum { repr, .. } | TypeKind::Flags { repr } => Self::of(ctx, sum, repr)?,
			TypeKind::Variant(cases) => crate::niche::low_variant_type(ctx, sum, id, &cases)?,

			TypeKind::Array(elem, Len::Known(count)) => {
				let elem = Self::of(ctx, sum, elem)?;
				ctx.tin.ty_of(ctx.cre, sum, lir::TypeKind::Array(elem, count))?
			}
			TypeKind::Vector(elem, Len::Known(count)) => {
				let elem = Self::of(ctx, sum, elem)?;
				ctx.tin.ty_of(ctx.cre, sum, lir::TypeKind::Vector(elem, count as u32))?
			}
			TypeKind::Scalable(elem) => {
				let elem = Self::of(ctx, sum, elem)?;
				let elem_bits = match ctx.cre.get(elem).kind {
					lir::TypeKind::Int(bits, _) => bits.get(),
					lir::TypeKind::Float(lir::FloatKind::F16 | lir::FloatKind::BF16) => 16,
					lir::TypeKind::Float(lir::FloatKind::F64) => 64,
					lir::TypeKind::Float(lir::FloatKind::F128) => 128,
					// Standalone `[bool *]` defaults to 32-bit lane granularity (4 lanes on 128-bit).
					_ => 32,
				};
				let count = (ctx.simd_bits / elem_bits).max(1);
				ctx.tin.ty_of(ctx.cre, sum, lir::TypeKind::Vector(elem, count))?
			}

			TypeKind::Fun { .. } => ctx.tin.ty_ptr(ctx.cre, sum, 0)?,

			kind @ (TypeKind::Error
			| TypeKind::Param { .. }
			| TypeKind::Str
			| TypeKind::Slice(_)
			| TypeKind::Array(_, Len::Open(_))
			| TypeKind::Vector(_, Len::Open(_))) => panic!("{kind:?} has no form in LIR"),
		};
		Success(ty)
	}

	fn pointer(
		ctx: &mut Ctx,
		sum: &mut Summary,
		to: mir::TypeId,
		space: Option<u16>,
	) -> Status<lir::TypeId> {
		let specified = ctx
			.dialect
			.contains(DialectOption::SPECIFIED_ADDRESS_SPACES);
		let space = match (specified, space) {
			(true, None) => ret_err!(
				sum,
				Message::error_nopos(THE_ADDRESS_SPACE_MUST_BE_SPECIFIED)
			),
			(false, Some(..)) => ret_err!(
				sum,
				Message::error_nopos(THERE_ARE_NO_ADDRESS_SPACES_IN_THIS_DIALECT)
			),
			(true, Some(space)) => space,
			(false, None) => 0,
		};

		match *ctx.conv.types.kind(to) {
			// No fat pointers: a slice is a pointer to a runtime array, its length kept by the buffer
			TypeKind::Slice(elem) if specified => {
				let elem = Self::of(ctx, sum, elem)?;
				let arr = ctx.tin.ty_runtime_array(ctx.cre, elem);
				ctx.tin.ty_ptr_to(ctx.cre, sum, space, Some(arr))
			}
			TypeKind::Str | TypeKind::Slice(_) => ctx.tin.ty_fatptrint(ctx.cre, sum, space),
			TypeKind::Dyn(_) => ctx.tin.ty_fatptr(ctx.cre, sum, space),

			_ if specified && !ctx.cmap.lowering_types.contains(&to) => {
				let to = Self::of(ctx, sum, to)?;
				ctx.tin.ty_ptr_to(ctx.cre, sum, space, Some(to))
			}
			_ => ctx.tin.ty_ptr(ctx.cre, sum, space),
		}
	}

	/// A texture, sampler or storage image.
	fn resource(ctx: &mut Ctx, sum: &mut Summary, role: Role) -> Status<lir::TypeId> {
		use mir::{TexelFormat as F, TextureDim};

		let dim = |dim| match dim {
			TextureDim::D2 => lir::ImageDim::D2,
			TextureDim::D3 => lir::ImageDim::D3,
			TextureDim::Cube => lir::ImageDim::Cube,
		};
		let f32 = ctx.tin.ty_f32();
		let kind = match role {
			Role::Texture(of) => lir::TypeKind::Image(lir::ImageDesc {
				dim: dim(of),
				texel: f32,
				format: None,
			}),
			Role::StorageTexture(of, format) => {
				let (format, texel) = match format {
					F::Rgba8 => (lir::ImageFormat::Rgba8, f32),
					F::Rgba8Snorm => (lir::ImageFormat::Rgba8Snorm, f32),
					F::Rgba16f => (lir::ImageFormat::Rgba16f, f32),
					F::Rgba32f => (lir::ImageFormat::Rgba32f, f32),
					F::R32f => (lir::ImageFormat::R32f, f32),
					F::R32ui => (lir::ImageFormat::R32ui, ctx.tin.ty_u32()),
					F::R32i => (lir::ImageFormat::R32i, ctx.tin.ty_i32()),
				};
				lir::TypeKind::Image(lir::ImageDesc {
					dim: dim(of),
					texel,
					format: Some(format),
				})
			}
			_ => lir::TypeKind::Sampler,
		};
		ctx.tin.ty_of(ctx.cre, sum, kind)
	}

	fn structure(
		ctx: &mut Ctx,
		sum: &mut Summary,
		fields: &[mir::TypeId],
		repr: mir::Repr,
	) -> Status<lir::TypeId> {
		let mut parts = Vec::with_capacity(fields.len());
		for &field in fields {
			parts.push(Self::of(ctx, sum, field)?);
		}
		let rng = ctx.cre.extra(&parts);
		let rule = lir::StructRule {
			rule: match repr.layout {
				mir::LayoutRule::Natural => lir::LayoutRule::Natural,
				mir::LayoutRule::Scalar => lir::LayoutRule::Scalar,
				mir::LayoutRule::Std430 => lir::LayoutRule::Std430,
				mir::LayoutRule::Std140 => lir::LayoutRule::Std140,
			},
			row_major: repr.row_major,
		};
		lir::Type {
			kind: lir::TypeKind::Struct(rng, rule),
			layout: Layouter::layout_struct(sum, rng, ctx.tin.layinfo, ctx.cre, repr.c)?,
		}
		.push_ok(ctx.cre)
	}

	/// The method table of a trait: the size and alignment of the value, its drop, its methods.
	fn vmt(ctx: &mut Ctx, sum: &mut Summary, slots: u32) -> Status<lir::TypeId> {
		let int = ctx.tin.ty_arch_int();
		let ptr = ctx.tin.ty_ptr(ctx.cre, sum, 0)?;
		let mut fields = vec![int, int, ptr];
		fields.extend((0..slots).map(|_| ptr));
		let rng = ctx.cre.extra(&fields);
		lir::Type {
			kind: lir::TypeKind::Struct(rng, lir::StructRule::NATURAL),
			layout: Layouter::layout_struct(sum, rng, ctx.tin.layinfo, ctx.cre, false)?,
		}
		.push_ok(ctx.cre)
	}

	/// The type of a function itself; a value of the type `id` is a pointer to one.
	pub fn low_sign(ctx: &mut Ctx, sum: &mut Summary, id: hir::TypeId) -> Status<lir::TypeId> {
		let id = ctx.conv.ty(id);
		Self::sign(ctx, sum, id)
	}

	pub fn sign(ctx: &mut Ctx, sum: &mut Summary, id: mir::TypeId) -> Status<lir::TypeId> {
		let TypeKind::Fun { args, ret } = ctx.conv.types.kind(id).clone() else {
			unreachable!()
		};
		let mut parts = Vec::with_capacity(args.len());
		for &arg in &args {
			parts.push(Self::of(ctx, sum, arg)?);
		}
		let ret = Self::of(ctx, sum, ret)?;
		ctx.tin.ty_fun(ctx.cre, sum, &parts, ret)
	}
}
