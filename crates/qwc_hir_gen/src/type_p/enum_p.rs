// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast as ast;
use qwc_comptime::{Evaluator, GetConst};
use qwc_diagnostic::{Label, Message, Span, Status, Summary, msg::*, ret_err};
use qwc_hir::{self as hir, PushOkApi, TypeAttr};
use rustc_hash::FxHashMap;

use crate::{Ctx, ExprLow, FunCtx, TypeLow, type_p::helper};


fn int_bounds(bits: u16, signed: bool) -> (i128, u128) {
	if signed {
		match bits {
			8 => (i8::MIN as i128, i8::MAX as u128),
			16 => (i16::MIN as i128, i16::MAX as u128),
			32 => (i32::MIN as i128, i32::MAX as u128),
			64 => (i64::MIN as i128, i64::MAX as u128),
			128 => (i128::MIN, i128::MAX as u128),
			_ => (i64::MIN as i128, i64::MAX as u128),
		}
	} else {
		match bits {
			8 => (0, u8::MAX as u128),
			16 => (0, u16::MAX as u128),
			32 => (0, u32::MAX as u128),
			64 => (0, u64::MAX as u128),
			128 => (0, u128::MAX),
			_ => (0, u64::MAX as u128),
		}
	}
}

fn repr_spec(ctx: &Ctx, ty: hir::TypeId) -> Option<(u16, bool)> {
	match ctx.get(ty).kind {
		hir::TypeKind::Int(bits, signed) => Some((bits, signed)),
		hir::TypeKind::ArchInt(signed) => Some((64, signed)),
		_ => None,
	}
}

fn make_const_signed(bits: u16, signed: bool, v: i128) -> Option<hir::Const> {
	if signed {
		match bits {
			8 => i8::try_from(v).ok().map(hir::Const::I8),
			16 => i16::try_from(v).ok().map(hir::Const::I16),
			32 => i32::try_from(v).ok().map(hir::Const::I32),
			64 => i64::try_from(v).ok().map(hir::Const::I64),
			128 => Some(hir::Const::I128(v)),
			_ => None,
		}
	} else {
		if v < 0 {
			return None;
		}
		make_const_unsigned(bits, v as u128)
	}
}

fn make_const_unsigned(bits: u16, v: u128) -> Option<hir::Const> {
	match bits {
		8 => u8::try_from(v).ok().map(hir::Const::U8),
		16 => u16::try_from(v).ok().map(hir::Const::U16),
		32 => u32::try_from(v).ok().map(hir::Const::U32),
		64 => u64::try_from(v).ok().map(hir::Const::U64),
		128 => Some(hir::Const::U128(v)),
		_ => None,
	}
}

fn infer_enum_repr(ctx: &Ctx, min_val: i128, max_val: i128) -> (hir::TypeId, u16, bool) {
	if min_val >= 0 {
		let max_u = max_val as u128;
		if max_u <= u8::MAX as u128 {
			(ctx.prims.ty_u8, 8, false)
		} else if max_u <= u16::MAX as u128 {
			(ctx.prims.ty_u16, 16, false)
		} else if max_u <= u32::MAX as u128 {
			(ctx.prims.ty_u32, 32, false)
		} else if max_u <= u64::MAX as u128 {
			(ctx.prims.ty_u64, 64, false)
		} else {
			(ctx.prims.ty_u128, 128, false)
		}
	} else if min_val >= i8::MIN as i128 && max_val <= i8::MAX as i128 {
		(ctx.prims.ty_i8, 8, true)
	} else if min_val >= i16::MIN as i128 && max_val <= i16::MAX as i128 {
		(ctx.prims.ty_i16, 16, true)
	} else if min_val >= i32::MIN as i128 && max_val <= i32::MAX as i128 {
		(ctx.prims.ty_i32, 32, true)
	} else if min_val >= i64::MIN as i128 && max_val <= i64::MAX as i128 {
		(ctx.prims.ty_i64, 64, true)
	} else {
		(ctx.prims.ty_i128, 128, true)
	}
}

fn infer_flags_repr(ctx: &Ctx, max_val: u128) -> (hir::TypeId, u16) {
	if max_val <= u8::MAX as u128 {
		(ctx.prims.ty_u8, 8)
	} else if max_val <= u16::MAX as u128 {
		(ctx.prims.ty_u16, 16)
	} else if max_val <= u32::MAX as u128 {
		(ctx.prims.ty_u32, 32)
	} else if max_val <= u64::MAX as u128 {
		(ctx.prims.ty_u64, 64)
	} else {
		(ctx.prims.ty_u128, 128)
	}
}


pub fn low_enum(
	ctx: &mut Ctx,
	sum: &mut Summary,
	path: ast::DefPathId,
	repr_ast: Option<ast::TypeId>,
	rng: ast::ThingRng,
) -> Status<hir::TypeId> {
	let explicit_repr = if let Some(repr_id) = repr_ast {
		let pos = ctx.src.get(repr_id).pos;
		let ty = TypeLow::low(ctx, sum, repr_id)?;
		let Some((bits, signed)) = repr_spec(ctx, ty) else {
			let found = ctx.type_name(sum, ty);
			ret_err!(
				sum,
				Message::error(
					EXPECTED_BUT_FOUND.args(&["integer", &found]),
					Label::new_pos(pos)
				)
			);
		};
		Some((ty, bits, signed))
	} else {
		None
	};

	let mut names = FxHashMap::default();
	let mut next_val: i128 = 0;
	let mut entries: Vec<(ast::Ident, i128)> = Vec::new();
	let mut min_val: i128 = 0;
	let mut max_val: i128 = 0;
	let fctx = FunCtx::new_const(Span::BUILTIN);

	let thing_ids: Vec<_> = ctx.src.extra_get(rng).collect();
	for id in thing_ids {
		let (name, expr_opt) = match ctx.src.get(id).kind {
			ast::ThingKind::Name(name) => (name, None),
			ast::ThingKind::NamedExpr(name, expr) => (name, Some(expr)),
			_ => unreachable!(),
		};

		use std::collections::hash_map::Entry::*;
		match names.entry(name.sid()) {
			Occupied(entry) => {
				sum.add(
					Message::error(
						DUPLICATE_IDENTIFIER,
						Label::new(name, CONFLICTING_DEFINITION),
					) + Label::new(*entry.get(), FIRST_DEFINITION_HERE),
				);
			}
			Vacant(entry) => {
				entry.insert(Into::<Span>::into(name));
			}
		}

		let val = if let Some(expr_id) = expr_opt {
			let hir_expr = ExprLow::low(ctx, &fctx, sum, expr_id)?;
			Evaluator::new(ctx.cre).eval(sum, hir_expr)?.get_i128(sum)?
		} else {
			next_val
		};

		if entries.is_empty() {
			min_val = val;
			max_val = val;
		} else {
			min_val = min_val.min(val);
			max_val = max_val.max(val);
		}

		entries.push((name, val));
		next_val = val.saturating_add(1);
	}

	let (repr_ty, bits, signed) = match explicit_repr {
		Some(spec) => spec,
		None => infer_enum_repr(ctx, min_val, max_val),
	};

	let (bound_min, bound_max) = int_bounds(bits, signed);
	let mut hir_things = Vec::with_capacity(entries.len());
	let mut overflowed = false;

	for (name, val) in entries {
		let fits = val >= bound_min && (val < 0 || (val as u128) <= bound_max);
		let Some(cons) = (if fits {
			make_const_signed(bits, signed, val)
		} else {
			None
		}) else {
			sum.add(Message::error(CANNOT_CONVERT_TO_INT, Label::new_pos(name)));
			overflowed = true;
			continue;
		};

		let value = hir::Thing::NamedConst(name.sid(), cons).push(ctx.cre);
		ctx.cre.set_pos(value.to_any(), name.into());
		hir_things.push(value);
	}

	if overflowed {
		return Status::Fail;
	}

	let path = helper::low_defpath(ctx, path);
	let rng = ctx.cre.extra(&hir_things);

	hir::Type {
		kind: hir::TypeKind::ItemEnum {
			repr: repr_ty,
			values: rng,
			path,
		},
		layout: hir::Layout::STATIC,
		attr: TypeAttr::empty(),
	}
	.push_ok(ctx.cre)
}


pub fn low_flags(
	ctx: &mut Ctx,
	sum: &mut Summary,
	path: ast::DefPathId,
	repr_ast: Option<ast::TypeId>,
	rng: ast::ThingRng,
) -> Status<hir::TypeId> {
	let explicit_repr = if let Some(repr_id) = repr_ast {
		let pos = ctx.src.get(repr_id).pos;
		let ty = TypeLow::low(ctx, sum, repr_id)?;
		let Some((bits, false)) = repr_spec(ctx, ty) else {
			let found = ctx.type_name(sum, ty);
			ret_err!(
				sum,
				Message::error(
					EXPECTED_BUT_FOUND.args(&["unsigned integer", &found]),
					Label::new_pos(pos)
				)
			);
		};
		Some((ty, bits))
	} else {
		None
	};

	let mut names = FxHashMap::default();
	let mut next_bit: Option<u128> = Some(1);
	let mut entries: Vec<(ast::Ident, u128)> = Vec::new();
	let mut max_val: u128 = 0;
	let fctx = FunCtx::new_const(Span::BUILTIN);

	let thing_ids: Vec<_> = ctx.src.extra_get(rng).collect();
	for id in thing_ids {
		let (name, expr_opt) = match ctx.src.get(id).kind {
			ast::ThingKind::Name(name) => (name, None),
			ast::ThingKind::NamedExpr(name, expr) => (name, Some(expr)),
			_ => unreachable!(),
		};

		use std::collections::hash_map::Entry::*;
		match names.entry(name.sid()) {
			Occupied(entry) => {
				sum.add(
					Message::error(
						DUPLICATE_IDENTIFIER,
						Label::new(name, CONFLICTING_DEFINITION),
					) + Label::new(*entry.get(), FIRST_DEFINITION_HERE),
				);
			}
			Vacant(entry) => {
				entry.insert(Into::<Span>::into(name));
			}
		}

		let val = if let Some(expr_id) = expr_opt {
			let hir_expr = ExprLow::low(ctx, &fctx, sum, expr_id)?;
			Evaluator::new(ctx.cre).eval(sum, hir_expr)?.get_u128(sum)?
		} else {
			let Some(v) = next_bit else {
				ret_err!(
					sum,
					Message::error(CANNOT_CONVERT_TO_INT, Label::new_pos(name))
				);
			};
			v
		};

		max_val = max_val.max(val);
		entries.push((name, val));

		next_bit = if val == 0 {
			Some(1)
		} else {
			val.checked_shl(1)
		};
	}

	let (repr_ty, bits) = match explicit_repr {
		Some(spec) => spec,
		None => infer_flags_repr(ctx, max_val),
	};

	let (_, bound_max) = int_bounds(bits, false);
	let mut hir_things = Vec::with_capacity(entries.len());
	let mut overflowed = false;

	for (name, val) in entries {
		let Some(cons) = (if val <= bound_max {
			make_const_unsigned(bits, val)
		} else {
			None
		}) else {
			sum.add(Message::error(CANNOT_CONVERT_TO_INT, Label::new_pos(name)));
			overflowed = true;
			continue;
		};

		let value = hir::Thing::NamedConst(name.sid(), cons).push(ctx.cre);
		ctx.cre.set_pos(value.to_any(), name.into());
		hir_things.push(value);
	}

	if overflowed {
		return Status::Fail;
	}

	let path = helper::low_defpath(ctx, path);
	let rng = ctx.cre.extra(&hir_things);

	hir::Type {
		kind: hir::TypeKind::ItemFlag {
			repr: repr_ty,
			values: rng,
			path,
		},
		layout: hir::Layout::STATIC,
		attr: TypeAttr::empty(),
	}
	.push_ok(ctx.cre)
}
