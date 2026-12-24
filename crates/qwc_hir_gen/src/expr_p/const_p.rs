// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::str::FromStr;

use qwc_diagnostic::{Label, Message, Span, Status, Summary, msg::*, ret_err};
use qwc_hir::{self as hir, Const, ExprCategory, Layout, PushOkApi, TypeAttr};
use qwc_ast as ast;
use qwc_string_interner::Sid;
use rustc_apfloat::ieee;

use crate::{
	Ctx, ExprLow, FunCtx, TypeLow, TypeMatch,
	infer_lit::{parse_int, split_radix},
	type_p::int_p::IntWidth,
};


// ZST
pub fn low_unit(ctx: &mut Ctx, it: &ast::Expr) -> Status<hir::ExprId> {
	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::Const(Const::Unit),
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: ctx.prims.ty_unit,
	};

	Status::Success(ctx.cre.push(this))
}


// Primitive
pub fn low_bool(ctx: &mut Ctx, it: &ast::Expr, val: bool) -> Status<hir::ExprId> {
	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::Const(Const::Bool(val)),
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: ctx.prims.ty_bool,
	};

	Status::Success(ctx.cre.push(this))
}


fn extract_suffix(s: &str) -> Option<(&str, &str)> {
	let (begin, suffix) = s.rsplit_once('_')?;
	let first_char = suffix.chars().next()?;

	let is_hex = s.starts_with("0x") || s.starts_with("0X");
	if is_hex {
		if !suffix.chars().all(|c| c.is_ascii_hexdigit()) {
			Some((begin, suffix))
		} else {
			None
		}
	} else if !first_char.is_ascii_digit() {
		Some((begin, suffix))
	} else {
		None
	}
}

/// An integer literal; `negated` if a `-` stands before it.
pub fn low_number(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	span: Span,
	negated: bool,
) -> Status<hir::ExprId> {
	let str = span.str(ctx.far);

	enum FP {
		Int(u16, bool),
		Arch(bool),
		F16,
		F32,
		F64,
		F128,
	}

	let Some((begin, suffix)) = extract_suffix(str) else {
		// Unsuffixed integer literal -> Kademe A `{integer}` inference variable
		let clean = str.replace('_', "");
		let (radix, digits) = split_radix(&clean);

		let raw_val = match u128::from_str_radix(digits, radix) {
			Ok(v) => v,
			Err(_) => ret_err!(
				sum,
				Message::error(CANNOT_CONVERT_TO_INT, Label::new_pos(span))
			),
		};

		let var_id = ctx.cmap.lit_infer.borrow_mut().new_int();
		let ety = hir::Type {
			kind: hir::TypeKind::InferInt(var_id),
			attr: TypeAttr::empty(),
			layout: Layout::STATIC,
		}
		.push(ctx.cre);

		// Store exact numeric value in initial Const so comptime Evaluator works before zonking
		let init_const = if raw_val <= u64::MAX as u128 {
			Const::U64(raw_val as u64)
		} else {
			Const::U128(raw_val)
		};

		let expr_id = ctx.cre.push(hir::Expr {
			kind: hir::ExprKind::Const(init_const),
			category: ExprCategory::RValue,
			pos: it.pos,
			ety,
		});

		let mut lits = ctx.cmap.lit_infer.borrow_mut();
		lits
			.int_lits
			.push(crate::infer_lit::PendingIntLit { expr_id, span });
		if negated {
			lits.negated.insert(expr_id);
		}

		return Status::Success(expr_id);
	};

	let fp = match suffix {
		"u8" => FP::Int(8, false),
		"u16" => FP::Int(16, false),
		"u32" => FP::Int(32, false),
		"u64" => FP::Int(64, false),
		"u128" => FP::Int(128, false),
		"usize" => FP::Arch(false),

		"i8" => FP::Int(8, true),
		"i16" => FP::Int(16, true),
		"i32" => FP::Int(32, true),
		"i64" => FP::Int(64, true),
		"i128" => FP::Int(128, true),
		"isize" => FP::Arch(true),

		"f16" => FP::F16,
		"f32" => FP::F32,
		"f64" => FP::F64,
		"f128" => FP::F128,

		_ => match IntWidth::parse(suffix) {
			Some((bits, signed)) => FP::Int(bits, signed),
			None => ret_err!(
				sum,
				Message::error(
					INVALID_SUFFIX_X_FOR_X_LITERAL.args(&[suffix, "int"]),
					Label::new_pos(span)
				)
			),
		},
	};

	if matches!(fp, FP::F16 | FP::F32 | FP::F64 | FP::F128)
		&& ctx.dialect.contains(qwc_target::DialectOption::DENY_FLOAT)
	{
		ret_err!(
			sum,
			Message::error(FLOATS_NOT_ALLOWED_IN_DIALECT, Label::new_pos(span))
		);
	}

	let str = begin;

	let clean = str.replace('_', "");

	macro_rules! parse_float {
		($ty:path, $cons:ident) => {
			match <$ty>::from_str(clean.as_str()) {
				Ok(v) => Const::$cons(v),
				Err(_) => ret_err!(
					sum,
					Message::error(CANNOT_CONVERT_TO_FLOAT, Label::new_pos(span))
				),
			}
		};
	}

	let (ety, cons) = match fp {
		FP::Int(..) | FP::Arch(_) => {
			let (ety, bits, signed) = match fp {
				FP::Int(bits, signed) => (IntWidth::ty(ctx, sum, bits, signed, span)?, bits, signed),
				FP::Arch(true) => (ctx.prims.ty_isize, 64, true),
				_ => (ctx.prims.ty_usize, 64, false),
			};
			match parse_int(&clean, bits, signed, negated) {
				Some(cons) => (ety, cons),
				None => ret_err!(
					sum,
					Message::error(CANNOT_CONVERT_TO_INT, Label::new_pos(span))
				),
			}
		}

		FP::F16 => (ctx.prims.ty_f16, parse_float!(ieee::Half, F16)),
		FP::F32 => (ctx.prims.ty_f32, parse_float!(ieee::Single, F32)),
		FP::F64 => (ctx.prims.ty_f64, parse_float!(ieee::Double, F64)),
		FP::F128 => (ctx.prims.ty_f128, parse_float!(ieee::Quad, F128)),
	};


	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::Const(cons),
		category: ExprCategory::RValue,
		pos: it.pos,
		ety,
	};

	Status::Success(ctx.cre.push(this))
}

pub fn low_float(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	span: Span,
) -> Status<hir::ExprId> {
	if ctx.dialect.contains(qwc_target::DialectOption::DENY_FLOAT) {
		ret_err!(
			sum,
			Message::error(FLOATS_NOT_ALLOWED_IN_DIALECT, Label::new_pos(span))
		);
	}

	let str = span.str(ctx.far);

	enum FP {
		F16,
		F32,
		F64,
		F128,
	}

	let Some((begin, suffix)) = extract_suffix(str) else {
		// Unsuffixed float literal -> Kademe A `{float}` inference variable
		let clean = str.replace('_', "");
		let init_val = match ieee::Double::from_str(&clean) {
			Ok(v) => v,
			Err(_) => ret_err!(
				sum,
				Message::error(CANNOT_CONVERT_TO_FLOAT, Label::new_pos(span))
			),
		};

		let var_id = ctx.cmap.lit_infer.borrow_mut().new_float();
		let ety = hir::Type {
			kind: hir::TypeKind::InferFloat(var_id),
			attr: TypeAttr::empty(),
			layout: Layout::STATIC,
		}
		.push(ctx.cre);

		let expr_id = ctx.cre.push(hir::Expr {
			kind: hir::ExprKind::Const(Const::F64(init_val)),
			category: ExprCategory::RValue,
			pos: it.pos,
			ety,
		});

		ctx
			.cmap
			.lit_infer
			.borrow_mut()
			.float_lits
			.push(crate::infer_lit::PendingFloatLit { expr_id, span });

		return Status::Success(expr_id);
	};

	let fp = match suffix {
		"f16" => FP::F16,
		"f32" => FP::F32,
		"f64" => FP::F64,
		"f128" => FP::F128,

		_ => ret_err!(
			sum,
			Message::error(
				INVALID_SUFFIX_X_FOR_X_LITERAL.args(&[suffix, "float"]),
				Label::new_pos(span)
			)
		),
	};

	let str = begin;

	let str: &str = &str.replace('_', "");

	macro_rules! parse_float {
		($ty:path, $cons:ident) => {
			match <$ty>::from_str(str) {
				Ok(v) => Const::$cons(v),
				Err(_) => ret_err!(
					sum,
					Message::error(CANNOT_CONVERT_TO_FLOAT, Label::new_pos(span))
				),
			}
		};
	}

	let (ety, cons) = match fp {
		FP::F16 => (ctx.prims.ty_f16, parse_float!(ieee::Half, F16)),
		FP::F32 => (ctx.prims.ty_f32, parse_float!(ieee::Single, F32)),
		FP::F64 => (ctx.prims.ty_f64, parse_float!(ieee::Double, F64)),
		FP::F128 => (ctx.prims.ty_f128, parse_float!(ieee::Quad, F128)),
	};


	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::Const(cons),
		category: ExprCategory::RValue,
		pos: it.pos,
		ety,
	};

	Status::Success(ctx.cre.push(this))
}

pub fn low_string(ctx: &mut Ctx, it: &ast::Expr, sid: Sid) -> Status<hir::ExprId> {
	let ety = ctx.tin.ty_ref(ctx.cre, ctx.prims.ty_str, false, None);

	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::Const(Const::Str(sid)),
		category: ExprCategory::RValue,
		pos: it.pos,
		ety,
	};

	Status::Success(ctx.cre.push(this))
}

pub fn low_char(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Expr,
	span: Span,
	sid: Sid,
) -> Status<hir::ExprId> {
	let str = ctx.sin.str(sid);

	let c = match str.parse::<char>() {
		Ok(c) => c,
		Err(_) => ret_err!(
			sum,
			Message::error(CANNOT_CONVERT_TO_CHAR, Label::new_pos(span))
		),
	};


	// Post
	let this = hir::Expr {
		kind: hir::ExprKind::Const(Const::Char(c)),
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: ctx.prims.ty_char,
	};

	Status::Success(ctx.cre.push(this))
}


// Array
/// The elements of a `[..]` literal and their common type.
/// What a list for `want` holds.
fn wanted_elem(ctx: &Ctx, want: Option<hir::TypeId>) -> Option<hir::TypeId> {
	match ctx.get(ctx.resolve_infer(want?)).kind {
		hir::TypeKind::Array(elem, _) | hir::TypeKind::Slice(elem) | hir::TypeKind::Vector(elem, _) => {
			Some(elem)
		}
		_ => None,
	}
}

fn low_items(
	ctx: &mut Ctx,
	sum: &mut Summary,
	fctx: &FunCtx,
	args: ast::ExprRng,
	elem: Option<hir::TypeId>,
) -> Status<(hir::ExprRng, hir::TypeId)> {
	let mut items = vec![];
	let mut rety: Option<hir::TypeId> = None;

	for rid in ctx.src.extra_get(args) {
		let id = ExprLow::low_branch(ctx, fctx, sum, rid, elem)?;
		let ty = ctx.cre.get(id).ety;

		if let Some(expected_ty) = rety {
			TypeMatch::matches(ctx, sum, expected_ty, ty, ctx.get(id).pos, None)?;
		} else {
			rety = Some(ty);
		}

		items.push(id);
	}

	Status::Success((ctx.cre.extra(&items), rety.unwrap_or(ctx.prims.ty_unit)))
}

/// A `[..]` literal of `len` elements: an array, unless a vector is expected.
fn push_seq(
	ctx: &mut Ctx,
	it: &ast::Expr,
	expr: hir::ExprKind,
	elem: hir::TypeId,
	len: hir::ExprId,
) -> Status<hir::ExprId> {
	let ety = hir::Type {
		kind: hir::TypeKind::Array(elem, len),
		attr: TypeAttr::empty(),
		layout: Layout::STATIC,
	}
	.push(ctx.cre);
	ctx.cmap.lit_infer.borrow_mut().new_seq(ety);

	hir::Expr {
		kind: expr,
		category: ExprCategory::RValue,
		pos: it.pos,
		ety,
	}
	.push_ok(ctx.cre)
}

fn push_len(ctx: &mut Ctx, it: &ast::Expr, len: u64) -> hir::ExprId {
	hir::Expr {
		kind: hir::ExprKind::Const(Const::U64(len)),
		category: ExprCategory::RValue,
		pos: it.pos,
		ety: ctx.prims.ty_usize,
	}
	.push(ctx.cre)
}

pub fn low_array(
	ctx: &mut Ctx,
	sum: &mut Summary,
	fctx: &FunCtx,
	it: &ast::Expr,
	args: ast::ExprRng,
	want: Option<hir::TypeId>,
) -> Status<hir::ExprId> {
	let want = wanted_elem(ctx, want);
	let (items, elem) = low_items(ctx, sum, fctx, args, want)?;
	let len = push_len(ctx, it, items.count() as u64);
	let kind = hir::ExprKind::Const(Const::Array(elem, items));
	push_seq(ctx, it, kind, elem, len)
}

pub fn low_tuple(
	ctx: &mut Ctx,
	sum: &mut Summary,
	fctx: &FunCtx,
	it: &ast::Expr,
	args: ast::ExprRng,
	want: Option<hir::TypeId>,
) -> Status<hir::ExprId> {
	let wants = match want.map(|want| (want, ctx.get(ctx.resolve_infer(want)).kind)) {
		Some((want, hir::TypeKind::Tuple(items))) => {
			ctx.get_krate(want.cid()).extra_get(items).collect()
		}
		_ => vec![],
	};
	let mut items = vec![];
	for (at, id) in ctx.src.extra_get(args).enumerate() {
		let want = wants.get(at).copied();
		items.push(ExprLow::low_branch(ctx, fctx, sum, id, want)?);
	}
	let tys: Vec<hir::TypeId> = items.iter().map(|&id| ctx.cre.get(id).ety).collect();

	let ety = hir::Type {
		kind: hir::TypeKind::Tuple(ctx.cre.extra(&tys)),
		attr: TypeAttr::empty(),
		layout: Layout::STATIC,
	}
	.push(ctx.cre);


	// Post
	hir::Expr {
		kind: hir::ExprKind::CombinatedInit {
			kind: ety,
			fields: ctx.cre.extra(&items),
		},
		category: ExprCategory::RValue,
		pos: it.pos,
		ety,
	}
	.push_ok(ctx.cre)
}

pub fn low_propagate(
	ctx: &mut Ctx,
	sum: &mut Summary,
	fctx: &FunCtx,
	it: &ast::Expr,
	args: ast::ExprRng,
	count: ast::ExprId,
	want: Option<hir::TypeId>,
) -> Status<hir::ExprId> {
	let want = wanted_elem(ctx, want);
	let (count_hir, val) = TypeLow::low_count(ctx, sum, count)?;
	let (items, elem) = low_items(ctx, sum, fctx, args, want)?;
	let per_round = items.count() as u64;

	let (count, len) = match val {
		Some(val) => {
			let Some(len) = val.checked_mul(per_round) else {
				ret_err!(
					sum,
					Message::error(
						FIXED_VALUE_CANNOT_BE_EVALUATED,
						Label::new_pos(ctx.src.get(count).pos)
					)
				);
			};
			(push_len(ctx, it, val), push_len(ctx, it, len))
		}
		None if per_round == 1 => (count_hir, count_hir),
		None => {
			let len = hir::Expr {
				kind: hir::ExprKind::IntArithmetic {
					op: hir::IntArithmeticOp::Mul,
					flg: hir::IntArithmeticFlg::Overflow,
					lhs: count_hir,
					rhs: push_len(ctx, it, per_round),
				},
				category: ExprCategory::RValue,
				pos: it.pos,
				ety: ctx.prims.ty_usize,
			}
			.push(ctx.cre);
			(count_hir, len)
		}
	};

	push_seq(ctx, it, hir::ExprKind::Repeat { items, count }, elem, len)
}
