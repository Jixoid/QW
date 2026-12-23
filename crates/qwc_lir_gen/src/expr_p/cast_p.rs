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
use qwc_lir::{self as mir, Value};

use crate::{Ctx, ExprLow, FunBuilder, SymbLow, TypeLow};


pub fn low_cast_int(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	it: &hir::Expr,
	expr: hir::ExprId,
) -> Status<Value> {
	let val = ExprLow::low(ctx, sum, bbld, expr)?.unwrap();
	let kind = TypeLow::low(ctx, sum, it.ety)?;

	let src_ty = ctx.src.get(expr).ety;
	let src_ty = match ctx.get(src_ty).kind {
		hir::TypeKind::ItemEnum { repr, .. } | hir::TypeKind::ItemFlag { repr, .. } => repr,
		_ => src_ty,
	};
	let signed = match ctx.get(src_ty).kind {
		hir::TypeKind::Int(_, signed) | hir::TypeKind::ArchInt(signed) => signed,
		_ => false,
	};

	let res = bbld.emit(mir::Expr::IntCast { kind, val, signed });
	Success(res.unwrap().into())
}

pub fn low_cast_float(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	it: &hir::Expr,
	expr: hir::ExprId,
) -> Status<Value> {
	let val = ExprLow::low(ctx, sum, bbld, expr)?.unwrap();
	let kind = TypeLow::low(ctx, sum, it.ety)?;

	let res = bbld.emit(mir::Expr::FloatCast { kind, val });
	Success(res.unwrap().into())
}


pub fn low_cast_int_to_float(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	it: &hir::Expr,
	expr: hir::ExprId,
) -> Status<Value> {
	let val = ExprLow::low(ctx, sum, bbld, expr)?.unwrap();
	let kind = TypeLow::low(ctx, sum, it.ety)?;

	let src_ty = ctx.src.get(expr).ety;
	let signed = match ctx.get(src_ty).kind {
		hir::TypeKind::Int(_, signed) | hir::TypeKind::ArchInt(signed) => signed,
		_ => false,
	};

	let res = bbld.emit(mir::Expr::IntToFloatCast { kind, val, signed });
	Success(res.unwrap().into())
}

pub fn low_cast_float_to_int(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	it: &hir::Expr,
	expr: hir::ExprId,
) -> Status<Value> {
	let val = ExprLow::low(ctx, sum, bbld, expr)?.unwrap();
	let kind = TypeLow::low(ctx, sum, it.ety)?;

	let signed = match ctx.get(it.ety).kind {
		hir::TypeKind::Int(_, signed) | hir::TypeKind::ArchInt(signed) => signed,
		_ => false,
	};


	let res = bbld.emit(mir::Expr::FloatToIntCast { kind, val, signed });
	Success(res.unwrap().into())
}


pub fn low_cast_to_iface_ref(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	ref_of_expr: hir::ExprId,
	ref_of_type: hir::TypeId,
	target_iface: hir::TypeId,
) -> Status<Value> {
	let ref_of_expr = ExprLow::low(ctx, sum, bbld, ref_of_expr)?.unwrap();


	// Get VMT
	let vmt = Value::GlobalRef(SymbLow::get_or_low_vmt(
		ctx,
		sum,
		ref_of_type,
		target_iface,
	)?);

	// Get Types
	let ptr = ctx.tin.ty_ptr(ctx.cre, sum, 0)?;
	let fatptr = ctx.tin.ty_fatptr(ctx.cre, sum, 0)?;

	// Create
	let slot = bbld.build_alloca(fatptr);

	let f0 = bbld
		.emit(mir::Expr::Gep {
			target: slot,
			kind: fatptr,
			idx: 0,
		})
		.unwrap();
	bbld.build_store(f0.into(), ptr, ref_of_expr);
	let f1 = bbld
		.emit(mir::Expr::Gep {
			target: slot,
			kind: fatptr,
			idx: 1,
		})
		.unwrap();
	bbld.build_store(f1.into(), ptr, vmt);

	let fat_val = bbld.build_load(slot, fatptr);

	Success(fat_val)
}

pub fn low_cast_to_trait(
	ctx: &mut Ctx,
	sum: &mut Summary,
	bbld: &mut FunBuilder,
	expr: hir::ExprId,
	_target_trait: hir::TypeId,
) -> Status<Option<Value>> {
	ExprLow::low(ctx, sum, bbld, expr)
}
