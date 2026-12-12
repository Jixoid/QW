// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast::{
	Field, FieldId, FieldKind, IdentSave, PropAccessor, PushOkApi, Rng, Thing, ThingKind, Type,
	TypeKind, Visibility,
};
use qwc_diagnostic::{
	Label, Message,
	Status::{self, Success},
	msg::*,
	ret_err,
};
use qwc_lexer::WK;

use crate::{ctx, ExprParser, MetaParser, WordCheck, Ctx, TypeParser};


pub struct FieldParser;

impl FieldParser {
	// Public
	pub fn read_field(ctx: &mut Ctx, defvis: &mut Visibility) -> Status<FieldId> {
		let (vis, attr) = MetaParser::read_start(ctx, defvis)?;
		let id = Self::sub_field(ctx, vis)?;

		if let Some(a) = attr {
			ctx.cre.attach(id, a);
		}

		Success(id)
	}

	/// A field, or the accessors of a property.
	pub fn read_fields(ctx: &mut Ctx, defvis: &mut Visibility, ctn: &mut Vec<FieldId>) -> Status<()> {
		let (vis, attr) = MetaParser::read_start(ctx, defvis)?;
		let first = ctn.len();

		if ctx.lex.peek(ctx.sum)?.kind() == WK::Prop {
			Self::sub_prop(ctx, vis, ctn)?;
		} else {
			ctn.push(Self::sub_field(ctx, vis)?);
		}

		if let Some(a) = attr {
			for &id in &ctn[first..] {
				ctx.cre.attach(id, a.clone());
			}
		}

		Success(())
	}


	// Sub
	fn sub_field(ctx: &mut Ctx, vis: Visibility) -> Status<FieldId> {
		let id = match ctx.lex.peek_k(ctx.sum)? {
			(WK::Word, _) => Self::sub_member(ctx, vis)?,
			(WK::Type, _) => Self::sub_type(ctx, vis)?,
			(WK::Fun, _) => Self::sub_fun(ctx, vis)?,
			(WK::Init, _) => Self::sub_init(ctx, vis)?,
			(WK::Fini, _) => Self::sub_fini(ctx, vis)?,
			(WK::Impl, _) => Self::sub_impl(ctx, vis)?,

			(_, c) => ret_err!(ctx.sum, Message::error(UNKNOWN_KEYWORD, Label::new_pos(c))),
		};

		Success(id)
	}

	fn sub_prop(ctx: &mut Ctx, vis: Visibility, ctn: &mut Vec<FieldId>) -> Status<()> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;
		let name = lex.get(sum)?.ident(sum, sin, far)?;

		lex.get(sum)?.expect_kind(sum, WK::Colon)?;

		let kind = TypeParser::read_type(ctx!(cre, sin, far, lex, sum, side))?;

		// `prop name: T => { ... }` is a getter alone
		if lex.peek(sum)?.kind() == WK::FatArrow {
			lex.bump(sum)?;
			let self_t = Type {
				pos: name.into(),
				kind: TypeKind::SelfT,
			}
			.push(cre);
			let self_ref = Type {
				pos: name.into(),
				kind: TypeKind::Ref {
					kind: self_t,
					ism: false,
					addrspace: None,
				},
			}
			.push(cre);
			let fun = Type {
				pos: name.into(),
				kind: TypeKind::Fun {
					self_kind: Some(self_ref),
					args: Rng::empty(),
					ret: Some(kind),
					attr: 0,
					named: 0,
				},
			}
			.push(cre);
			let blok = ExprParser::pre_block(ctx!(cre, sin, far, lex, sum, side))?;

			ctn.push(
				Field {
					pos: lex.pos_extend(start),
					vis,
					name: Some(name.with_sid(PropAccessor::Get.intern(sin, name.sid()))),
					kind: FieldKind::Fun {
						kind: fun,
						blok: Some(blok),
					},
				}
				.push(cre),
			);
			return Success(());
		}

		lex.get(sum)?.expect_kind(sum, WK::BraceL)?;

		let mut seen = vec![];
		loop {
			if lex.peek(sum)?.kind() == WK::BraceR {
				lex.bump(sum)?;
				break;
			}

			let acc_start = lex.peek(sum)?;
			let acc_name = lex.get(sum)?.ident(sum, sin, far)?;
			let acc = match acc_name.str(far) {
				"get" => PropAccessor::Get,
				"set" => PropAccessor::Set,
				other => ret_err!(
					sum,
					Message::error(
						X_IS_NOT_A_PROPERTY_ACCESSOR.args(&[other]),
						Label::new_pos(acc_name)
					)
				),
			};
			if seen.contains(&acc) {
				ret_err!(
					sum,
					Message::error(
						PROPERTY_ACCESSOR_X_DEFINED_TWICE.args(&[acc_name.str(far)]),
						Label::new_pos(acc_name)
					)
				);
			}
			seen.push(acc);

			let (self_kind, args, named) =
				TypeParser::read_fun_args(ctx!(cre, sin, far, lex, sum, side))?;
			let (values, ret, msg) = match acc {
				PropAccessor::Get => (0, Some(kind), GETTER_TAKES_ONLY_SELF),
				PropAccessor::Set => (1, None, SETTER_TAKES_SELF_AND_ONE_VALUE),
			};
			if self_kind.is_none() || args.count() != values || named != 0 {
				ret_err!(
					sum,
					Message::error(msg, Label::new_pos(lex.pos_extend(acc_start)))
				);
			}
			let fun = Type {
				pos: lex.pos_extend(acc_start),
				kind: TypeKind::Fun {
					self_kind,
					args,
					ret,
					attr: 0,
					named: 0,
				},
			}
			.push(cre);

			let blok = match lex.peek_k(sum)? {
				(WK::BraceL | WK::Backtick, _) => {
					Some(ExprParser::pre_block(ctx!(cre, sin, far, lex, sum, side))?)
				}
				(WK::Semicolon, _) => {
					lex.bump(sum)?;
					None
				}

				(_, c) => c.panic_kind2(sum, WK::BraceL, WK::Semicolon)?,
			};

			ctn.push(
				Field {
					pos: lex.pos_extend(acc_start),
					vis,
					name: Some(name.with_sid(acc.intern(sin, name.sid()))),
					kind: FieldKind::Fun { kind: fun, blok },
				}
				.push(cre),
			);
		}

		Success(())
	}

	fn sub_member(ctx: &mut Ctx, vis: Visibility) -> Status<FieldId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.peek(sum)?;
		let name = lex.get(sum)?.ident(sum, sin, far)?;

		lex.get(sum)?.expect_kind(sum, WK::Colon)?;

		let kind = TypeParser::read_type(ctx!(cre, sin, far, lex, sum, side))?;

		lex.get(sum)?.expect_kind(sum, WK::Semicolon)?;


		// Post
		Field {
			pos: lex.pos_extend(start),
			vis,
			name: Some(name),
			kind: FieldKind::MemberVar { kind },
		}
		.push_ok(cre)
	}


	fn sub_type(ctx: &mut Ctx, vis: Visibility) -> Status<FieldId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;
		let name = lex.get(sum)?.ident(sum, sin, far)?;

		let kind = match lex.peek_k(sum)? {
			(WK::Eq, _) => {
				lex.get(sum)?.expect_kind(sum, WK::Eq)?;
				let kind = TypeParser::read_type(ctx!(cre, sin, far, lex, sum, side))?;
				lex.get(sum)?.expect_kind(sum, WK::Semicolon)?;
				Some(kind)
			}

			(WK::Semicolon, _) => {
				lex.get(sum)?.expect_kind(sum, WK::Semicolon)?;
				None
			}

			(_, c) => c.panic_kind2(sum, WK::Eq, WK::Semicolon)?,
		};


		// Post
		Field {
			pos: lex.pos_extend(start),
			vis,
			name: Some(name),
			kind: FieldKind::Type(kind),
		}
		.push_ok(cre)
	}


	pub fn sub_fun(ctx: &mut Ctx, vis: Visibility) -> Status<FieldId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;
		let name = lex.get(sum)?.ident(sum, sin, far)?;

		let kind = TypeParser::read_fun(ctx!(cre, sin, far, lex, sum, side))?;

		let blok = match lex.peek_k(sum)? {
			(WK::BraceL | WK::Backtick, _) => {
				Some(ExprParser::pre_block(ctx!(cre, sin, far, lex, sum, side))?)
			}
			(WK::Semicolon, _) => {
				lex.bump(sum)?;
				None
			}

			(_, c) => c.panic_kind2(sum, WK::BraceL, WK::Semicolon)?,
		};


		// Post
		Field {
			pos: lex.pos_extend(start),
			vis,
			name: Some(name),
			kind: FieldKind::Fun { kind, blok },
		}
		.push_ok(cre)
	}

	fn sub_init(ctx: &mut Ctx, vis: Visibility) -> Status<FieldId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;
		let name = lex.get(sum)?.ident(sum, sin, far)?;

		let kind = TypeParser::read_fun(ctx!(cre, sin, far, lex, sum, side))?;

		let ils = if lex.peek(sum)?.kind() == WK::Colon {
			lex.bump(sum)?;
			let mut ils = vec![];

			loop {
				let start = lex.peek(sum)?;

				let name = if let (WK::Word, c) = lex.peek_k(sum)? {
					lex.bump(sum)?;
					c.ident(sum, sin, far)?
				} else {
					break;
				};

				lex.get(sum)?.expect_kind(sum, WK::ParenL)?;

				let v = ExprParser::read_expr(ctx!(cre, sin, far, lex, sum, side))?;

				lex.get(sum)?.expect_kind(sum, WK::ParenR)?;


				ils.push(
					Thing {
						kind: ThingKind::NamedExpr(name, v),
						pos: lex.pos_extend(start),
					}
					.push(cre),
				);

				if lex.peek(sum)?.kind() == WK::Comma {
					lex.bump(sum)?
				} else {
					break;
				}
			}

			cre.extra(&ils)
		} else {
			Rng::empty()
		};

		let blok = match lex.peek_k(sum)? {
			(WK::BraceL | WK::Backtick, _) => {
				Some(ExprParser::pre_block(ctx!(cre, sin, far, lex, sum, side))?)
			}
			(WK::Semicolon, _) => {
				lex.bump(sum)?;
				None
			}

			(_, c) => c.panic_kind2(sum, WK::BraceL, WK::Semicolon)?,
		};


		// Post
		Field {
			pos: lex.pos_extend(start),
			vis,
			name: Some(name),
			kind: FieldKind::Init { kind, blok, ils },
		}
		.push_ok(cre)
	}

	fn sub_fini(ctx: &mut Ctx, vis: Visibility) -> Status<FieldId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;
		let name = lex.get(sum)?.ident(sum, sin, far)?;

		let kind = TypeParser::read_fun(ctx!(cre, sin, far, lex, sum, side))?;

		let blok = match lex.peek_k(sum)? {
			(WK::BraceL | WK::Backtick, _) => {
				Some(ExprParser::pre_block(ctx!(cre, sin, far, lex, sum, side))?)
			}
			(WK::Semicolon, _) => {
				lex.bump(sum)?;
				None
			}

			(_, c) => c.panic_kind2(sum, WK::BraceL, WK::Semicolon)?,
		};


		// Post
		Field {
			pos: lex.pos_extend(start),
			vis,
			name: Some(name),
			kind: FieldKind::Fini { kind, blok },
		}
		.push_ok(cre)
	}


	fn sub_impl(ctx: &mut Ctx, vis: Visibility) -> Status<FieldId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;

		lex.get(sum)?.expect_kind(sum, WK::Colon)?;

		let trait_ty = TypeParser::read_type(ctx!(cre, sin, far, lex, sum, side))?;

		lex.get(sum)?.expect_kind(sum, WK::BraceL)?;

		let ctn = {
			let mut ctn = vec![];
			let defvis = &mut Visibility::Inherited;

			loop {
				if lex.peek(sum)?.kind() == WK::BraceR {
					lex.bump(sum)?;
					break;
				}

				FieldParser::read_fields(ctx!(cre, sin, far, lex, sum, side), defvis, &mut ctn)?;
			}

			cre.extra(&ctn)
		};


		// Post
		Field {
			pos: lex.pos_extend(start),
			vis,
			name: None,
			kind: FieldKind::ImplIn { trait_ty, ctn },
		}
		.push_ok(cre)
	}
}
