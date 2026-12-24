// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{Label, Message, Span, Status, Summary, msg::*, ret_err};
use qwc_ast as ast;
use qwc_hir::{self as hir, ExprCategory};

use crate::{TypeMatch, hgen::Ctx};


pub fn find_duo_res_ty(
	ctx: &mut Ctx,
	sum: &mut Summary,
	pos: Span,
	blok: hir::TypeId,
	elsb: Option<hir::TypeId>,
) -> Status<hir::TypeId> {
	let ty_unit = ctx.prims.ty_unit;
	let ty_never = ctx.prims.ty_never;
	let blok = ctx.resolve_infer(blok);

	let it = match elsb {
		None => blok,

		Some(elsb) => {
			let elsb = ctx.resolve_infer(elsb);
			match () {
				// Durum 1: Blok '!' döndürüyor (örn. hep panic atıyor). Else'in tipini al.
				_ if blok == ty_never => elsb,

				// Durum 2: Else '!' döndürüyor. Bloğun tipini al.
				_ if elsb == ty_never => blok,

				// Durum 3: İkisi de aynı tip (veya literal çıkarımı ile birleşebiliyor).
				_ if blok == elsb => blok,

				// Durum 4: Blok hiçbir şey döndürmüyor, Else T döndürüyor -> ?T
				_ if blok == ty_unit => crate::LangVariant::option(ctx, sum, elsb, pos)?,

				// Durum 5: Blok T döndürüyor, Else hiçbir şey döndürmüyor -> ?T
				_ if elsb == ty_unit => crate::LangVariant::option(ctx, sum, blok, pos)?,

				// Durum 6: Literal inference unification (örn. `if c { 17 } else { 99 }` veya `if c { x_u64 } else { 0 }`)
				_ if matches!(
					TypeMatch::matches(ctx, &mut Summary::new(), blok, elsb, pos, None),
					Status::Success(())
				) =>
				{
					ctx.resolve_infer(blok)
				}

				// Durum 7: Birbiriyle alakasız iki tip (örn: i32 ve String)
				_ => ret_err!(
					sum,
					Message::error(LOOP_BRANCHES_HAVE_INCOMPATIBLE_TYPE, Label::new_pos(pos))
				),
			}
		}
	};

	Status::Success(it)
}

pub fn verify_assignable(
	ctx: &Ctx,
	sum: &mut Summary,
	lhs_ast: ast::ExprId,
	lhs_hir: hir::ExprId,
	op_span: Span,
) -> Status<()> {
	let lhs_ast = ctx.src.get(lhs_ast);
	let lhs_hir = ctx.cre.get(lhs_hir);


	match lhs_hir.category {
		ExprCategory::RValue => ret_err!(
			sum,
			Message::error(CANNOT_ASSIGN_RVALUE, Label::new_pos(op_span))
				+ Label::new(lhs_ast.pos, CANNOT_ASSIGN_TO_THIS_EXPRESSION)
		),

		ExprCategory::LValueImm => ret_err!(
			sum,
			Message::error(CANNOT_ASSIGN_IMMUTABLE, Label::new_pos(op_span))
				+ Label::new(lhs_ast.pos, CANNOT_ASSIGN_TO_THIS_EXPRESSION)
				+ matches!(
					ctx.get(lhs_hir.ety).kind,
					hir::TypeKind::Ref { ism: true, .. }
				)
				.then_some(ASSIGN_THROUGH_THE_REFERENCE)
		),

		ExprCategory::LValueMut => Status::Success(()),
	}
}
