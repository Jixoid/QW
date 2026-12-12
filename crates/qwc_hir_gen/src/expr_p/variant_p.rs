// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{Label, Message, Span, Status, Summary, msg::*, ret_err};
use qwc_hir::{self as hir, ExprCategory, LangKey, PushOkApi};

use super::named_p::NamedArgs;
use crate::{Ctx, TypeMatch};


/// Values of variant types.
pub struct VariantLow;

impl VariantLow {
	/// The `case::` key and payload type of each case of `ty`, or `None` if `ty` is no variant.
	pub fn cases(ctx: &Ctx, ty: hir::TypeId) -> Option<Vec<(Option<LangKey>, hir::TypeId)>> {
		let krate = ctx.get_krate(ty.cid());
		let hir::TypeKind::ItemVariant { cases, .. } = krate.get(ty).kind else {
			return None;
		};
		Some(
			krate
				.extra_get(cases)
				.map(|id| match *krate.get(id) {
					hir::Thing::Case(_, payload, lang) => (lang, payload),
					_ => unreachable!(),
				})
				.collect(),
		)
	}

	/// The case of `ty` bound to `key`.
	pub fn case_of(ctx: &Ctx, ty: hir::TypeId, key: LangKey) -> Option<u32> {
		Self::cases(ctx, ty)?
			.iter()
			.position(|&(lang, _)| lang == Some(key))
			.map(|case| case as u32)
	}

	/// `T` of `?T`: `ty` has a case bound to `case::none` and one to `case::some`.
	pub fn option_inner(ctx: &Ctx, ty: hir::TypeId) -> Option<hir::TypeId> {
		Self::case_of(ctx, ty, LangKey::CaseNone)?;
		let some = Self::case_of(ctx, ty, LangKey::CaseSome)?;
		Some(Self::payload(ctx, ty, some))
	}

	/// `val` as the present value of the option `ty`.
	pub fn some(ctx: &mut Ctx, ty: hir::TypeId, val: hir::ExprId) -> hir::ExprId {
		let case = Self::case_of(ctx, ty, LangKey::CaseSome).unwrap();
		let pos = ctx.cre.get(val).pos;
		hir::Expr {
			kind: hir::ExprKind::VariantNew { case, payload: val },
			category: ExprCategory::RValue,
			pos,
			ety: ty,
		}
		.push(ctx.cre)
	}

	/// No value of the option `ty`.
	pub fn none(ctx: &mut Ctx, ty: hir::TypeId, pos: Span) -> hir::ExprId {
		let case = Self::case_of(ctx, ty, LangKey::CaseNone).unwrap();
		let payload = hir::Expr {
			kind: hir::ExprKind::Const(hir::Const::Unit),
			category: ExprCategory::RValue,
			pos,
			ety: ctx.prims.ty_unit,
		}
		.push(ctx.cre);
		hir::Expr {
			kind: hir::ExprKind::VariantNew { case, payload },
			category: ExprCategory::RValue,
			pos,
			ety: ty,
		}
		.push(ctx.cre)
	}

	/// A branch value fitted to the branches' type: wrapped as present when that type is `?T`
	/// and the value is a `T`, or none when there is no value.
	pub fn fit(
		ctx: &mut Ctx,
		ty: hir::TypeId,
		val: Option<hir::ExprId>,
		pos: Span,
	) -> Option<hir::ExprId> {
		let Some(inner) = Self::option_inner(ctx, ty) else {
			return val;
		};
		let Some(val) = val else {
			return Some(Self::none(ctx, ty, pos));
		};
		let val_ty = ctx.resolve_infer(ctx.cre.get(val).ety);
		Some(
			if val_ty == ctx.prims.ty_unit && inner != ctx.prims.ty_unit {
				Self::none(ctx, ty, pos)
			} else if val_ty != ty && val_ty != ctx.prims.ty_never {
				Self::some(ctx, ty, val)
			} else {
				val
			},
		)
	}

	/// The payload type of case `case` of the variant `ty`.
	pub fn payload(ctx: &Ctx, ty: hir::TypeId, case: u32) -> hir::TypeId {
		let krate = ctx.get_krate(ty.cid());
		let hir::TypeKind::ItemVariant { cases, .. } = krate.get(ty).kind else {
			unreachable!()
		};
		let id = krate.extra_get(cases).nth(case as usize).unwrap();
		let hir::Thing::Case(_, payload, _) = *krate.get(id) else {
			unreachable!()
		};
		payload
	}

	/// `V::Case(a, b)`
	pub fn construct(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ctor: hir::ExprId,
		case: u32,
		named: NamedArgs,
		pos: Span,
	) -> Status<hir::ExprId> {
		let ty = ctx.cre.get(ctor).ety;
		let payload_ty = Self::payload(ctx, ty, case);
		let args = named.order(ctx, sum, ty, pos)?;

		let fields: Vec<hir::TypeId> = match ctx.get(payload_ty).kind {
			hir::TypeKind::Tuple(rng) => ctx.get_krate(payload_ty.cid()).extra_get(rng).collect(),
			_ => vec![payload_ty],
		};
		if fields.len() != args.len() {
			ret_err!(
				sum,
				Message::error(
					FUNCTION_TAKES_X_ARGUMENTS_BUT_X_WERE_SUPPLIED
						.args(&[&fields.len().to_string(), &args.len().to_string()]),
					Label::new_pos(pos)
				)
			);
		}
		for (&field, &arg) in fields.iter().zip(&args) {
			let (arg_ty, arg_pos) = (ctx.cre.get(arg).ety, ctx.cre.get(arg).pos);
			TypeMatch::matches(ctx, sum, field, arg_ty, arg_pos, None)?;
		}

		let payload = if let [arg] = args[..]
			&& !matches!(ctx.get(payload_ty).kind, hir::TypeKind::Tuple(_))
		{
			arg
		} else {
			hir::Expr {
				kind: hir::ExprKind::CombinatedInit {
					kind: payload_ty,
					fields: ctx.cre.extra(&args),
				},
				category: ExprCategory::RValue,
				pos,
				ety: payload_ty,
			}
			.push(ctx.cre)
		};

		hir::Expr {
			kind: hir::ExprKind::VariantNew { case, payload },
			category: ExprCategory::RValue,
			pos,
			ety: ty,
		}
		.push_ok(ctx.cre)
	}
}
