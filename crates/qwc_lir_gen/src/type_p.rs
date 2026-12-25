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
	Message,
	Status::{self, Success},
	StatusApi, Summary,
	msg::{THE_ADDRESS_SPACE_MUST_BE_SPECIFIED, THERE_ARE_NO_ADDRESS_SPACES_IN_THIS_DIALECT},
	ret_err,
};
use qwc_hir as hir;
use qwc_lir::{self as mir, PushOkApi};
use qwc_target::DialectOption;

use crate::{Ctx, Layouter};


pub struct TypeLow;

impl TypeLow {
	pub fn low(ctx: &mut Ctx, sum: &mut Summary, id: hir::TypeId) -> Status<mir::TypeId> {
		if let Some(&id) = ctx.cmap.cache_type.get(&id) {
			return Success(id);
		}

		let kind = ctx.get(id).kind;

		ctx.cmap.lowering_types.insert(id);
		let ty = Self::low_uncached(ctx, sum, id, kind);
		ctx.cmap.lowering_types.remove(&id);
		let ty = ty?;

		ctx.cmap.cache_type.insert(id, ty);

		Success(ty)
	}

	fn low_uncached(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: hir::TypeId,
		kind: hir::TypeKind,
	) -> Status<mir::TypeId> {
		use hir::TypeKind::*;
		let ty = match kind {
			// Primitive
			Unit | Never => ctx.tin.ty_unit(),

			Int(len, signed) => ctx.tin.ty_int(ctx.cre, len, signed),
			ArchInt(signed) => {
				if signed {
					ctx.tin.ty_arch_int()
				} else {
					ctx.tin.ty_arch_uint()
				}
			}
			Float(len) => Self::low_float(ctx, sum, len)?,
			Bool => ctx.tin.ty_bool(),
			Char => ctx.tin.ty_u32(),

			Ref {
				kind, addrspace, ..
			} => Self::low_ref(ctx, sum, kind, addrspace)?,
			Ptr {
				kind, addrspace, ..
			} => Self::low_ptr(ctx, sum, kind, addrspace)?,

			// Combinated
			Struct(rng) => Self::low_struct(ctx, sum, id, rng, id.cid())?,
			ItemStruct { fields: rng, .. } => match ctx.lang_type_of(id) {
				Some(key) if key.is_resource() => Self::low_resource(ctx, sum, key, id)?,
				Some(hir::LangKey::TypeSimdMask) => Self::low_simd_mask(ctx, sum, id)?,
				Some(key) if key.vec_len().is_some() || key.mat_len().is_some() => {
					match Self::low_vec_mat(ctx, sum, key, rng, id.cid())? {
						Some(ty) => ty,
						None => Self::low_struct(ctx, sum, id, rng, id.cid())?,
					}
				}
				_ => Self::low_struct(ctx, sum, id, rng, id.cid())?,
			},
			Tuple(rng) => Self::low_tuple(ctx, sum, rng, id.cid())?,
			ItemTuple { fields: rng, .. } => Self::low_tuple(ctx, sum, rng, id.cid())?,

			ItemTrait { .. } => Self::low_iface(ctx, sum, id)?,
			DynTrait(trait_ty, _) => Self::low_iface(ctx, sum, trait_ty)?,

			TraitFrom { hidden, .. } => Self::low_trait_from(ctx, sum, hidden)?,

			ItemEnum { repr, .. } | ItemFlag { repr, .. } => Self::low(ctx, sum, repr)?,

			ItemVariant { .. } => crate::niche::low_variant_type(ctx, sum, id)?,

			// Sequential
			Array(kind, ext) => Self::low_array(ctx, sum, kind, ext)?,
			Vector(kind, ext) => Self::low_vector(ctx, sum, kind, ext)?,
			VScale(kind) => Self::low_vscale(ctx, sum, kind)?,

			// Callable
			Fun { .. } => ctx.tin.ty_ptr(ctx.cre, sum, 0)?,

			// Logic Error
			AssociatedType { .. } | GenericType { .. } => {
				panic!("this type must not have infiltrated this layer!")
			}

			kind => todo!("{kind:#?}"),
		};

		Success(ty)
	}


	fn low_float(ctx: &mut Ctx, _sum: &mut Summary, len: u16) -> Status<mir::TypeId> {
		let it = match len {
			16 => ctx.tin.ty_f16(),
			32 => ctx.tin.ty_f32(),
			64 => ctx.tin.ty_f64(),
			128 => ctx.tin.ty_f128(),
			_ => unreachable!(),
		};

		Success(it)
	}


	fn low_ref(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: hir::TypeId,
		addrspace: Option<hir::ExprId>,
	) -> Status<mir::TypeId> {
		Self::low_pointer(ctx, sum, id, addrspace)
	}

	fn low_ptr(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: hir::TypeId,
		addrspace: Option<hir::ExprId>,
	) -> Status<mir::TypeId> {
		Self::low_pointer(ctx, sum, id, addrspace)
	}

	fn low_pointer(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: hir::TypeId,
		addrspace: Option<hir::ExprId>,
	) -> Status<mir::TypeId> {
		let addr = addrspace
			.map(|id| Evaluator::new(ctx.src, ctx.deps).eval(sum, id))
			.transpose()?
			.map(|cs| cs.get_u16(sum))
			.transpose()?;

		let specified = ctx
			.dialect
			.contains(DialectOption::SPECIFIED_ADDRESS_SPACES);

		let addr = match (specified, addr) {
			(true, None) => ret_err!(
				sum,
				Message::error_nopos(THE_ADDRESS_SPACE_MUST_BE_SPECIFIED)
			),
			(false, Some(..)) => ret_err!(
				sum,
				Message::error_nopos(THERE_ARE_NO_ADDRESS_SPACES_IN_THIS_DIALECT)
			),

			(true, Some(v)) => v,
			(false, None) => 0,
		};


		use hir::TypeKind::*;
		let it = match ctx.get(id).kind {
			// No fat pointers: a slice is a pointer to a runtime array, its length kept by the buffer
			Slice(elem) if specified => {
				let elem = Self::low(ctx, sum, elem)?;
				let arr = ctx.tin.ty_runtime_array(ctx.cre, elem);
				ctx.tin.ty_ptr_to(ctx.cre, sum, addr, Some(arr))?
			}
			Str | Slice(..) => ctx.tin.ty_fatptrint(ctx.cre, sum, addr)?,

			DynTrait(..) => ctx.tin.ty_fatptr(ctx.cre, sum, addr)?,

			_ if specified && !ctx.cmap.lowering_types.contains(&id) => {
				let pointee = Self::low(ctx, sum, id)?;
				ctx.tin.ty_ptr_to(ctx.cre, sum, addr, Some(pointee))?
			}

			_ => ctx.tin.ty_ptr(ctx.cre, sum, addr)?,
		};

		Success(it)
	}


	fn low_array(
		ctx: &mut Ctx,
		sum: &mut Summary,
		kind: hir::TypeId,
		ext: hir::ExprId,
	) -> Status<mir::TypeId> {
		let elem_ty = Self::low(ctx, sum, kind)?;

		let count = Evaluator::new(ctx.src, ctx.deps)
			.eval(sum, ext)?
			.get_u64(sum)?;

		let kind = mir::TypeKind::Array(elem_ty, count);
		mir::Type {
			kind,
			layout: Layouter::layout(sum, &kind, ctx.tin.layinfo, ctx.cre)?,
		}
		.push_ok(ctx.cre)
	}


	fn low_vector(
		ctx: &mut Ctx,
		sum: &mut Summary,
		kind: hir::TypeId,
		ext: hir::ExprId,
	) -> Status<mir::TypeId> {
		let elem_ty = Self::low(ctx, sum, kind)?;
		let count = Evaluator::new(ctx.src, ctx.deps)
			.eval(sum, ext)?
			.get_u64(sum)? as u32;

		let kind = mir::TypeKind::Vector(elem_ty, count);
		mir::Type {
			kind,
			layout: Layouter::layout(sum, &kind, ctx.tin.layinfo, ctx.cre)?,
		}
		.push_ok(ctx.cre)
	}

	fn low_vscale(ctx: &mut Ctx, sum: &mut Summary, kind: hir::TypeId) -> Status<mir::TypeId> {
		let elem_ty = Self::low(ctx, sum, kind)?;
		let elem_bits = match ctx.cre.get(elem_ty).kind {
			mir::TypeKind::Int(b, _) => b.get(),
			mir::TypeKind::Float(mir::FloatKind::F16 | mir::FloatKind::BF16) => 16,
			mir::TypeKind::Float(mir::FloatKind::F32) => 32,
			mir::TypeKind::Float(mir::FloatKind::F64) => 64,
			mir::TypeKind::Float(mir::FloatKind::F128) => 128,
			// Standalone `[bool *]` defaults to 32-bit lane granularity (4 lanes on 128-bit).
			mir::TypeKind::Bool => 32,
			_ => 32,
		};
		let count = (ctx.simd_bits / elem_bits).max(1);
		let kind = mir::TypeKind::Vector(elem_ty, count);
		mir::Type {
			kind,
			layout: Layouter::layout(sum, &kind, ctx.tin.layinfo, ctx.cre)?,
		}
		.push_ok(ctx.cre)
	}

	fn low_simd_mask(ctx: &mut Ctx, sum: &mut Summary, id: hir::TypeId) -> Status<mir::TypeId> {
		let v = ctx
			.lang_type_arg(id)
			.expect("type::SimdMask expects type argument V");
		let v_ty = Self::low(ctx, sum, v)?;
		let count = match ctx.cre.get(v_ty).kind {
			mir::TypeKind::Vector(_, count) => count,
			other => unreachable!("type::SimdMask expects vector type argument, got {other:?}"),
		};
		let bool_ty = ctx.tin.ty_bool();
		let kind = mir::TypeKind::Vector(bool_ty, count);
		mir::Type {
			kind,
			layout: Layouter::layout(sum, &kind, ctx.tin.layinfo, ctx.cre)?,
		}
		.push_ok(ctx.cre)
	}


	/// `type::vecN` and `type::matN`: N fields of one scalar, or of one `type::vecN`. `None` for
	/// other fields; HIR rejects those where the instance is written.
	fn low_vec_mat(
		ctx: &mut Ctx,
		sum: &mut Summary,
		key: hir::LangKey,
		rng: hir::ThingRng,
		cid: hir::CID,
	) -> Status<Option<mir::TypeId>> {
		let first = ctx.get_krate(cid).extra_get(rng).next().unwrap();
		let hir::Thing::NamedType(_, field) = *ctx.get(first) else {
			unreachable!()
		};
		let field = Self::low(ctx, sum, field)?;
		let kind = match (key.vec_len(), key.mat_len(), ctx.cre.get(field).kind) {
			(Some(len), _, mir::TypeKind::Int(..) | mir::TypeKind::Float(_) | mir::TypeKind::Bool) => {
				mir::TypeKind::Vector(field, len)
			}
			(_, Some(cols), mir::TypeKind::Vector(..)) => mir::TypeKind::Matrix { col: field, cols },
			_ => return Success(None),
		};
		let ty = mir::Type {
			kind,
			layout: Layouter::layout(sum, &kind, ctx.tin.layinfo, ctx.cre)?,
		}
		.push(ctx.cre);
		Success(Some(ty))
	}


	/// A texture, sampler or storage image; a storage image's texel format is its type argument.
	fn low_resource(
		ctx: &mut Ctx,
		sum: &mut Summary,
		key: hir::LangKey,
		id: hir::TypeId,
	) -> Status<mir::TypeId> {
		use hir::LangKey::*;
		use mir::{ImageDim, ImageFormat};

		let f32 = ctx.tin.ty_f32();
		let image = |dim, texel, format| mir::TypeKind::Image(mir::ImageDesc { dim, texel, format });
		let kind = match key {
			TypeTexture2D => image(ImageDim::D2, f32, None),
			TypeTexture3D => image(ImageDim::D3, f32, None),
			TypeTextureCube => image(ImageDim::Cube, f32, None),
			TypeSampler => mir::TypeKind::Sampler,
			TypeRWTexture2D | TypeRWTexture3D => {
				let arg = ctx
					.get(id)
					.kind
					.path()
					.and_then(|path| match *ctx.get(path) {
						hir::DefPath::Spec { args, .. } => ctx.get_krate(args.cid()).extra_any_get(args).next(),
						_ => None,
					});
				let format = arg.and_then(|arg| ctx.lang_type_of(hir::TypeId::from_any(arg)));
				let (format, texel) = match format {
					Some(TypeFormatRgba8) => (ImageFormat::Rgba8, f32),
					Some(TypeFormatRgba8Snorm) => (ImageFormat::Rgba8Snorm, f32),
					Some(TypeFormatRgba16f) => (ImageFormat::Rgba16f, f32),
					Some(TypeFormatRgba32f) => (ImageFormat::Rgba32f, f32),
					Some(TypeFormatR32f) => (ImageFormat::R32f, f32),
					Some(TypeFormatR32ui) => (ImageFormat::R32ui, ctx.tin.ty_u32()),
					Some(TypeFormatR32i) => (ImageFormat::R32i, ctx.tin.ty_i32()),
					_ => unreachable!("HIR checks the format of a storage image"),
				};
				let dim = if matches!(key, TypeRWTexture3D) {
					ImageDim::D3
				} else {
					ImageDim::D2
				};
				image(dim, texel, Some(format))
			}
			_ => unreachable!(),
		};
		let layout = Layouter::layout(sum, &kind, ctx.tin.layinfo, ctx.cre)?;
		Success(mir::Type { kind, layout }.push(ctx.cre))
	}

	fn low_struct(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: hir::TypeId,
		rng: hir::ThingRng,
		cid: hir::CID,
	) -> Status<mir::TypeId> {
		let kinds: Vec<hir::TypeId> = {
			let krate = ctx.get_krate(cid);
			krate
				.extra_get(rng)
				.map(|id| {
					let hir::Thing::NamedType(_, kind) = *krate.get(id) else {
						unreachable!()
					};
					kind
				})
				.collect()
		};

		let is_c = ctx.get(id).attr.contains(hir::TypeAttr::C);

		let mut sub = Vec::with_capacity(kinds.len());
		for kind in kinds {
			sub.push(TypeLow::low(ctx, sum, kind)?);
		}
		let rng = ctx.cre.extra(&sub);


		// Post
		let kind = mir::TypeKind::Struct(rng, Self::struct_rule(ctx.get(id).attr));

		mir::Type {
			kind,
			layout: Layouter::layout_struct(sum, rng, ctx.tin.layinfo, ctx.cre, is_c)?,
		}
		.push_ok(ctx.cre)
	}

	fn struct_rule(attr: hir::TypeAttr) -> mir::StructRule {
		let rule = if attr.contains(hir::TypeAttr::LayoutScalar) {
			mir::LayoutRule::Scalar
		} else if attr.contains(hir::TypeAttr::LayoutStd430) {
			mir::LayoutRule::Std430
		} else if attr.contains(hir::TypeAttr::LayoutStd140) {
			mir::LayoutRule::Std140
		} else {
			mir::LayoutRule::Natural
		};
		mir::StructRule {
			rule,
			row_major: attr.contains(hir::TypeAttr::RowMajor),
		}
	}

	fn low_tuple(
		ctx: &mut Ctx,
		sum: &mut Summary,
		rng: hir::TypeRng,
		cid: hir::CID,
	) -> Status<mir::TypeId> {
		let kinds: Vec<hir::TypeId> = {
			let krate = ctx.get_krate(cid);
			krate.extra_get(rng).collect()
		};

		let mut sub = Vec::with_capacity(kinds.len());
		for kind in kinds {
			sub.push(TypeLow::low(ctx, sum, kind)?);
		}
		let rng = ctx.cre.extra(&sub);

		// Post
		let kind = mir::TypeKind::Struct(rng, mir::StructRule::NATURAL);

		mir::Type {
			kind,
			layout: Layouter::layout(sum, &kind, ctx.tin.layinfo, ctx.cre)?,
		}
		.push_ok(ctx.cre)
	}

	fn low_iface(ctx: &mut Ctx, sum: &mut Summary, trait_ty: hir::TypeId) -> Status<mir::TypeId> {
		let arch_int_ty = ctx.tin.ty_arch_int();
		let ptr_ty = ctx.tin.ty_ptr(ctx.cre, sum, 0)?;
		let count = hir::DynMethod::all(&|cid| ctx.get_krate(cid), trait_ty).len();
		let mut fields = Vec::with_capacity(3 + count);
		fields.push(arch_int_ty);
		fields.push(arch_int_ty);
		fields.push(ptr_ty);
		for _ in 0..count {
			fields.push(ptr_ty);
		}
		let mir_rng = ctx.cre.extra(&fields);
		let layout = Layouter::layout_struct(sum, mir_rng, ctx.tin.layinfo, ctx.cre, false)?;
		mir::Type {
			kind: mir::TypeKind::Struct(mir_rng, mir::StructRule::NATURAL),
			layout,
		}
		.push_ok(ctx.cre)
	}

	fn low_trait_from(ctx: &mut Ctx, sum: &mut Summary, hidden: hir::TypeId) -> Status<mir::TypeId> {
		TypeLow::low(ctx, sum, hidden)
	}

	/// The type of a function itself; a value of the type `id` is a pointer to one.
	pub fn low_sign(ctx: &mut Ctx, sum: &mut Summary, id: hir::TypeId) -> Status<mir::TypeId> {
		let hir::TypeKind::Fun {
			self_kind,
			args,
			ret,
			..
		} = ctx.get(id).kind
		else {
			unreachable!()
		};
		let kinds: Vec<hir::TypeId> = {
			let krate = ctx.get_krate(id.cid());
			krate
				.extra_get(args)
				.map(|id| {
					let hir::Thing::NamedType(_, kind) = *krate.get(id) else {
						unreachable!()
					};
					kind
				})
				.collect()
		};

		let mut ctn = Vec::with_capacity(kinds.len() + (self_kind.is_some() as usize));
		if let Some(self_kind) = self_kind {
			ctn.push(Self::low(ctx, sum, self_kind)?);
		}
		for kind in kinds {
			ctn.push(Self::low(ctx, sum, kind)?);
		}
		let args = ctx.cre.extra(&ctn);

		let ret = Self::low(ctx, sum, ret)?;

		// Post
		let kind = mir::TypeKind::Fun { args, ret };

		mir::Type {
			kind,
			layout: Layouter::layout(sum, &kind, ctx.tin.layinfo, ctx.cre)?,
		}
		.push_ok(ctx.cre)
	}
}
