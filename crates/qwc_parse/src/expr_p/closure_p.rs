// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast::{Expr, ExprId, ExprKind, PushOkApi};
use qwc_diagnostic::Status;
use qwc_lexer::WK;

use crate::{Ctx, ExprParser, PattParser, TypeParser, ctx, meta_p::WordCheck};
use super::ExprRestriction;


/// `|a, b: T| expr` or `|a| -> R { .. }`, either after `move`.
pub fn pre_closure(ctx: &mut Ctx, rest: ExprRestriction) -> Status<ExprId> {
	ctx!(ctx => cre, sin, far, lex, sum, side);
	let start = lex.get(sum)?;
	let by_move = start.kind() == WK::Move;
	let open = if by_move { lex.get(sum)? } else { start };
	if !matches!(open.kind(), WK::Pipe | WK::Pipe2) {
		open.panic_kind(sum, WK::Pipe)?;
	}

	let mut params = vec![];
	while open.kind() == WK::Pipe {
		if lex.peek(sum)?.kind() == WK::Pipe {
			lex.bump(sum)?;
			break;
		}

		let word = lex.peek(sum)?;
		let item = PattParser::read_patt(ctx!(cre, sin, far, lex, sum, side))?;
		let kind = if lex.peek(sum)?.kind() == WK::Colon {
			lex.bump(sum)?;
			Some(TypeParser::read_type(ctx!(cre, sin, far, lex, sum, side))?)
		} else {
			None
		};
		let param = Expr {
			pos: lex.pos_extend(word),
			kind: ExprKind::Let {
				item,
				kind,
				init: None,
				ism: false,
			},
		};
		params.push(param.push(cre));

		match lex.get_k(sum)? {
			(WK::Pipe, _) => break,
			(WK::Comma, _) => continue,

			(_, c) => c.panic_kind2(sum, WK::Comma, WK::Pipe)?,
		}
	}

	let (ret, body) = if lex.peek(sum)?.kind() == WK::ArrowRight {
		lex.bump(sum)?;
		let ret = TypeParser::read_type(ctx!(cre, sin, far, lex, sum, side))?;
		let body = ExprParser::pre_block(ctx!(cre, sin, far, lex, sum, side))?;
		(Some(ret), body)
	} else {
		let body = ExprParser::rest_read_expr(ctx!(cre, sin, far, lex, sum, side), rest)?;
		(None, body)
	};


	// Post
	Expr {
		pos: lex.pos_extend(start),
		kind: ExprKind::Closure {
			params: cre.extra(&params),
			ret,
			body,
			by_move,
		},
	}
	.push_ok(cre)
}
