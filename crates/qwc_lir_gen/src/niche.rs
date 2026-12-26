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
use qwc_lir::{self as lir, Layout, PushOkApi};
use qwc_mir::{self as mir, Len, Role, TypeKind};
use qwc_target::DialectOption;

use crate::{Ctx, Layouter, TypeLow};


/// A contiguous range of invalid (unused) unsigned bit patterns inside a type at `offset`.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Niche {
	pub offset: u64,
	/// The width of the integer that holds the patterns.
	pub bits: u16,
	pub start: u128,
	pub count: u128,
}

/// Memory representation strategy for a 2-variant type (`?T` or `<T ! E>`).
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum VariantEncoding {
	/// Neither variant is inhabited (e.g. `<! ! !>`): ZST.
	Uninhabited,

	/// Only one variant is inhabited (`0` = Some/Ok, `1` = None/Err).
	/// Representation is identical to that single variant (0-byte tag).
	Single { variant: u8 },

	/// Zero-overhead niche encoding: `data_variant` is stored directly in its own layout;
	/// the other one, which carries nothing, is the invalid bit pattern `niche.start` at
	/// `niche.offset`. A value it carried would have no address for a reference to it.
	Niche { data_variant: u8, niche: Niche },

	/// Explicit tag + payload (fallback when no niche fits).
	/// - Both ZST => `bool` (1 byte).
	/// - Otherwise => `{ tag, payload }`; see `make_tagged_struct`.
	Direct { tag_size: u8 },

	/// A variant of three or more cases: `{ tag, payload union }`, or the tag alone when no case
	/// carries data. The tag is the case index.
	Tagged { tag_size: u8 },
}


fn ptr_bits(ctx: &Ctx) -> u16 {
	let size = ctx.tin.layinfo.ptr.get(&0).and_then(|l| l.size());
	size.unwrap_or(8) as u16 * 8
}

/// The width of the integer `ty`.
fn int_bits(ctx: &Ctx, ty: mir::TypeId) -> Option<u16> {
	match *ctx.mir.types.kind(ty) {
		TypeKind::Int { bits, .. } => Some(bits),
		TypeKind::Size { .. } => ctx.tin.layinfo.nint,
		_ => None,
	}
}

/// The niche of a value of `bits` bits that is never zero.
fn zero_niche(bits: u16) -> Niche {
	Niche {
		offset: 0,
		bits,
		start: 0,
		count: 1,
	}
}

/// Computes the best available `Niche` inside `ty`, if any.
///
/// Note: flags intentionally have none.
pub fn niche_of(ctx: &mut Ctx, sum: &mut Summary, ty: mir::TypeId) -> Status<Option<Niche>> {
	if ctx.mir.types.is_uninhabited(ty) {
		return Success(None);
	}
	let kind = ctx.mir.types.kind(ty).clone();

	// In a shader only a whole integer has room.
	let in_shader = in_shader(ctx);
	if in_shader
		&& !matches!(
			kind,
			TypeKind::Bool
				| TypeKind::Char
				| TypeKind::Ref { .. }
				| TypeKind::Enum { .. }
				| TypeKind::Variant(_)
		) {
		return Success(None);
	}

	match kind {
		TypeKind::Bool => Success(Some(Niche {
			offset: 0,
			bits: 8,
			start: 2,
			count: 254,
		})),

		TypeKind::Char => Success(Some(Niche {
			offset: 0,
			bits: 32,
			start: 0x11_0000,
			count: (u32::MAX as u128) - 0x11_0000 + 1,
		})),

		TypeKind::Ref { .. } | TypeKind::Str | TypeKind::Fun { .. } => {
			Success(Some(zero_niche(ptr_bits(ctx))))
		}

		TypeKind::Enum { repr, values } => {
			let Some(bits) = int_bits(ctx, repr) else {
				return Success(None);
			};
			let max_val = if bits >= 128 {
				u128::MAX
			} else {
				(1u128 << bits) - 1
			};
			let mut used = values.iter().map(|val| val & max_val).collect();
			Success(
				find_largest_gap(&mut used, max_val).map(|(start, count)| Niche {
					offset: 0,
					bits,
					start,
					count,
				}),
			)
		}

		TypeKind::Struct(it) => match it.role {
			Role::NonZero(of) => Success(int_bits(ctx, of).map(zero_niche)),
			Role::NonNull => Success(Some(zero_niche(ptr_bits(ctx)))),
			_ => best_field_niche(ctx, sum, &it.fields),
		},
		TypeKind::Tuple(parts) => best_field_niche(ctx, sum, &parts),

		TypeKind::Array(elem, Len::Known(1..)) => niche_of(ctx, sum, elem),

		TypeKind::Variant(cases) => match cases[..] {
			[only] => niche_of(ctx, sum, only),
			[sub, err] => {
				let lir = TypeLow::of(ctx, sum, ty)?;
				if in_shader && matches!(ctx.cre.get(lir).kind, lir::TypeKind::Struct(..)) {
					return Success(None);
				}
				two_case_niche(ctx, sum, sub, err)
			}
			_ => Success(None),
		},

		// Raw pointers may be null; ints and floats use all bit patterns.
		_ => Success(None),
	}
}

fn two_case_niche(
	ctx: &mut Ctx,
	sum: &mut Summary,
	sub: mir::TypeId,
	err: mir::TypeId,
) -> Status<Option<Niche>> {
	let enc = encode_two_case(ctx, sum, sub, err)?;
	let single_niche = match enc {
		VariantEncoding::Single { variant: 0 } => niche_of(ctx, sum, sub)?,
		VariantEncoding::Single { variant: 1 } => niche_of(ctx, sum, err)?,
		_ => None,
	};
	Success(remaining_niche_after_encoding(enc, single_niche))
}

/// Lowers a variant: two cases are laid out like `<A ! B>`, more cases get a tag.
pub fn low_variant_type(
	ctx: &mut Ctx,
	sum: &mut Summary,
	id: mir::TypeId,
	payloads: &[mir::TypeId],
) -> Status<lir::TypeId> {
	let (enc, lir_ty) = match payloads[..] {
		[sub, err] => return low_two_case_type(ctx, sum, id, sub, err),
		[] => (VariantEncoding::Uninhabited, ctx.tin.ty_unit()),
		[only] if ctx.mir.types.is_uninhabited(only) => {
			(VariantEncoding::Uninhabited, ctx.tin.ty_unit())
		}
		[only] => (
			VariantEncoding::Single { variant: 0 },
			TypeLow::of(ctx, sum, only)?,
		),
		_ => {
			let (tag_size, tag_ty) = if in_shader(ctx) {
				(4, ctx.tin.ty_u32())
			} else if payloads.len() <= 256 {
				(1, ctx.tin.ty_u8())
			} else {
				(2, ctx.tin.ty_u16())
			};
			let mut cases = vec![];
			for &payload in payloads {
				let lir = TypeLow::of(ctx, sum, payload)?;
				if !ctx.cre.get(lir).layout.is_zst() {
					cases.push(lir);
				}
			}
			let lir_ty = match cases.is_empty() {
				true => tag_ty,
				false => make_tagged_struct(ctx, sum, tag_ty, &cases)?,
			};
			(VariantEncoding::Tagged { tag_size }, lir_ty)
		}
	};

	ctx.cmap.types.variants.insert(id, enc);
	Success(lir_ty)
}

fn remaining_niche_after_encoding(
	enc: VariantEncoding,
	single_niche: Option<Niche>,
) -> Option<Niche> {
	match enc {
		VariantEncoding::Uninhabited => None,
		VariantEncoding::Single { .. } => single_niche,
		VariantEncoding::Niche { niche, .. } => (niche.count > 1).then(|| Niche {
			start: niche.start + 1,
			count: niche.count - 1,
			..niche
		}),
		VariantEncoding::Direct { tag_size: 1 } => Some(Niche {
			offset: 0,
			bits: 8,
			start: 2,
			count: 254,
		}),
		VariantEncoding::Direct { .. } | VariantEncoding::Tagged { .. } => None,
	}
}

fn best_field_niche(
	ctx: &mut Ctx,
	sum: &mut Summary,
	field_tys: &[mir::TypeId],
) -> Status<Option<Niche>> {
	let mut off: u64 = 0;
	let mut best: Option<Niche> = None;

	for &fty in field_tys {
		let lir_ty = TypeLow::of(ctx, sum, fty)?;
		let lay = ctx.cre.get(lir_ty).layout;
		match lay {
			Layout::SST { .. } => {
				let field_off = lay.align_to(off).unwrap_or(off);
				if let Some(mut n) = niche_of(ctx, sum, fty)? {
					n.offset += field_off;
					let is_better = match best {
						None => true,
						Some(cur) => n.count > cur.count || (n.count == cur.count && n.bits < cur.bits),
					};
					if is_better {
						best = Some(n);
					}
				}
				off = field_off + lay.aligned_size().unwrap_or(0);
			}
			Layout::ZST => {}
			Layout::DST { .. } | Layout::DSAT => return Success(None),
		}
	}

	Success(best)
}

/// Computes the `VariantEncoding` for a variant of two cases carrying `sub` and `err`.
pub fn encode_two_case(
	ctx: &mut Ctx,
	sum: &mut Summary,
	sub: mir::TypeId,
	err: mir::TypeId,
) -> Status<VariantEncoding> {
	let sub_uninh = ctx.mir.types.is_uninhabited(sub);
	let err_uninh = ctx.mir.types.is_uninhabited(err);

	match (sub_uninh, err_uninh) {
		(true, true) => return Success(VariantEncoding::Uninhabited),
		(false, true) => return Success(VariantEncoding::Single { variant: 0 }),
		(true, false) => return Success(VariantEncoding::Single { variant: 1 }),
		(false, false) => {}
	}

	let sub_lir = TypeLow::of(ctx, sum, sub)?;
	let err_lir = TypeLow::of(ctx, sum, err)?;
	let sub_zst = ctx.cre.get(sub_lir).layout.is_zst();
	let err_zst = ctx.cre.get(err_lir).layout.is_zst();

	match (sub_zst, err_zst) {
		(true, true) => return Success(VariantEncoding::Direct { tag_size: 1 }),
		(false, true) => {
			if let Some(niche) = niche_of(ctx, sum, sub)? {
				return Success(VariantEncoding::Niche {
					data_variant: 0,
					niche,
				});
			}
			return Success(VariantEncoding::Direct { tag_size: 1 });
		}
		(true, false) => {
			if let Some(niche) = niche_of(ctx, sum, err)? {
				return Success(VariantEncoding::Niche {
					data_variant: 1,
					niche,
				});
			}
			return Success(VariantEncoding::Direct { tag_size: 1 });
		}
		(false, false) => {}
	}

	Success(VariantEncoding::Direct { tag_size: 1 })
}

/// Lowers a variant of two cases carrying `sub` and `err` into its bit-packed `lir::TypeId`.
pub fn low_two_case_type(
	ctx: &mut Ctx,
	sum: &mut Summary,
	id: mir::TypeId,
	sub: mir::TypeId,
	err: mir::TypeId,
) -> Status<lir::TypeId> {
	let enc = encode_two_case(ctx, sum, sub, err)?;
	ctx.cmap.types.variants.insert(id, enc);

	let lir_ty = match enc {
		VariantEncoding::Uninhabited => ctx.tin.ty_unit(),
		VariantEncoding::Single { variant: 0 } => TypeLow::of(ctx, sum, sub)?,
		VariantEncoding::Single { .. } => TypeLow::of(ctx, sum, err)?,
		VariantEncoding::Niche { data_variant, .. } => {
			let data = if data_variant == 0 { sub } else { err };
			let data_lir = TypeLow::of(ctx, sum, data)?;
			promote_bool_niche_carrier(ctx, data_lir)
		}
		VariantEncoding::Tagged { .. } => unreachable!(),
		VariantEncoding::Direct { .. } => {
			let sub_lir = TypeLow::of(ctx, sum, sub)?;
			let err_lir = TypeLow::of(ctx, sum, err)?;
			let sub_zst = ctx.cre.get(sub_lir).layout.is_zst();
			let err_zst = ctx.cre.get(err_lir).layout.is_zst();
			match (sub_zst, err_zst) {
				(true, true) => ctx.tin.ty_bool(),
				(false, true) => make_tagged_struct(ctx, sum, ctx.tin.ty_bool(), &[sub_lir])?,
				(true, false) => make_tagged_struct(ctx, sum, ctx.tin.ty_bool(), &[err_lir])?,
				(false, false) => {
					let tag = match in_shader(ctx) {
						true => ctx.tin.ty_u32(),
						false => ctx.tin.ty_u8(),
					};
					make_tagged_struct(ctx, sum, tag, &[sub_lir, err_lir])?
				}
			}
		}
	};

	Success(lir_ty)
}

/// `lir::TypeKind::Bool` lowers to `i1` in LLVM, which cannot hold niche values (`2..=255`).
/// Promote standalone `Bool` to `u8` (same 1-byte size and alignment) when used as a niche carrier.
fn promote_bool_niche_carrier(ctx: &Ctx, ty: lir::TypeId) -> lir::TypeId {
	if matches!(ctx.cre.get(ty).kind, lir::TypeKind::Bool) {
		ctx.tin.ty_u8()
	} else {
		ty
	}
}

/// A shader cannot read part of a value as another type.
fn in_shader(ctx: &Ctx) -> bool {
	(ctx.dialect).contains(DialectOption::SPECIFIED_ADDRESS_SPACES)
}

/// A tag and what the cases that carry something carry, which share their memory. In a shader each
/// type of theirs has a field of its own.
fn make_tagged_struct(
	ctx: &mut Ctx,
	sum: &mut Summary,
	tag_ty: lir::TypeId,
	cases: &[lir::TypeId],
) -> Status<lir::TypeId> {
	let mut fields = vec![tag_ty];
	if in_shader(ctx) {
		for case in cases {
			if !fields[1..].contains(case) {
				fields.push(*case);
			}
		}
	} else {
		let shared = (cases.iter().copied()).reduce(|a, b| make_union_payload(ctx, a, b));
		fields.extend(shared);
	}
	let rng = ctx.cre.extra(&fields);
	let layout = Layouter::layout_struct(sum, rng, ctx.tin.layinfo, ctx.cre, false)?;
	lir::Type {
		kind: lir::TypeKind::Struct(rng, lir::StructRule::NATURAL),
		layout,
	}
	.push_ok(ctx.cre)
}

fn make_union_payload(ctx: &mut Ctx, a: lir::TypeId, b: lir::TypeId) -> lir::TypeId {
	if a == b {
		return a;
	}

	let la = ctx.cre.get(a).layout;
	let lb = ctx.cre.get(b).layout;
	let max_align = la.align().unwrap_or(1).max(lb.align().unwrap_or(1));
	let raw_size = la
		.aligned_size()
		.unwrap_or(0)
		.max(lb.aligned_size().unwrap_or(0));
	let align_u64 = max_align as u64;
	let aligned_size = raw_size.div_ceil(align_u64) * align_u64;

	let (unit_ty, unit_size): (lir::TypeId, u64) = match max_align {
		16.. => (ctx.tin.ty_u128(), 16),
		8 => (ctx.tin.ty_u64(), 8),
		4 => (ctx.tin.ty_u32(), 4),
		2 => (ctx.tin.ty_u16(), 2),
		_ => (ctx.tin.ty_u8(), 1),
	};

	let count = (aligned_size / unit_size).max(1);
	if count == 1 {
		unit_ty
	} else {
		lir::Type {
			kind: lir::TypeKind::Array(unit_ty, count),
			layout: Layout::new_sst(count * unit_size, max_align),
		}
		.push(ctx.cre)
	}
}

fn find_largest_gap(used: &mut Vec<u128>, max_val: u128) -> Option<(u128, u128)> {
	if used.is_empty() {
		return None;
	}
	used.sort_unstable();
	used.dedup();

	let mut best: Option<(u128, u128)> = None;
	let mut consider = |start: u128, count: u128| {
		if count > 0 && best.is_none_or(|(_, bc)| count > bc) {
			best = Some((start, count));
		}
	};

	if used[0] > 0 {
		consider(0, used[0]);
	}

	for w in used.windows(2) {
		let a = w[0];
		let b = w[1];
		if b > a + 1 {
			consider(a + 1, b - a - 1);
		}
	}

	let last = *used.last().unwrap();
	if last < max_val {
		consider(last + 1, max_val - last);
	}

	best
}

#[cfg(test)]
mod tests {
	use std::num::NonZeroU32;

	use qwc_diagnostic::Summary;
	use qwc_lir::{self as lir, FloatKind, Layout, LayoutInfo};
	use qwc_mir::ViewMask;
	use qwc_string_interner::StrInterner;
	use qwc_target::DialectOption;
	use rustc_hash::FxHashMap;

	use super::*;
	use crate::{
		lgen::{CacheMap, Ctx},
		ty_interner::TypeInterner,
	};

	fn test_layinfo() -> LayoutInfo {
		let mut ptr = FxHashMap::default();
		ptr.insert(0, Layout::new_sst(8, 8));

		let mut int = FxHashMap::default();
		int.insert(8, Layout::new_sst(1, 1));
		int.insert(16, Layout::new_sst(2, 2));
		int.insert(32, Layout::new_sst(4, 4));
		int.insert(64, Layout::new_sst(8, 8));
		int.insert(128, Layout::new_sst(16, 16));

		let mut float = FxHashMap::default();
		float.insert(FloatKind::F16, Layout::new_sst(2, 2));
		float.insert(FloatKind::F32, Layout::new_sst(4, 4));
		float.insert(FloatKind::F64, Layout::new_sst(8, 8));
		float.insert(FloatKind::F128, Layout::new_sst(16, 16));

		LayoutInfo {
			fun: 0,
			ptr,
			int,
			float,
			nint: Some(64),
		}
	}

	#[test]
	fn largest_gap_basic_and_signed() {
		let mut v = vec![0, 1, 2];
		assert_eq!(find_largest_gap(&mut v, 255), Some((3, 253)));

		let mut ordering = vec![0, 1, u32::MAX as u128];
		assert_eq!(
			find_largest_gap(&mut ordering, u32::MAX as u128),
			Some((2, (u32::MAX as u128) - 2))
		);

		let mut full: Vec<u128> = (0..=255).collect();
		assert_eq!(find_largest_gap(&mut full, 255), None);
	}

	#[test]
	fn option_and_result_niche_layouts() {
		let sin = StrInterner::default();
		let mut krate = mir::Krate::default();
		let types = &mut krate.types;
		let int = |bits, signed| mir::TypeKind::Int { bits, signed };

		let ty_unit = mir::Types::UNIT;
		let ty_never = types.of(mir::TypeKind::Never);
		let ty_bool = mir::Types::BOOL;
		let ty_u8 = types.of(int(8, false));
		let ty_i32 = mir::Types::I32;
		let ty_i64 = types.of(int(64, true));
		let ty_ref_i32 = types.of(mir::TypeKind::Ref {
			to: ty_i32,
			uniq: false,
			poly: false,
			space: None,
			view: ViewMask::NONE,
		});
		let ty_ptr_i32 = types.of(mir::TypeKind::Ptr {
			to: ty_i32,
			uniq: false,
			space: None,
		});

		let mut declare = |kind| {
			let id = types.declare();
			let ty = mir::Type {
				kind,
				name: None,
				linear: false,
			};
			types.define(id, ty);
			id
		};
		let ty_enum = declare(mir::TypeKind::Enum {
			repr: ty_u8,
			values: [0, 1, 2].into(),
		});
		// Any bits may be set, so there is no niche.
		let ty_flags = declare(mir::TypeKind::Flags { repr: ty_u8 });
		// { a: i32, p: &i32 } -> size 16, niche at offset 8
		let ty_struct_ref = declare(mir::TypeKind::Struct(mir::Struct {
			fields: [ty_i32, ty_ref_i32].into(),
			role: mir::Role::Plain,
			repr: mir::Repr::default(),
			copy_by_fields: false,
		}));

		// Option types: `None` then `Some(T)`
		let mut variant = |a, b| declare(mir::TypeKind::Variant([a, b].into()));
		let opt_bool = variant(ty_unit, ty_bool);
		let opt_opt_bool = variant(ty_unit, opt_bool);
		let opt_ref = variant(ty_unit, ty_ref_i32);
		let opt_ptr = variant(ty_unit, ty_ptr_i32);
		let opt_i32 = variant(ty_unit, ty_i32);
		let opt_opt_i32 = variant(ty_unit, opt_i32);
		let opt_enum = variant(ty_unit, ty_enum);
		let opt_flags = variant(ty_unit, ty_flags);
		let opt_unit = variant(ty_unit, ty_unit);
		let opt_never = variant(ty_unit, ty_never);
		let opt_struct_ref = variant(ty_unit, ty_struct_ref);

		// Result types: `Ok(T)` then `Err(E)`
		let res_ok_never = variant(ty_i32, ty_never);
		let res_never_err = variant(ty_never, ty_i64);
		let res_never_never = variant(ty_never, ty_never);
		let res_bool_enum = variant(ty_bool, ty_enum);
		let res_i32_i64 = variant(ty_i32, ty_i64);

		let layinfo = test_layinfo();
		let mut cre = lir::Krate::default();
		let mut tin = TypeInterner::new(&mut cre, &layinfo);
		let mut sum = Summary::new();
		let mut ctx = Ctx {
			mir: &krate,
			sin: &sin,
			cre: &mut cre,
			tin: &mut tin,
			cmap: &mut CacheMap::default(),
			dialect: DialectOption::empty(),
			simd_tier: None,
		};

		let mut check = |id: mir::TypeId, exp_size: Option<u64>, exp_align: Option<u32>| {
			let ty = TypeLow::of(&mut ctx, &mut sum, id).unwrap();
			let ty = ctx.cre.get(ty);
			assert_eq!(ty.layout.size(), exp_size, "size mismatch for {id:?}");
			assert_eq!(ty.layout.align(), exp_align, "align mismatch for {id:?}");
			(ty.kind, ctx.cmap.types.variants[&id])
		};

		// ?bool and ??bool -> 1 byte (u8 niche)
		let (mkind, enc) = check(opt_bool, Some(1), Some(1));
		assert_eq!(
			mkind,
			lir::TypeKind::Int(NonZeroU32::new(8).unwrap(), false)
		);
		assert!(matches!(
			enc,
			VariantEncoding::Niche {
				data_variant: 1,
				..
			}
		));

		let (_, enc) = check(opt_opt_bool, Some(1), Some(1));
		assert!(matches!(
			enc,
			VariantEncoding::Niche {
				niche: Niche {
					start: 3,
					count: 253,
					..
				},
				..
			}
		));

		// ?(&i32) -> 8 bytes (null pointer niche), ?(^i32) -> 16 bytes (raw ptr has no niche)
		let (_, enc) = check(opt_ref, Some(8), Some(8));
		assert!(matches!(
			enc,
			VariantEncoding::Niche {
				niche: Niche {
					offset: 0,
					bits: 64,
					start: 0,
					count: 1
				},
				..
			}
		));
		let (_, enc) = check(opt_ptr, Some(16), Some(8));
		assert!(matches!(enc, VariantEncoding::Direct { .. }));

		// ?i32 -> 8 bytes (Direct), ??i32 -> STILL 8 bytes (reuses tag byte niche!)
		let (_, enc) = check(opt_i32, Some(8), Some(4));
		assert!(matches!(enc, VariantEncoding::Direct { .. }));
		let (_, enc) = check(opt_opt_i32, Some(8), Some(4));
		assert!(matches!(enc, VariantEncoding::Niche { .. }));

		// ?Enum -> 1 byte (Niche), ?Flags -> 2 bytes (Direct, flags have NO niche)
		let (_, enc) = check(opt_enum, Some(1), Some(1));
		assert!(matches!(enc, VariantEncoding::Niche { .. }));
		let (_, enc) = check(opt_flags, Some(2), Some(1));
		assert!(matches!(enc, VariantEncoding::Direct { .. }));

		// ?() -> 1 byte (bool), ?! -> ZST (Single None)
		check(opt_unit, Some(1), Some(1));
		let (_, enc) = check(opt_never, None, None);
		assert_eq!(enc, VariantEncoding::Single { variant: 0 });

		// ?Struct { a: i32, p: &i32 } -> 16 bytes, niche at offset 8
		let (_, enc) = check(opt_struct_ref, Some(16), Some(8));
		assert!(matches!(
			enc,
			VariantEncoding::Niche {
				niche: Niche {
					offset: 8,
					bits: 64,
					start: 0,
					count: 1
				},
				..
			}
		));

		// <i32 !!> -> 4 bytes (Single Ok), <!! i64> -> 8 bytes (Single Err), <! ! !> -> ZST
		let (_, enc) = check(res_ok_never, Some(4), Some(4));
		assert_eq!(enc, VariantEncoding::Single { variant: 0 });
		let (_, enc) = check(res_never_err, Some(8), Some(8));
		assert_eq!(enc, VariantEncoding::Single { variant: 1 });
		let (_, enc) = check(res_never_never, None, None);
		assert_eq!(enc, VariantEncoding::Uninhabited);

		// <bool ! Enum(3)> -> 2 bytes: both have an address
		let (_, enc) = check(res_bool_enum, Some(2), Some(1));
		assert!(matches!(enc, VariantEncoding::Direct { .. }));

		// <i32 ! i64> -> 16 bytes, align 8 (Direct)
		let (_, enc) = check(res_i32_i64, Some(16), Some(8));
		assert!(matches!(enc, VariantEncoding::Direct { .. }));
	}
}
