// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast as ast;
use qwc_diagnostic::{Label, Message, Span, Status, Summary, msg::*, ret_err, send_err};
use qwc_hir::{self as hir, PushOkApi, TypeAttr};
use qwc_string_interner::Sid;
use rustc_hash::FxHashMap;

use crate::{Ctx, Privacy, TypeLow};


// Combinated
pub fn low_struct(ctx: &mut Ctx, sum: &mut Summary, vars: ast::ThingRng) -> Status<hir::ThingRng> {
	let vars = {
		let mut ctn = vec![];
		let mut names: FxHashMap<Sid, Span> = FxHashMap::default();

		for id in ctx.src.extra_get(vars) {
			let ast::ThingKind::NamedTypeVis(name, vis, kind) = ctx.src.get(id).kind else {
				send_err!(
					sum,
					Message::error(
						IT_CAN_NOT_BE_DEFINED_WITHIN_X,
						Label::new_pos(ctx.src.get(id).pos)
					)
				);
				continue;
			};

			// Check
			if let Some(first) = names.insert(name.sid(), name.into()) {
				ret_err!(
					sum,
					Message::error(
						DUPLICATE_IDENTIFIER,
						Label::new(name, CONFLICTING_DEFINITION)
					) + Label::new(first, FIRST_DEFINITION_HERE)
				);
			}
			let id = TypeLow::low(ctx, sum, kind)?;
			let lay = ctx.get(id).layout;

			if lay.is_dynamic() {
				ret_err!(
					sum,
					Message::error(
						DST_TYPES_CANNOT_EXIST_IN_X.args(&["struct"]),
						Label::new_pos(name)
					)
				);
			}
			if TypeLow::contains_vscale(ctx, id) {
				ret_err!(
					sum,
					Message::error(
						VSCALE_CANNOT_EXIST_IN_X.args(&["a struct field"]),
						Label::new_pos(name)
					)
				);
			}

			let id = ctx.cre.push(hir::Thing::NamedType(name.sid(), id));
			ctx.cre.set_pos(id.to_any(), name.into());
			Privacy::note(ctx, id.to_any(), vis);
			ctn.push(id);
		}

		ctx.cre.extra(&ctn)
	};

	Status::Success(vars)
}

pub fn low_tuple(ctx: &mut Ctx, sum: &mut Summary, vars: ast::TypeRng) -> Status<hir::TypeRng> {
	let vars = {
		let mut ctn = vec![];

		for id in ctx.src.extra_get(vars) {
			// Check
			let pos = ctx.src.get(id).pos;
			let id = TypeLow::low(ctx, sum, id)?;
			let lay = ctx.get(id).layout;

			if lay.is_dynamic() {
				ret_err!(
					sum,
					Message::error(
						DST_TYPES_CANNOT_EXIST_IN_X.args(&["tuple"]),
						Label::new_pos(pos)
					)
				)
			}
			if TypeLow::contains_vscale(ctx, id) {
				ret_err!(
					sum,
					Message::error(
						VSCALE_CANNOT_EXIST_IN_X.args(&["a tuple"]),
						Label::new_pos(pos)
					)
				);
			}

			ctn.push(id);
		}

		ctx.cre.extra(&ctn)
	};

	Status::Success(vars)
}


pub fn low_tuple_anon(ctx: &mut Ctx, sum: &mut Summary, rng: ast::TypeRng) -> Status<hir::TypeId> {
	let elem_ids = {
		let mut ctn = vec![];

		for id in ctx.src.extra_get(rng) {
			let pos = ctx.src.get(id).pos;
			let elem_ty = TypeLow::low(ctx, sum, id)?;
			if TypeLow::contains_vscale(ctx, elem_ty) {
				ret_err!(
					sum,
					Message::error(
						VSCALE_CANNOT_EXIST_IN_X.args(&["a tuple"]),
						Label::new_pos(pos)
					)
				);
			}
			ctn.push(elem_ty);
		}

		ctx.cre.extra(&ctn)
	};


	// Post
	hir::Type {
		kind: hir::TypeKind::Tuple(elem_ids),
		layout: hir::Layout::STATIC,
		attr: TypeAttr::empty(),
	}
	.push_ok(ctx.cre)
}
