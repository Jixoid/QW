// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast::{BinaryOp, Expr, ExprId, ExprKind, IdentSave, PushOkApi, Thing, ThingKind};
use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	msg::*,
	ret_err,
};
use qwc_lexer::WK;

use crate::{ExprParser, WordCheck, parse::Ctx};


/// Patterns are expressions of the tree, read with their own rules: `|` lists alternatives, and
/// no other operator than a range stands between values.
pub struct PattParser;

impl PattParser {
	/// `a | b | c`
	pub fn read(ctx: &mut Ctx) -> Status<ExprId> {
		let mut lhs = Self::read_one(ctx)?;
		while ctx.lex.peek(ctx.sum)?.kind() == WK::Pipe {
			let start = ctx.cre.get(lhs).pos;
			ctx.lex.bump(ctx.sum)?;
			let rhs = Self::read_one(ctx)?;
			lhs = Self::binary(ctx, start, BinaryOp::BitOr, lhs, rhs)?;
		}
		Success(lhs)
	}

	/// A pattern without alternatives, as before the `|` that ends the parameters of a closure.
	pub fn read_one(ctx: &mut Ctx) -> Status<ExprId> {
		let lhs = Self::read_part(ctx)?;
		let op = match ctx.lex.peek(ctx.sum)?.kind() {
			WK::Dot2 => BinaryOp::Range,
			WK::Dot2Eq => BinaryOp::RangeEq,
			_ => return Success(lhs),
		};
		let start = ctx.cre.get(lhs).pos;
		ctx.lex.bump(ctx.sum)?;
		let rhs = Self::read_part(ctx)?;
		Self::binary(ctx, start, op, lhs, rhs)
	}

	fn binary(ctx: &mut Ctx, start: Span, op: BinaryOp, lhs: ExprId, rhs: ExprId) -> Status<ExprId> {
		Expr {
			pos: ctx.lex.pos_extend(start),
			kind: ExprKind::Binary { op, lhs, rhs },
		}
		.push_ok(ctx.cre)
	}

	fn read_part(ctx: &mut Ctx) -> Status<ExprId> {
		let first = ctx.lex.peek(ctx.sum)?;
		let kind = match first.kind() {
			WK::Word | WK::SelfB => return Self::read_named(ctx),

			WK::Underscore
			| WK::Dot2
			| WK::True
			| WK::False
			| WK::Number
			| WK::NumberPoint
			| WK::String
			| WK::Sub => return ExprParser::read_literal(ctx),

			WK::ParenL => {
				ctx.lex.bump(ctx.sum)?;
				let (subs, comma) = Self::read_list(ctx, WK::ParenR)?;
				match subs[..] {
					[] => ExprKind::Unit,
					[sub] if !comma && !matches!(ctx.cre.get(sub).kind, ExprKind::Rest) => {
						return Success(sub);
					}
					_ => ExprKind::Tuple(ctx.cre.extra(&subs)),
				}
			}
			WK::BracketL => {
				ctx.lex.bump(ctx.sum)?;
				let (subs, _) = Self::read_list(ctx, WK::BracketR)?;
				ExprKind::Array(ctx.cre.extra(&subs))
			}

			_ => ret_err!(
				ctx.sum,
				Message::error(UNKNOWN_PATTERN, Label::new_pos(first))
			),
		};
		Expr {
			pos: ctx.lex.pos_extend(first),
			kind,
		}
		.push_ok(ctx.cre)
	}

	/// `name`, `Type::Case`, `Case(..)` and `Type { .. }`.
	fn read_named(ctx: &mut Ctx) -> Status<ExprId> {
		let start = ctx.lex.peek(ctx.sum)?;
		let name = ExprParser::read_path(ctx)?;
		let kind = match ctx.lex.peek(ctx.sum)?.kind() {
			WK::ParenL => {
				ctx.lex.bump(ctx.sum)?;
				let (subs, _) = Self::read_list(ctx, WK::ParenR)?;
				ExprKind::Call {
					callee: name,
					args: ctx.cre.extra(&subs),
				}
			}
			WK::BraceL => return Self::read_fields(ctx, start.into(), name),
			_ => return Success(name),
		};
		Expr {
			pos: ctx.lex.pos_extend(start),
			kind,
		}
		.push_ok(ctx.cre)
	}

	/// The patterns up to `end`, and whether a `,` follows the last one.
	fn read_list(ctx: &mut Ctx, end: WK) -> Status<(Vec<ExprId>, bool)> {
		let mut subs = vec![];
		loop {
			if ctx.lex.peek(ctx.sum)?.kind() == end {
				ctx.lex.bump(ctx.sum)?;
				return Success((subs, true));
			}
			subs.push(Self::read(ctx)?);
			match ctx.lex.get_k(ctx.sum)? {
				(k, _) if k == end => return Success((subs, false)),
				(WK::Comma, _) => {}
				(_, c) => c.panic_kind2(ctx.sum, WK::Comma, end)?,
			}
		}
	}

	/// `{ x, y: pattern, .. }` after the name of a type.
	fn read_fields(ctx: &mut Ctx, start: Span, lhs: ExprId) -> Status<ExprId> {
		let brace = ctx.lex.get(ctx.sum)?;
		let mut fields = vec![];
		let mut rest = None;
		loop {
			let word = ctx.lex.peek(ctx.sum)?;
			match word.kind() {
				WK::BraceR => {
					ctx.lex.bump(ctx.sum)?;
					break;
				}
				WK::Dot2 => {
					rest = Some(ExprParser::read_literal(ctx)?);
					if ctx.lex.peek(ctx.sum)?.kind() == WK::Comma {
						ctx.lex.bump(ctx.sum)?;
					}
					ctx.lex.get(ctx.sum)?.expect_kind(ctx.sum, WK::BraceR)?;
					break;
				}
				_ => {}
			}

			let name = ctx.lex.get(ctx.sum)?.ident(ctx.sum, ctx.sin, ctx.far)?;
			let sub = if ctx.lex.peek(ctx.sum)?.kind() == WK::Colon {
				ctx.lex.bump(ctx.sum)?;
				Self::read(ctx)?
			} else {
				Expr {
					pos: name.into(),
					kind: ExprKind::Nick(name),
				}
				.push(ctx.cre)
			};
			let field = Thing {
				kind: ThingKind::NamedExpr(name, sub),
				pos: ctx.lex.pos_extend(word),
			};
			fields.push(field.push(ctx.cre));

			match ctx.lex.get_k(ctx.sum)? {
				(WK::Comma, _) => {}
				(WK::BraceR, _) => break,
				(_, c) => c.panic_kind2(ctx.sum, WK::Comma, WK::BraceR)?,
			}
		}

		Expr {
			pos: ctx.lex.pos_extend(start),
			kind: ExprKind::FieldCreate {
				lhs,
				fields: ctx.cre.extra(&fields),
				rest,
				brace_span: ctx.lex.pos_extend(brace),
			},
		}
		.push_ok(ctx.cre)
	}
}
