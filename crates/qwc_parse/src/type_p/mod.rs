// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast::{
	AnyRng, IdentSave, Lifetime, PushOkApi, SamReceiver, Thing, ThingKind, ThingRng, Type, TypeId,
	TypeKind,
};
use qwc_diagnostic::Status::{self, Success};
use qwc_lexer::WK;

use crate::{AttrParser, ExprParser, WordCheck, ctx, Ctx, expr_p::ExprRestriction};

mod big_p;
mod helper;


pub struct TypeParser;

impl TypeParser {
	// Public
	pub fn read_type(ctx: &mut Ctx) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let attrs = AttrParser::read_attr(ctx!(cre, sin, far, lex, sum, side))?;

		lex.split_token(sum)?;

		let mut lhs = match lex.peek(sum)?.kind() {
			WK::Question => Self::pre_option(ctx!(cre, sin, far, lex, sum, side))?,
			WK::Bang => Self::pre_never(ctx!(cre, sin, far, lex, sum, side))?,
			WK::Lt => Self::pre_result(ctx!(cre, sin, far, lex, sum, side))?,
			WK::Dot2 => Self::pre_range(ctx!(cre, sin, far, lex, sum, side))?,

			WK::Amp => Self::pre_ref(ctx!(cre, sin, far, lex, sum, side))?,
			WK::Caret => Self::pre_ptr(ctx!(cre, sin, far, lex, sum, side))?,

			WK::BracketL => Self::pre_slice_array_vector(ctx!(cre, sin, far, lex, sum, side))?,

			WK::ParenL => Self::pre_tuple(ctx!(cre, sin, far, lex, sum, side))?,

			WK::Fun => Self::pre_fun(ctx!(cre, sin, far, lex, sum, side), true)?,
			WK::Task => Self::pre_task(ctx!(cre, sin, far, lex, sum, side), true)?,

			WK::Dyn => Self::pre_dyn(ctx!(cre, sin, far, lex, sum, side))?,

			WK::SelfB => Self::pre_self(ctx!(cre, sin, far, lex, sum, side))?,
			WK::Type => Self::pre_type(ctx!(cre, sin, far, lex, sum, side))?,

			_ => Self::pre_nick(ctx!(cre, sin, far, lex, sum, side))?,
		};

		loop {
			lhs = match lex.peek(sum)?.kind() {
				WK::Colon2 => Self::post_scope(ctx!(cre, sin, far, lex, sum, side), lhs)?,

				WK::Lt => Self::post_specialize(ctx!(cre, sin, far, lex, sum, side), lhs)?,

				WK::ParenL => Self::post_sam(ctx!(cre, sin, far, lex, sum, side), lhs)?,

				_ => break,
			};
		}

		if let Some(a) = attrs {
			cre.attach(lhs, a);
		}

		Success(lhs)
	}

	pub fn read_fun_args(ctx: &mut Ctx) -> Status<(Option<TypeId>, ThingRng, u16)> {
		helper::read_fun_args(ctx, false)
	}
	pub fn read_fun(ctx: &mut Ctx) -> Status<TypeId> {
		Self::pre_fun(ctx, false)
	}
	pub fn read_task(ctx: &mut Ctx) -> Status<TypeId> {
		Self::pre_task(ctx, false)
	}
	pub fn read_slice_type(ctx: &mut Ctx) -> Status<TypeId> {
		Self::pre_slice_array_vector(ctx)
	}


	// Ex
	fn post_scope(ctx: &mut Ctx, lhs: TypeId) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let _ = lex.get(sum)?;

		let rng = {
			let sub = Self::pre_nick(ctx!(cre, sin, far, lex, sum, side))?;

			let mut ctn = vec![lhs, sub];

			loop {
				if lex.peek(sum)?.kind() == WK::Colon2 {
					lex.bump(sum)?;

					ctn.push(Self::pre_nick(ctx!(cre, sin, far, lex, sum, side))?);
				} else {
					break;
				}
			}

			cre.extra(&ctn)
		};


		// Post
		Type {
			pos: lex.pos_extend(cre.get(lhs).pos),
			kind: TypeKind::Path(rng),
		}
		.push_ok(cre)
	}

	/// The arguments of `Name<...>` after the `<`, with the closing `>`. A `>` inside a value
	/// needs braces.
	pub fn read_spec_args(ctx: &mut Ctx) -> Status<AnyRng> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		lex.split_token(sum)?;
		if lex.peek(sum)?.kind() == WK::Gt {
			lex.bump(sum)?;
			return Success(AnyRng::empty());
		}

		let mut args = vec![];

		loop {
			let arg = match lex.peek_k(sum)? {
				(WK::String | WK::Number | WK::BraceL, _) => {
					let ctx = ctx!(cre, sin, far, lex, sum, side);
					ExprParser::rest_read_expr(ctx, ExprRestriction::NO_GT)?.to_any()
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

		Success(cre.extra_any(&args))
	}

	fn post_specialize(ctx: &mut Ctx, lhs: TypeId) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let _ = lex.get(sum)?;
		let start = cre.get(lhs).pos;

		let args = Self::read_spec_args(ctx!(cre, sin, far, lex, sum, side))?;


		// Post
		Type {
			pos: lex.pos_extend(start),
			kind: TypeKind::Spec { base: lhs, args },
		}
		.push_ok(cre)
	}

	fn post_sam(ctx: &mut Ctx, lhs: TypeId) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let _ = lex.get(sum)?; // '('
		let start = cre.get(lhs).pos;

		let mut receiver = SamReceiver::None;
		let mut args = vec![];

		if lex.peek(sum)?.kind() == WK::ParenR {
			lex.bump(sum)?;
		} else {
			// Check for optional leading receiver: `self`, `&`, `&self`, `&uniq`, `&uniq self`, `&?uniq`, `&?uniq self`.
			let mut first_parsed = false;
			match lex.peek(sum)?.kind() {
				WK::SelfS if matches!(lex.peek2(sum)?.kind(), WK::Comma | WK::ParenR) => {
					lex.bump(sum)?;
					receiver = SamReceiver::ByValue;
					first_parsed = true;
				}
				WK::Amp => {
					let k2 = lex.peek2(sum)?.kind();
					if matches!(k2, WK::Comma | WK::ParenR) {
						lex.bump(sum)?;
						receiver = SamReceiver::Ref;
						first_parsed = true;
					} else if k2 == WK::SelfS {
						lex.bump(sum)?;
						lex.bump(sum)?;
						receiver = SamReceiver::Ref;
						first_parsed = true;
					} else if k2 == WK::Uniq {
						let amp_w = lex.get(sum)?;
						lex.bump(sum)?; // uniq
						match lex.peek(sum)?.kind() {
							WK::Comma | WK::ParenR => {
								receiver = SamReceiver::RefUniq;
								first_parsed = true;
							}
							WK::SelfS => {
								lex.bump(sum)?;
								receiver = SamReceiver::RefUniq;
								first_parsed = true;
							}
							_ => {
								let inner = Self::read_type(ctx!(cre, sin, far, lex, sum, side))?;
								let ty = Type {
									pos: lex.pos_extend(amp_w),
									kind: TypeKind::Ref {
										kind: inner,
										ism: true,
										poly_mut: false,
										addrspace: None,
										lifetime: Lifetime::Elided,
										view: None,
									},
								}
								.push(cre);
								args.push(ty);
								first_parsed = true;
							}
						}
					} else if k2 == WK::Question {
						let amp_w = lex.get(sum)?;
						let q_w = lex.get(sum)?;
						if lex.peek(sum)?.kind() == WK::Uniq {
							lex.bump(sum)?;
							match lex.peek(sum)?.kind() {
								WK::Comma | WK::ParenR => {
									receiver = SamReceiver::RefPoly;
									first_parsed = true;
								}
								WK::SelfS => {
									lex.bump(sum)?;
									receiver = SamReceiver::RefPoly;
									first_parsed = true;
								}
								_ => {
									let inner = Self::read_type(ctx!(cre, sin, far, lex, sum, side))?;
									let ty = Type {
										pos: lex.pos_extend(amp_w),
										kind: TypeKind::Ref {
											kind: inner,
											ism: false,
											poly_mut: true,
											addrspace: None,
											lifetime: Lifetime::Elided,
											view: None,
										},
									}
									.push(cre);
									args.push(ty);
									first_parsed = true;
								}
							}
						} else {
							// `&?T` = reference to Option<T>
							let sub = Self::read_type(ctx!(cre, sin, far, lex, sum, side))?;
							let opt = Type {
								pos: lex.pos_extend(q_w),
								kind: TypeKind::Option(sub),
							}
							.push(cre);
							let ty = Type {
								pos: lex.pos_extend(amp_w),
								kind: TypeKind::Ref {
									kind: opt,
									ism: false,
									poly_mut: false,
									addrspace: None,
									lifetime: Lifetime::Elided,
									view: None,
								},
							}
							.push(cre);
							args.push(ty);
							first_parsed = true;
						}
					}
				}
				_ => {}
			}

			if first_parsed {
				match lex.get_k(sum)? {
					(WK::ParenR, _) => {}
					(WK::Comma, _) => loop {
						if lex.peek(sum)?.kind() == WK::ParenR {
							lex.bump(sum)?;
							break;
						}
						args.push(Self::read_type(ctx!(cre, sin, far, lex, sum, side))?);
						match lex.get_k(sum)? {
							(WK::ParenR, _) => break,
							(WK::Comma, _) => continue,
							(_, c) => c.panic_kind2(sum, WK::Comma, WK::ParenR)?,
						}
					},
					(_, c) => c.panic_kind2(sum, WK::Comma, WK::ParenR)?,
				}
			} else {
				loop {
					if lex.peek(sum)?.kind() == WK::ParenR {
						lex.bump(sum)?;
						break;
					}
					args.push(Self::read_type(ctx!(cre, sin, far, lex, sum, side))?);
					match lex.get_k(sum)? {
						(WK::ParenR, _) => break,
						(WK::Comma, _) => continue,
						(_, c) => c.panic_kind2(sum, WK::Comma, WK::ParenR)?,
					}
				}
			}
		}

		let ret = if lex.peek(sum)?.kind() == WK::ArrowRight {
			lex.bump(sum)?;
			Some(Self::read_type(ctx!(cre, sin, far, lex, sum, side))?)
		} else {
			None
		};

		let args = cre.extra(&args);
		Type {
			pos: lex.pos_extend(start),
			kind: TypeKind::Sam {
				base: lhs,
				receiver,
				args,
				ret,
			},
		}
		.push_ok(cre)
	}


	pub(crate) fn read_view_fields(ctx: &mut Ctx) -> Status<ThingRng> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		lex.get(sum)?.expect_kind(sum, WK::BraceL)?;
		let mut fields = Vec::new();
		loop {
			if lex.peek(sum)?.kind() == WK::BraceR {
				break;
			}
			let start = lex.peek(sum)?;
			let fm = if lex.peek(sum)?.kind() == WK::Uniq {
				lex.bump(sum)?;
				true
			} else {
				false
			};
			let ident = lex.get(sum)?.ident(sum, sin, far)?;
			fields.push(
				Thing {
					pos: lex.pos_extend(start),
					kind: ThingKind::ViewField(ident, fm),
				}
				.push(cre),
			);
			if lex.peek(sum)?.kind() == WK::Comma {
				lex.bump(sum)?;
			} else {
				break;
			}
		}
		lex.get(sum)?.expect_kind(sum, WK::BraceR)?;
		Success(cre.extra(&fields))
	}

	// Sub
	fn pre_dyn(ctx: &mut Ctx) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;
		let inner = Self::read_type(ctx!(cre, sin, far, lex, sum, side))?;
		Type {
			pos: lex.pos_extend(start),
			kind: TypeKind::Dyn(inner),
		}
		.push_ok(cre)
	}

	fn pre_self(ctx: &mut Ctx) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;

		// Post
		Type {
			pos: lex.pos_extend(start),
			kind: TypeKind::SelfT,
		}
		.push_ok(cre)
	}

	fn pre_type(ctx: &mut Ctx) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;

		// Post
		Type {
			pos: lex.pos_extend(start),
			kind: TypeKind::Type,
		}
		.push_ok(cre)
	}


	fn pre_option(ctx: &mut Ctx) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;

		let sub = Self::read_type(ctx!(cre, sin, far, lex, sum, side))?;


		// Post
		Type {
			pos: lex.pos_extend(start),
			kind: TypeKind::Option(sub),
		}
		.push_ok(cre)
	}

	fn pre_never(ctx: &mut Ctx) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;

		// Post
		Type {
			pos: lex.pos_extend(start),
			kind: TypeKind::Never,
		}
		.push_ok(cre)
	}

	fn pre_result(ctx: &mut Ctx) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;

		let (sub, err) = if lex.peek(sum)?.kind() == WK::Bang2 {
			// `<!! E>` == `<! ! E>`
			let bang2 = lex.get(sum)?;
			let sub = cre.push(Type {
				pos: lex.pos_extend(bang2),
				kind: TypeKind::Never,
			});
			let err = Self::read_type(ctx!(cre, sin, far, lex, sum, side))?;
			(sub, err)
		} else {
			let sub = Self::read_type(ctx!(cre, sin, far, lex, sum, side))?;
			match lex.get_k(sum)? {
				(WK::Bang2, bang2) => {
					// `<T !!>` == `<T ! !>`
					let err = cre.push(Type {
						pos: lex.pos_extend(bang2),
						kind: TypeKind::Never,
					});
					(sub, err)
				}
				(WK::Bang, _) => {
					// `<T ! E>`
					let err = Self::read_type(ctx!(cre, sin, far, lex, sum, side))?;
					(sub, err)
				}
				(_, c) => c.panic_kind2(sum, WK::Bang, WK::Bang2)?,
			}
		};

		lex.split_token(sum)?;
		lex.get(sum)?.expect_kind(sum, WK::Gt)?;

		// Post
		Type {
			pos: lex.pos_extend(start),
			kind: TypeKind::Result { sub, err },
		}
		.push_ok(cre)
	}

	fn pre_range(ctx: &mut Ctx) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;

		let sub = Self::read_type(ctx!(cre, sin, far, lex, sum, side))?;


		// Post
		Type {
			pos: lex.pos_extend(start),
			kind: TypeKind::Range(sub),
		}
		.push_ok(cre)
	}

	fn pre_ref(ctx: &mut Ctx) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;

		// Optional lifetime (canonical order: lifetime before `:addrspace` and `uniq`):
		//   `&.a T`, `&._ T`, `&@x T`, `&@(x, y) T`
		let lifetime = match lex.peek(sum)?.kind() {
			WK::Dot => {
				let dot = lex.get(sum)?;
				if lex.peek(sum)?.kind() == WK::Underscore {
					lex.bump(sum)?;
					Lifetime::Anon(lex.pos_extend(dot))
				} else {
					let ident = lex.get(sum)?.ident(sum, sin, far)?;
					Lifetime::Named(ident)
				}
			}
			WK::At => {
				let at = lex.get(sum)?;
				if lex.peek(sum)?.kind() == WK::ParenL {
					lex.bump(sum)?;
					let mut params = Vec::new();
					loop {
						if lex.peek(sum)?.kind() == WK::ParenR {
							break;
						}
						let w = lex.get(sum)?;
						let ident = if w.kind() == WK::SelfS {
							let (off, len, fid) = qwc_diagnostic::Span::from(w).to();
							qwc_ast::Ident::new(off, len, fid, sin.sid("self"))
						} else {
							w.ident(sum, sin, far)?
						};
						params.push(
							Thing {
								pos: ident.into(),
								kind: ThingKind::Name(ident),
							}
							.push(cre),
						);
						if lex.peek(sum)?.kind() == WK::Comma {
							lex.bump(sum)?;
						} else {
							break;
						}
					}
					lex.get(sum)?.expect_kind(sum, WK::ParenR)?;
					Lifetime::Params(cre.extra(&params), lex.pos_extend(at))
				} else {
					let w = lex.get(sum)?;
					let ident = if w.kind() == WK::SelfS {
						let (off, len, fid) = qwc_diagnostic::Span::from(w).to();
						qwc_ast::Ident::new(off, len, fid, sin.sid("self"))
					} else {
						w.ident(sum, sin, far)?
					};
					Lifetime::Param(ident)
				}
			}
			_ => Lifetime::Elided,
		};

		let addrspace = if lex.peek(sum)?.kind() == WK::Colon {
			let start = lex.get(sum)?;

			let exp = ExprParser::rest_read_expr(
				ctx!(cre, sin, far, lex, sum, side),
				ExprRestriction::NO_INDEX,
			)?;

			Some((exp, lex.pos_extend(start)))
		} else {
			None
		};

		let (ism, poly_mut, view) = if lex.peek(sum)?.kind() == WK::BraceL {
			(
				false,
				false,
				Some(Self::read_view_fields(ctx!(cre, sin, far, lex, sum, side))?),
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

		let kind = Self::read_type(ctx!(cre, sin, far, lex, sum, side))?;


		// Post
		Type {
			pos: lex.pos_extend(start),
			kind: TypeKind::Ref {
				kind,
				ism,
				poly_mut,
				addrspace,
				lifetime,
				view,
			},
		}
		.push_ok(cre)
	}

	fn pre_ptr(ctx: &mut Ctx) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;

		let addrspace = if lex.peek(sum)?.kind() == WK::Colon {
			let start = lex.get(sum)?;

			let exp = ExprParser::rest_read_expr(
				ctx!(cre, sin, far, lex, sum, side),
				ExprRestriction::NO_INDEX,
			)?;

			Some((exp, lex.pos_extend(start)))
		} else {
			None
		};

		let ism = if lex.peek(sum)?.kind() == WK::Mut {
			lex.bump(sum)?;
			true
		} else {
			false
		};

		let kind = Self::read_type(ctx!(cre, sin, far, lex, sum, side))?;


		// Post
		Type {
			pos: lex.pos_extend(start),
			kind: TypeKind::Ptr {
				kind,
				ism,
				addrspace,
			},
		}
		.push_ok(cre)
	}


	fn pre_fun(ctx: &mut Ctx, is_sub: bool) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = if is_sub {
			lex.get(sum)?
		} else {
			lex.peek(sum)?
		};

		let (self_kind, args, named) =
			helper::read_fun_args(ctx!(cre, sin, far, lex, sum, side), is_sub)?;

		let ret = if lex.peek(sum)?.kind() == WK::ArrowRight {
			lex.bump(sum)?;
			Some(Self::read_type(ctx!(cre, sin, far, lex, sum, side))?)
		} else {
			None
		};


		// Post
		Type {
			pos: lex.pos_extend(start),
			kind: TypeKind::Fun {
				self_kind,
				args,
				ret,
				attr: 0,
				named,
			},
		}
		.push_ok(cre)
	}

	fn pre_task(ctx: &mut Ctx, is_sub: bool) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = if is_sub {
			lex.get(sum)?
		} else {
			lex.peek(sum)?
		};

		let (self_kind, args, named) =
			helper::read_fun_args(ctx!(cre, sin, far, lex, sum, side), is_sub)?;

		let ret = if lex.peek(sum)?.kind() == WK::ArrowRight {
			lex.bump(sum)?;
			Some(Self::read_type(ctx!(cre, sin, far, lex, sum, side))?)
		} else {
			None
		};


		// Post
		Type {
			pos: lex.pos_extend(start),
			kind: TypeKind::Fun {
				self_kind,
				args,
				ret,
				attr: 0,
				named,
			},
		}
		.push_ok(cre)
	}


	fn pre_slice_array_vector(ctx: &mut Ctx) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;

		let sub = Self::read_type(ctx!(cre, sin, far, lex, sum, side))?;

		let kind = match lex.get_k(sum)? {
			(WK::BracketR, _) => TypeKind::Slice(sub),

			(WK::Semicolon, _) => {
				let ext = ExprParser::read_expr(ctx!(cre, sin, far, lex, sum, side))?;

				lex.get(sum)?.expect_kind(sum, WK::BracketR)?;

				TypeKind::Array(sub, ext)
			}

			(WK::Mul, _) => {
				let ext = if lex.peek(sum)?.kind() == WK::BracketR {
					None
				} else {
					Some(ExprParser::read_expr(ctx!(cre, sin, far, lex, sum, side))?)
				};

				lex.get(sum)?.expect_kind(sum, WK::BracketR)?;

				if let Some(ext) = ext {
					TypeKind::Vector(sub, ext)
				} else {
					TypeKind::VScale(sub)
				}
			}

			(_, c) => c.panic_kind3(sum, WK::BracketR, WK::Semicolon, WK::Mul)?,
		};


		// Post
		Type {
			pos: lex.pos_extend(start),
			kind,
		}
		.push_ok(cre)
	}

	fn pre_tuple(ctx: &mut Ctx) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;

		// Unit
		if lex.peek(sum)?.kind() == WK::ParenR {
			lex.bump(sum)?;

			// Post
			return Type {
				pos: lex.pos_extend(start),
				kind: TypeKind::Unit,
			}
			.push_ok(cre);
		}

		let kind = Self::read_type(ctx!(cre, sin, far, lex, sum, side))?;

		match lex.get_k(sum)? {
			(WK::ParenR, _) => Success(kind), // (X)

			(WK::Comma, _) => {
				// (X, ...)
				let mut vals = vec![kind];
				let mut is_tuple = true;

				loop {
					if lex.peek(sum)?.kind() == WK::ParenR {
						lex.bump(sum)?;
						break;
					}

					vals.push(Self::read_type(ctx!(cre, sin, far, lex, sum, side))?);

					match lex.get_k(sum)? {
						(WK::ParenR, _) => break,
						(WK::Comma, _) => {
							is_tuple = true;
							continue;
						}

						(_, c) => c.panic_kind2(sum, WK::Comma, WK::ParenR)?,
					}
				}

				if is_tuple || vals.len() != 1 {
					let rng = cre.extra(&vals);

					Type {
						pos: lex.pos_extend(start),
						kind: TypeKind::TupleAnon(rng),
					}
					.push_ok(cre)
				} else {
					Success(vals[0])
				}
			}

			(_, c) => c.panic_kind2(sum, WK::ParenR, WK::Comma)?,
		}
	}


	fn pre_nick(ctx: &mut Ctx) -> Status<TypeId> {
		ctx!(ctx => cre, sin, far, lex, sum, side);
		let start = lex.get(sum)?;
		let name = start.ident(sum, sin, far)?;

		// Post
		Type {
			pos: lex.pos_extend(start),
			kind: TypeKind::Nick(name),
		}
		.push_ok(cre)
	}
}
