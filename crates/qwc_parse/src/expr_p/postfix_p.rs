// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast::{Expr, ExprId, ExprKind, IdentSave, PushOkApi, Thing, ThingKind};
use qwc_diagnostic::{
	ret_err, Label, Message,
	Status::{self, Success},
	Span,
	msg::*,
};
use qwc_lexer::WK;

use crate::{
	Ctx, ExprParser, TypeParser, WordCheck, ctx,
	expr_p::{ExprRestriction, literal_p, postfix_p},
};


// Postfix
pub fn post_scope_spec(
	ctx: &mut Ctx,
	start: Span,
	lhs: ExprId,
	rest: ExprRestriction,
) -> Status<ExprId> {
	ctx.lex.get(ctx.sum)?;

	match ctx.lex.peek(ctx.sum)?.kind() {
		WK::Lt => post_specialize(ctx, start, lhs, rest),
		_ => post_scope(ctx, start, lhs, rest),
	}
}


pub fn post_member(
	ctx: &mut Ctx,
	start: Span,
	lhs: ExprId,
	rest: ExprRestriction,
) -> Status<ExprId> {
	ctx!(ctx => cre, sin, far, lex, sum, side);
	lex.get(sum)?;

	// Postfix deref `x.^` and ref `x.&` / `x.&uniq` / `x.&{a, uniq b}`
	match lex.peek(sum)?.kind() {
		WK::Caret => {
			lex.bump(sum)?;
			return Expr {
				pos: lex.pos_extend(start),
				kind: ExprKind::Unary {
					op: qwc_ast::UnaryOp::Deref,
					val: lhs,
				},
			}
			.push_ok(cre);
		}
		WK::Amp => {
			lex.bump(sum)?;
			let (ism, poly_mut, view) =
				if lex.peek(sum)?.kind() == WK::BraceL && !rest.contains(ExprRestriction::NO_FIELD_INIT) {
					(
						false,
						false,
						Some(TypeParser::read_view_fields(ctx!(
							cre, sin, far, lex, sum, side
						))?),
					)
				} else if lex.peek(sum)?.kind() == WK::Question && lex.peek2(sum)?.kind() == WK::Uniq {
					lex.bump(sum)?;
					lex.bump(sum)?;
					(false, true, None)
				} else if lex.peek(sum)?.kind() == WK::Uniq {
					lex.bump(sum)?;
					(true, false, None)
				} else {
					(false, false, None)
				};
			return Expr {
				pos: lex.pos_extend(start),
				kind: ExprKind::Unary {
					op: qwc_ast::UnaryOp::Ref {
						ism,
						poly_mut,
						view,
					},
					val: lhs,
				},
			}
			.push_ok(cre);
		}
		WK::Colon => {
			lex.bump(sum)?;
			let name = lex.get(sum)?.ident(sum, sin, far)?;
			return Expr {
				pos: lex.pos_extend(start),
				kind: ExprKind::Prop { target: lhs, name },
			}
			.push_ok(cre);
		}
		// `t.0`; the lexer gives the rest of `t.0.1` as one number
		WK::Number | WK::NumberPoint => {
			let mut chain = vec![lhs];
			for name in lex.get(sum)?.number_idents(sin, far) {
				let nick = Expr {
					pos: name.into(),
					kind: ExprKind::Nick(name),
				};
				chain.push(nick.push(cre));
			}
			return Expr {
				pos: lex.pos_extend(start),
				kind: ExprKind::Member(cre.extra(&chain)),
			}
			.push_ok(cre);
		}
		_ => {}
	}

	let sub = literal_p::pre_nick_no_field_init(ctx!(cre, sin, far, lex, sum, side))?;

	let rng = cre.extra(&[lhs, sub]);

	// Post
	let this = Expr {
		pos: lex.pos_extend(start),
		kind: ExprKind::Member(rng),
	}
	.push(cre);

	// `text.parse::<i32>`: the type arguments of a method.
	if let (WK::Colon2, c) = lex.peek_k(sum)? {
		lex.bump(sum)?;
		lex.split_token(sum)?;
		if lex.peek(sum)?.kind() != WK::Lt {
			ret_err!(
				sum,
				Message::error(CANNOT_FIELD_ACCESS_AFTER_MEMBER, Label::new_pos(c))
			);
		}
		let ctx = ctx!(cre, sin, far, lex, sum, side);
		return post_specialize(ctx, start, this, ExprRestriction::NO_FIELD_INIT);
	}
	Success(this)
}

pub fn post_scope(
	ctx: &mut Ctx,
	start: Span,
	lhs: ExprId,
	rest: ExprRestriction,
) -> Status<ExprId> {
	ctx!(ctx => cre, sin, far, lex, sum, side);
	lex.peek(sum)?;

	let rng = {
		let sub = literal_p::pre_nick_no_field_init(ctx!(cre, sin, far, lex, sum, side))?;

		let mut ctn = vec![lhs, sub];

		loop {
			if lex.peek(sum)?.kind() == WK::Colon2 {
				lex.bump(sum)?;
				lex.split_token(sum)?;

				if lex.peek(sum)?.kind() == WK::Lt {
					let rng = cre.extra(&ctn);

					let this = Expr {
						pos: lex.pos_extend(start),
						kind: ExprKind::Path(rng),
					}
					.push(ctx.cre);

					return post_specialize(ctx, start, this, rest);
				}

				ctn.push(literal_p::pre_nick_no_field_init(ctx!(
					cre, sin, far, lex, sum, side
				))?);
			} else {
				break;
			}
		}

		cre.extra(&ctn)
	};


	// Post
	let this = Expr {
		pos: lex.pos_extend(start),
		kind: ExprKind::Path(rng),
	}
	.push(cre);

	if !rest.contains(ExprRestriction::NO_FIELD_INIT) && lex.peek(sum)?.kind() == WK::BraceL {
		postfix_p::post_field_create(ctx, start, this)
	} else {
		Success(this)
	}
}


pub fn post_specialize(
	ctx: &mut Ctx,
	start: Span,
	lhs: ExprId,
	rest: ExprRestriction,
) -> Status<ExprId> {
	ctx!(ctx => cre, sin, far, lex, sum, side);
	lex.get(sum)?;

	let args = TypeParser::read_spec_args(ctx!(cre, sin, far, lex, sum, side))?;


	// Post
	let this = Expr {
		pos: lex.pos_extend(start),
		kind: ExprKind::Spec { callee: lhs, args },
	}
	.push(cre);

	if !rest.contains(ExprRestriction::NO_FIELD_INIT) && lex.peek(sum)?.kind() == WK::BraceL {
		postfix_p::post_field_create(ctx, start, this)
	} else {
		Success(this)
	}
}


// FieldCreate
pub fn post_field_create(ctx: &mut Ctx, start: Span, lhs: ExprId) -> Status<ExprId> {
	ctx!(ctx => cre, sin, far, lex, sum, side);
	let s = lex.get(sum)?;

	let mut rest = None;
	let fields = {
		let mut vec = vec![];

		loop {
			let start = lex.peek(sum)?;
			match start.kind() {
				WK::BraceR => {
					lex.bump(sum)?;
					break;
				}
				WK::Dot2 => {
					lex.bump(sum)?;
					rest = Some(ExprParser::read_expr(ctx!(cre, sin, far, lex, sum, side))?);
					if lex.peek(sum)?.kind() == WK::Comma {
						lex.bump(sum)?;
					}
					lex.get(sum)?.expect_kind(sum, WK::BraceR)?;
					break;
				}
				_ => {}
			}

			let name = lex.get(sum)?.ident(sum, sin, far)?;
			let expr = if lex.peek(sum)?.kind() == WK::Colon {
				lex.bump(sum)?;
				ExprParser::read_expr(ctx!(cre, sin, far, lex, sum, side))?
			} else {
				Expr {
					pos: name.into(),
					kind: ExprKind::Nick(name),
				}
				.push(cre)
			};

			vec.push(
				Thing {
					kind: ThingKind::NamedExpr(name, expr),
					pos: lex.pos_extend(start),
				}
				.push(cre),
			);

			match lex.get_k(sum)? {
				(WK::Comma, _) => continue,
				(WK::BraceR, _) => break,

				(_, c) => c.panic_kind2(sum, WK::Comma, WK::BraceR)?,
			}
		}

		cre.extra(&vec)
	};


	// Post
	Expr {
		pos: lex.pos_extend(start),
		kind: ExprKind::FieldCreate {
			lhs,
			fields,
			rest,
			brace_span: lex.pos_extend(s),
		},
	}
	.push_ok(cre)
}


// Cast
pub fn post_cast(ctx: &mut Ctx, start: Span, lhs: ExprId) -> Status<ExprId> {
	ctx.lex.get(ctx.sum)?; // consume 'as'
	let kind = TypeParser::read_type(ctx)?;

	Expr {
		pos: ctx.lex.pos_extend(start),
		kind: ExprKind::Cast { expr: lhs, kind },
	}
	.push_ok(ctx.cre)
}
