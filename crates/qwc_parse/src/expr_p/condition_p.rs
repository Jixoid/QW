// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast::{Expr, ExprId, ExprKind, PushOkApi, Thing, ThingKind};
use qwc_diagnostic::Status;
use qwc_lexer::WK;

use crate::{ExprParser, PattParser, WordCheck, ctx, expr_p::ExprRestriction, parse::Ctx};


// Condition
pub fn pre_if(ctx: &mut Ctx) -> Status<ExprId> {
	ctx!(ctx => cre, sin, far, lex, sum, side);
	let start = lex.get(sum)?;

	let cond = ExprParser::read_cond(ctx!(cre, sin, far, lex, sum, side))?;

	let then = ExprParser::pre_block(ctx!(cre, sin, far, lex, sum, side))?;

	let elsb = match lex.peek_k(sum)? {
		(WK::Else, _) => {
			lex.bump(sum)?;
			let ctx = ctx!(cre, sin, far, lex, sum, side);
			Some(match ctx.lex.peek_k(ctx.sum)? {
				(WK::If, _) => pre_if(ctx)?,
				_ => ExprParser::pre_block(ctx)?,
			})
		}
		_ => None,
	};


	// Post
	Expr {
		pos: lex.pos_extend(start),
		kind: ExprKind::If { cond, then, elsb },
	}
	.push_ok(cre)
}

/// `let pattern = init`; the value ends before the `&&` that follows it.
pub fn pre_let_cond(ctx: &mut Ctx, rest: ExprRestriction) -> Status<ExprId> {
	let start = ctx.lex.get(ctx.sum)?;
	let patt = PattParser::read(ctx)?;
	ctx.lex.get(ctx.sum)?.expect_kind(ctx.sum, WK::Eq)?;
	let init = ExprParser::rest_read_expr_sub(ctx, rest - ExprRestriction::LET, 25)?;

	Expr {
		pos: ctx.lex.pos_extend(start),
		kind: ExprKind::LetCond { patt, init },
	}
	.push_ok(ctx.cre)
}

pub fn pre_match(ctx: &mut Ctx) -> Status<ExprId> {
	ctx!(ctx => cre, sin, far, lex, sum, side);
	let start = lex.get(sum)?;

	let cond = ExprParser::rest_read_expr(
		ctx!(cre, sin, far, lex, sum, side),
		ExprRestriction::NO_FIELD_INIT,
	)?;

	let arms = {
		lex.get(sum)?.expect_kind(sum, WK::BraceL)?;

		let mut arm_ids = vec![];

		loop {
			if lex.peek(sum)?.kind() == WK::BraceR {
				lex.bump(sum)?;
				break;
			}

			let start = lex.peek(sum)?;

			let pat = PattParser::read(ctx!(cre, sin, far, lex, sum, side))?;
			let guard = if lex.peek(sum)?.kind() == WK::If {
				lex.bump(sum)?;
				let inner = ctx!(cre, sin, far, lex, sum, side);
				Some(ExprParser::rest_read_expr(inner, ExprRestriction::LET)?)
			} else {
				None
			};
			lex.get(sum)?.expect_kind(sum, WK::FatArrow)?;
			let body = match lex.peek(sum)?.kind() {
				WK::BraceL => {
					let inner = ctx!(cre, sin, far, lex, sum, side);
					ExprParser::rest_read_expr(inner, ExprRestriction::STATEMENT)?
				}
				_ => ExprParser::read_expr(ctx!(cre, sin, far, lex, sum, side))?,
			};

			arm_ids.push(
				Thing {
					kind: ThingKind::MatchArm(pat, guard, body),
					pos: lex.pos_extend(start),
				}
				.push(cre),
			);

			match lex.peek_k(sum)? {
				(WK::BraceR, _) => {
					lex.bump(sum)?;
					break;
				}
				(WK::Comma, _) => {
					lex.bump(sum)?;
				}

				// A block ends its arm.
				_ if matches!(cre.get(body).kind, ExprKind::Block { .. }) => {}

				(_, c) => c.panic_kind2(sum, WK::BraceR, WK::Comma)?,
			}
		}

		cre.extra(&arm_ids)
	};


	// Post
	Expr {
		pos: lex.pos_extend(start),
		kind: ExprKind::Match { cond, arms },
	}
	.push_ok(cre)
}
