// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast::{
	Ident, IdentSave, PushOkApi, Rng, Thing, ThingKind, ThingRng, Type, TypeId, TypeKind, TypeRng,
};
use qwc_diagnostic::{
	ret_err, Label, Message,
	Status::{self, Success},
	msg::*,
};
use qwc_lexer::WK;

use crate::{Ctx, TypeParser, ctx, meta_p::WordCheck};


pub fn read_bases(ctx: &mut Ctx) -> Status<TypeRng> {
	ctx!(ctx => cre, sin, far, lex, sum, side);
	if lex.peek(sum)?.kind() == WK::Colon {
		lex.bump(sum)?;

		let mut arr = vec![];

		loop {
			arr.push(TypeParser::read_type(ctx!(cre, sin, far, lex, sum, side))?);

			if lex.peek(sum)?.kind() == WK::Comma {
				lex.bump(sum)?;
				continue;
			} else {
				break;
			}
		}

		Success(cre.extra(&arr))
	} else {
		Success(Rng::empty())
	}
}

/// The parameters of a function, or of a function type (`sign`), which may leave out their names.
pub fn read_fun_args(ctx: &mut Ctx, sign: bool) -> Status<(Option<TypeId>, ThingRng, u16)> {
	ctx!(ctx => cre, sin, far, lex, sum, side);
	lex.get(sum)?.expect_kind(sum, WK::ParenL)?;

	let mut args = vec![];
	let mut self_kind = None;
	let mut named = 0u16;

	if lex.peek(sum)?.kind() != WK::ParenR {
		if lex.peek(sum)?.kind() == WK::Amp {
			let amp_word = lex.get(sum)?;
			let (ism, poly_mut, view) = if lex.peek(sum)?.kind() == WK::BraceL {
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
			let self_word = lex.get(sum)?;
			if self_word.kind() != WK::SelfS {
				ret_err!(
					sum,
					Message::error(EXPECTED_IDENTIFIER, Label::new_pos(self_word))
				);
			}
			let self_t = Type {
				pos: lex.pos_extend(self_word),
				kind: TypeKind::SelfT,
			}
			.push(cre);
			let ref_t = Type {
				pos: lex.pos_extend(amp_word),
				kind: TypeKind::Ref {
					kind: self_t,
					ism,
					poly_mut,
					addrspace: None,
					lifetime: qwc_ast::Lifetime::Elided,
					view,
				},
			}
			.push(cre);
			self_kind = Some(ref_t);
		} else if lex.peek(sum)?.kind() == WK::Mut {
			let mut_word = lex.get(sum)?;
			if lex.peek(sum)?.kind() == WK::SelfS {
				let self_word = lex.get(sum)?;
				let self_t = Type {
					pos: lex.pos_extend(self_word),
					kind: TypeKind::SelfT,
				}
				.push(cre);
				self_kind = Some(self_t);
			} else {
				ret_err!(
					sum,
					Message::error(EXPECTED_IDENTIFIER, Label::new_pos(mut_word))
				);
			}
		} else if lex.peek(sum)?.kind() == WK::SelfS {
			let self_word = lex.get(sum)?;
			let self_t = Type {
				pos: lex.pos_extend(self_word),
				kind: TypeKind::SelfT,
			}
			.push(cre);
			self_kind = Some(self_t);
		}

		if self_kind.is_some() {
			match lex.peek_k(sum)? {
				(WK::Comma, _) => {
					lex.bump(sum)?;
				}
				(WK::ParenR, _) => {
					lex.bump(sum)?;
					return Success((self_kind, cre.extra(&args), 0));
				}
				(_, c) => c.panic_kind2(sum, WK::Comma, WK::ParenR)?,
			}
		}
	}

	loop {
		if lex.peek(sum)?.kind() == WK::ParenR {
			lex.bump(sum)?;
			break;
		}

		let attrs = crate::AttrParser::read_attr(ctx!(cre, sin, far, lex, sum, side))?;
		let mut names = vec![];
		if sign && !(lex.peek(sum)?.kind() == WK::Word && lex.peek2(sum)?.kind() == WK::Colon) {
			let kind = TypeParser::read_type(ctx!(cre, sin, far, lex, sum, side))?;
			let (off, len, fid) = cre.get(kind).pos.to();
			let id = Thing {
				kind: ThingKind::NamedType(Ident::new(off, len, fid, sin.sid("_")), kind),
				pos: cre.get(kind).pos,
			}
			.push(cre);
			args.push(id);

			match lex.get_k(sum)? {
				(WK::ParenR, _) => break,
				(WK::Comma, _) => continue,

				(_, c) => c.panic_kind2(sum, WK::Comma, WK::ParenR)?,
			}
		}
		loop {
			let is_named = lex.peek(sum)?.kind() == WK::Question;
			if is_named {
				lex.bump(sum)?;
			}
			let name = match lex.get_k(sum)? {
				(WK::Word, c) => c.ident(sum, sin, far)?,
				(_, c) => ret_err!(sum, Message::error(EXPECTED_IDENTIFIER, Label::new_pos(c))),
			};
			if is_named {
				named += 1;
			} else if named > 0 {
				ret_err!(
					sum,
					Message::error(
						POSITIONAL_PARAMETER_X_AFTER_NAMED.args(&[name.str(far)]),
						Label::new_pos(name)
					)
				);
			}
			names.push(name);

			match lex.get_k(sum)? {
				(WK::Comma, _) => continue,
				(WK::Colon, _) => break,

				(_, c) => c.panic_kind2(sum, WK::Colon, WK::Comma)?,
			}
		}

		let kind = TypeParser::read_type(ctx!(cre, sin, far, lex, sum, side))?;

		for x in names {
			let id = Thing {
				kind: ThingKind::NamedType(x, kind),
				pos: x.into(),
			}
			.push(cre);
			if let Some(attrs) = &attrs {
				cre.attach(id, attrs.clone());
			}
			args.push(id);
		}

		match lex.get_k(sum)? {
			(WK::ParenR, _) => break,
			(WK::Comma, _) => continue,

			(_, c) => c.panic_kind2(sum, WK::Comma, WK::ParenR)?,
		}
	}

	Success((self_kind, cre.extra(&args), named))
}
