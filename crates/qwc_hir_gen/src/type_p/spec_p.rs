// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use itertools::Itertools;
use qwc_ast as ast;
use qwc_hir as hir;
use qwc_diagnostic::{Label, Message, Status, Summary, msg::*, ret_err};

use crate::{Ctx, Specialization, TypeLow};


pub fn low_specialize(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Type,
	base: ast::TypeId,
	args: ast::AnyRng,
) -> Status<hir::TypeId> {
	let base = TypeLow::low(ctx, sum, base)?;

	let hir::TypeKind::GenericRaw { generic, kind } = ctx.get(base).kind else {
		ret_err!(
			sum,
			Message::error(
				TYPE_X_DOES_NOT_HAVE_A_GENERIC.args(&[&ctx.type_name(sum, base)]),
				Label::new_pos(it.pos)
			)
		)
	};

	let hir::ItemKind::GenericNS {
		args: generic_trait,
		..
	} = ctx.get(generic).kind
	else {
		panic!()
	};

	let expected = ctx.extra_get(generic_trait).collect_vec();
	let received = ctx.src.extra_any_get(args).collect_vec();

	if expected.len() != received.len() {
		ret_err!(
			sum,
			Message::error(
				FUNCTION_TAKES_X_ARGUMENTS_BUT_X_WERE_SUPPLIED
					.args(&[&expected.len().to_string(), &received.len().to_string(),]),
				Label::new_pos(it.pos)
			)
		)
	}

	let spec = Specialization::spec_type(ctx, sum, &expected, &received, generic, kind)?;

	Status::Success(spec)
}
