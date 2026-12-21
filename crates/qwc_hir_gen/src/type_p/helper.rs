// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast::{self as ast, Attribute};
use qwc_diagnostic::{Label, Message, Status, Summary, msg::*, ret_err};
use qwc_hir::{self as hir, TypeAttr};

use crate::Ctx;


pub fn low_defpath(ctx: &mut Ctx, path: ast::DefPathId) -> hir::DefPathId {
	match *ctx.src.get(path) {
		ast::DefPath::Root(name) => ctx.cre.push(hir::DefPath::Root(name)),
		ast::DefPath::Path { base, name } => {
			let base = low_defpath(ctx, base);
			ctx.cre.push(hir::DefPath::Path { base, name })
		}
		ast::DefPath::Impl(base) => low_defpath(ctx, base),
		ast::DefPath::Generic(base) => low_defpath(ctx, base),
		ast::DefPath::Use(base) => low_defpath(ctx, base),
	}
}

/// `![layout: scalar | std430 | std140]`, `![matrix: row_major | column_major]`, and `![linear]`
/// of a type; other attributes are left to the item.
pub fn read_layout(
	ctx: &Ctx,
	sum: &mut Summary,
	attrs: Option<&Vec<Attribute>>,
) -> Status<TypeAttr> {
	let mut attr = TypeAttr::empty();
	for a in attrs.into_iter().flatten() {
		let key = a.ident;
		let name = ctx.sin.str(key.sid());
		if name == "linear" {
			if !matches!(a.kind, ast::AttrKind::One()) {
				ret_err!(
					sum,
					Message::error(
						ATTRIBUTE_X_EXPECTS_X.args(&[name, "no arguments: `![linear]`"]),
						Label::new_pos(key)
					)
				);
			}
			if attr.contains(TypeAttr::Linear) {
				ret_err!(
					sum,
					Message::error(DUPLICATE_ATTRIBUTE, Label::new(key, DEFINED_HERE))
						+ ONLY_ONE_DEFINITION_REMAIN
				);
			}
			attr |= TypeAttr::Linear;
			continue;
		}
		if !matches!(name, "layout" | "matrix") {
			continue;
		}
		let ast::AttrKind::Bin(val) = a.kind else {
			ret_err!(
				sum,
				Message::error(
					ATTRIBUTE_X_EXPECTS_X.args(&[name, "a name: `![layout: std430]`"]),
					Label::new_pos(key)
				)
			);
		};
		attr |= match (name, val.str(ctx.far)) {
			("layout", "scalar") => TypeAttr::LayoutScalar,
			("layout", "std430") => TypeAttr::LayoutStd430,
			("layout", "std140") => TypeAttr::LayoutStd140,
			("matrix", "row_major") => TypeAttr::RowMajor,
			("matrix", "column_major") => TypeAttr::empty(),
			(k, v) => ret_err!(
				sum,
				Message::error(
					UNKNOWN_ATTRIBUTE.args(&[&format!("{k}: {v}")]),
					Label::new_pos(val)
				)
			),
		};
	}
	Status::Success(attr)
}

pub fn read_attrs(
	ctx: &mut Ctx,
	sum: &mut Summary,
	attrs: Option<&Vec<Attribute>>,
) -> Status<TypeAttr> {
	let mut attr = TypeAttr::empty();

	if let Some(attrs) = attrs {
		for key in attrs {
			let key = key.ident;

			match () {
				// C
				_ if key.sid() == ctx.sin.sid_c() => {
					if attr.contains(TypeAttr::C) {
						ret_err!(
							sum,
							Message::error(DUPLICATE_ATTRIBUTE, Label::new(key, DEFINED_HERE))
              //+ Label::new(pos, FIRST_DEFINITION_HERE)
              + ONLY_ONE_DEFINITION_REMAIN
						);
					};
					attr |= TypeAttr::C;
				}

				_ => ret_err!(
					sum,
					Message::error(
						UNKNOWN_ATTRIBUTE.args(&[key.str(ctx.far)]),
						Label::new_pos(key)
					)
				),
			}
		}
	}

	Status::Success(attr)
}
