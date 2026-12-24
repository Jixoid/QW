// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use bitflags::bitflags;
use qwc_ast::{Expr, ExprId, ExprKind, PushOkApi};
use qwc_diagnostic::{
	ret_err, Label, Message,
	Status::{self, Success},
	msg::*,
};
use qwc_lexer::WK;

use crate::{expr_p::helper::BinOp, parse::Ctx};

mod block_p;
mod closure_p;
mod condition_p;
mod helper;
mod literal_p;
mod loop_p;
mod operator_p;
mod postfix_p;
mod route_p;


bitflags! {
	#[derive(Copy, Clone)]
	pub struct ExprRestriction: u8 {
		const NO_FIELD_INIT = 1;
		/// A `[` after the expression starts what follows, as in `&:1 [T]`.
		const NO_INDEX = 2;
		/// A `>` closes the list the expression is in, as in `f::<40>()`.
		const NO_GT = 4;
		/// The expression is a statement: its block ends it, unless `.`, `::`, `!!`, `?` or `as`
		/// follows.
		const STATEMENT = 8;
		/// `let pattern = value` may stand here, as a condition.
		const LET = 16;
	}
}


pub struct ExprParser;

impl ExprParser {
	pub fn read_expr(ctx: &mut Ctx) -> Status<ExprId> {
		Self::read_expr_sub(ctx, 0)
	}

	pub fn rest_read_expr(ctx: &mut Ctx, rest: ExprRestriction) -> Status<ExprId> {
		Self::rest_read_expr_sub(ctx, rest, 0)
	}


	/// `if` and `while` conditions.
	pub fn read_cond(ctx: &mut Ctx) -> Status<ExprId> {
		Self::rest_read_expr(ctx, ExprRestriction::NO_FIELD_INIT | ExprRestriction::LET)
	}

	/// A literal with its sign, `_` or `..`.
	pub fn read_literal(ctx: &mut Ctx) -> Status<ExprId> {
		Self::rest_read_expr_sub(ctx, ExprRestriction::NO_FIELD_INIT, 85)
	}

	/// `a::b::<T>::c`
	pub fn read_path(ctx: &mut Ctx) -> Status<ExprId> {
		let start = ctx.lex.peek(ctx.sum)?;
		let rest = ExprRestriction::NO_FIELD_INIT;
		let mut lhs = match start.kind() {
			WK::SelfB => literal_p::pre_self_big(ctx, rest)?,
			_ => literal_p::pre_nick_no_field_init(ctx)?,
		};
		while ctx.lex.peek(ctx.sum)?.kind() == WK::Colon2 {
			lhs = postfix_p::post_scope_spec(ctx, start.into(), lhs, rest)?;
		}
		Success(lhs)
	}


	fn read_expr_sub(ctx: &mut Ctx, min_bp: u8) -> Status<ExprId> {
		Self::rest_read_expr_sub(ctx, ExprRestriction::empty(), min_bp)
	}

	fn rest_read_expr_sub(ctx: &mut Ctx, rest: ExprRestriction, min_bp: u8) -> Status<ExprId> {
		// Starter / Pre Unary
		let first = ctx.lex.peek(ctx.sum)?.kind();
		let mut lhs = match first {
			// Literal
			WK::SelfB => literal_p::pre_self_big(ctx, rest)?,
			WK::SelfS => literal_p::pre_self_small(ctx)?,

			WK::Word => {
				if rest.contains(ExprRestriction::NO_FIELD_INIT) {
					literal_p::pre_nick_no_field_init(ctx)?
				} else {
					literal_p::pre_nick(ctx)?
				}
			}

			WK::True | WK::False => literal_p::pre_bool(ctx)?,
			WK::Underscore => literal_p::pre_wildcard(ctx)?,
			WK::Dot2 => literal_p::pre_rest(ctx)?,
			WK::Number => literal_p::pre_number(ctx)?,
			WK::String => literal_p::pre_string(ctx)?,
			WK::NumberPoint => literal_p::pre_number_point(ctx)?,

			WK::ParenL => literal_p::pre_tuple(ctx)?,
			WK::BracketL => literal_p::pre_propagate(ctx)?,

			// Block
			WK::BraceL | WK::Backtick => Self::pre_block(ctx)?,

			WK::Unsafe => block_p::pre_unsafe(ctx)?,
			WK::Relaxed => block_p::pre_relaxed(ctx)?,
			WK::Volatile => block_p::pre_volatile(ctx)?,

			WK::Let if rest.contains(ExprRestriction::LET) => condition_p::pre_let_cond(ctx, rest)?,
			WK::Let | WK::Var => block_p::pre_let(ctx)?,

			// Loop
			WK::Loop => loop_p::pre_loop(ctx)?,
			WK::While => loop_p::pre_while(ctx)?,
			WK::For => loop_p::pre_for(ctx)?,

			// Route
			WK::Ret => route_p::pre_ret(ctx)?,
			WK::Break => route_p::pre_break(ctx)?,
			WK::Continue => route_p::pre_continue(ctx)?,

			// Condition
			WK::If => condition_p::pre_if(ctx)?,
			WK::Match => condition_p::pre_match(ctx)?,

			// Closure
			WK::Pipe | WK::Pipe2 | WK::Move => closure_p::pre_closure(ctx, rest)?,

			// Operator
			WK::Sub | WK::Add | WK::Bang => operator_p::pre_unary(ctx, rest)?,

			// Type-as-expression (e.g. `&[T]::from_raw(...)`, `&uniq [T]::from_raw(...)`)
			WK::Amp => {
				let start = ctx.lex.get(ctx.sum)?;
				let ism = if ctx.lex.peek(ctx.sum)?.kind() == WK::Uniq {
					ctx.lex.bump(ctx.sum)?;
					true
				} else {
					false
				};
				let inner = crate::TypeParser::read_slice_type(ctx)?;
				let ty = qwc_ast::Type {
					pos: ctx.lex.pos_extend(start),
					kind: qwc_ast::TypeKind::Ref {
						kind: inner,
						ism,
						poly_mut: false,
						addrspace: None,
						lifetime: qwc_ast::Lifetime::Elided,
						view: None,
					},
				}
				.push(ctx.cre);
				Expr {
					pos: ctx.lex.pos_extend(start),
					kind: ExprKind::TypeExpr(ty),
				}
				.push(ctx.cre)
			}

			_ => ret_err!(
				ctx.sum,
				Message::error(EXPECTED_IDENTIFIER, Label::new_pos(ctx.lex.get(ctx.sum)?))
			),
		};

		let paren = first == WK::ParenL;
		let blok = rest.contains(ExprRestriction::STATEMENT) && !paren;
		let blok = (blok && ctx.cre.get(lhs).is_like_blok()).then_some(lhs);
		let mut rest = rest - ExprRestriction::STATEMENT;

		// Post Unary
		loop {
			let start = ctx.cre.get(lhs).pos;

			lhs = match ctx.lex.peek(ctx.sum)?.kind() {
				WK::ParenL | WK::BracketL if blok == Some(lhs) => break,

				// Access
				WK::Dot => postfix_p::post_member(ctx, start, lhs, rest)?,

				WK::Colon2 => postfix_p::post_scope_spec(ctx, start, lhs, rest)?,

				// Operator
				WK::Question if ctx.lex.peek2(ctx.sum)?.kind() == WK::Uniq => break,
				WK::Bang2 | WK::Question => operator_p::post_unary(ctx, start, lhs)?,

				// Call & Index
				WK::ParenL => operator_p::post_call(ctx, start, lhs)?,
				WK::BracketL if !rest.contains(ExprRestriction::NO_INDEX) => {
					operator_p::post_index(ctx, start, lhs)?
				}

				// Cast
				WK::As => postfix_p::post_cast(ctx, start, lhs)?,

				_ => break,
			}
		}

		if blok == Some(lhs) {
			return Success(lhs);
		}

		// Binary
		loop {
			let start = ctx.cre.get(lhs).pos;

			let op_tok = ctx.lex.peek(ctx.sum)?;
			let closes = matches!(op_tok.kind(), WK::Gt | WK::Gt2 | WK::GtEq | WK::Gt2Eq);
			if closes && rest.contains(ExprRestriction::NO_GT) {
				break;
			}

			let (_, r_bp) = match helper::get_infix_bp(op_tok.kind()) {
				Some((l, r)) if l >= min_bp => {
					ctx.lex.bump(ctx.sum)?;
					(l, r)
				}
				_ => break,
			};

			if op_tok.kind() != WK::Amp2 {
				rest -= ExprRestriction::LET;
			}
			let rhs = Self::rest_read_expr_sub(ctx, rest, r_bp)?;

			let kind = match helper::parse_binary_op(op_tok.kind()) {
				BinOp::Bin(op) => ExprKind::Binary { op, lhs, rhs },
				BinOp::AssignOp(op) => ExprKind::AssignOp {
					op,
					lhs,
					rhs,
					op_span: op_tok.into(),
				},

				BinOp::Assign => ExprKind::Assign {
					lhs,
					rhs,
					op_span: op_tok.into(),
				},
				BinOp::Exchange => ExprKind::Exchange { lhs, rhs },
				BinOp::Else => ExprKind::Else { lhs, rhs },
			};

			lhs = Expr {
				pos: ctx.lex.pos_extend(start),
				kind,
			}
			.push(ctx.cre);
		}

		Success(lhs)
	}
}
