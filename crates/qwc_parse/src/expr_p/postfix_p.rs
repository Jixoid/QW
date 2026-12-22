// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast::{AnyRng, Expr, ExprId, ExprKind, IdentSave, PushOkApi, Thing, ThingKind};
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
			let (ism, poly_mut, view) = if lex.peek(sum)?.kind() == WK::BraceL
				&& !rest.contains(ExprRestriction::NO_FIELD_INIT)
			{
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
		_ => {}
	}

	let sub = literal_p::pre_nick_no_field_init(ctx!(cre, sin, far, lex, sum, side))?;

	if let (WK::Colon2, c) = lex.peek_k(sum)? {
		ret_err!(
			sum,
			Message::error(CANNOT_FIELD_ACCESS_AFTER_MEMBER, Label::new_pos(c))
		);
	}

	let rng = cre.extra(&[lhs, sub]);

	// Post
	Expr {
		pos: lex.pos_extend(start),
		kind: ExprKind::Member(rng),
	}
	.push_ok(cre)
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

	lex.split_token(sum)?;
	let args = if lex.peek(sum)?.kind() == WK::Gt {
		lex.bump(sum)?;
		AnyRng::empty()
	} else {
		let mut args = vec![];

		loop {
			let arg = match lex.peek_k(sum)? {
				(WK::String | WK::Number | WK::BraceL, _) => {
					ExprParser::read_expr(ctx!(cre, sin, far, lex, sum, side))?.to_any()
				}

				_ => TypeParser::read_type(ctx!(cre, sin, far, lex, sum, side))?.to_any(),
			};

			args.push(arg);

			lex.split_token(sum)?;

			match lex.get_k(sum)? {
				(WK::Comma, _) => {
					lex.split_token(sum)?;
					if lex.peek(sum)?.kind() == WK::Gt {
						lex.bump(sum)?;
						break;
					}
				}

				(WK::Gt, _) => break,

				(_, c) => c.panic_kind2(sum, WK::Comma, WK::Gt)?,
			}
		}

		cre.extra_any(&args)
	};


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

	let fields = {
		let mut vec = vec![];

		loop {
			if lex.peek(sum)?.kind() == WK::BraceR {
				lex.bump(sum)?;
				break;
			}

			let start = lex.peek(sum)?;

			let name = lex.get(sum)?.ident(sum, sin, far)?;
			lex.get(sum)?.expect_kind(sum, WK::Colon)?;
			let expr = ExprParser::read_expr(ctx!(cre, sin, far, lex, sum, side))?;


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
