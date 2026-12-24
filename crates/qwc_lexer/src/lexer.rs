// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::num::{NonZero, NonZeroU16};

use qwc_arena::File;
use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	Summary,
	msg::*,
};

use crate::{
	WK, Word,
	wkind::{CHAR_LUT, CharKind},
};


pub struct Lexer<'a> {
	fi: &'a File,
	off: usize,
	cache: Option<(Word, usize)>,
	fid: u16,
	/// The brackets read and not closed yet.
	open: Vec<Word>,
	/// A `{` that a `}` further left than its line closed.
	misplaced: Option<Word>,
	/// Whether the end of the file was reported.
	ended: bool,
}

impl<'a> Lexer<'a> {
	/// Every word the lexer reads as a keyword.
	pub const KEYWORDS: &'static [&'static str] = &[
		"if",
		"else",
		"match",
		"loop",
		"while",
		"for",
		"in",
		"let",
		"var",
		"fun",
		"prop",
		"task",
		"using",
		"struct",
		"dyn",
		"trait",
		"enum",
		"variant",
		"flags",
		"generic",
		"mod",
		"use",
		"impl",
		"pub",
		"priv",
		"prot",
		"crate",
		"super",
		"mut",
		"uniq",
		"reqs",
		"ret",
		"break",
		"continue",
		"unsafe",
		"relaxed",
		"volatile",
		"move",
		"true",
		"false",
		"undef",
		"unreachable",
		"self",
		"Self",
		"type",
		"as",
	];

	pub fn new(fi: &'a File) -> Self {
		Self {
			fi,
			off: 0,
			cache: None,
			fid: fi.fid(),
			open: Vec::new(),
			misplaced: None,
			ended: false,
		}
	}

	/// Keeps track of the brackets as `w` is read.
	fn note(&mut self, w: Word) {
		match w.kind() {
			WK::BraceL | WK::ParenL | WK::BracketL => self.open.push(w),
			WK::BraceR | WK::ParenR | WK::BracketR => {
				let Some(start) = self.open.pop() else {
					return;
				};
				let (close, first) = self.indent(w);
				if w.kind() == WK::BraceR && first && close < self.indent(start).0 {
					self.misplaced.get_or_insert(start);
				}
			}
			_ => {}
		}
	}

	/// How far the line of `w` is indented, and whether `w` is the first on it.
	fn indent(&self, w: Word) -> (usize, bool) {
		let before = &self.fi.map()[..w.off as usize];
		let line = before
			.iter()
			.rposition(|&b| b == b'\n')
			.map_or(0, |at| at + 1);
		let blank = |b: &u8| matches!(b, b' ' | b'\t');
		let len = self.fi.map()[line..]
			.iter()
			.take_while(|b| blank(b))
			.count();
		(len, before[line..].iter().all(blank))
	}

	/// Reports that the file ended too early, once.
	fn end(&mut self, sum: &mut Summary) {
		if std::mem::replace(&mut self.ended, true) {
			return;
		}
		sum.add(match self.misplaced.or(self.open.last().copied()) {
			Some(open) => Message::error(
				X_IS_NEVER_CLOSED.args(&[self.str(open)]),
				Label::new_pos(open),
			),
			None => {
				let blank = |b: &u8| *b != 0 && !b.is_ascii_whitespace();
				let end = self.fi.map().iter().rposition(blank).unwrap_or(0);
				let pos = Span::new(end as u32, NonZeroU16::MIN, self.fid);
				Message::error(FILE_FINISHED, Label::new_pos(pos))
			}
		});
	}


	pub fn peek(&mut self, sum: &mut Summary) -> Status<Word> {
		let t = match self.cache {
			Some((w, ..)) => w,
			None => {
				let (w, o) = self.lex(self.off);

				let Some(w) = w else {
					self.end(sum);
					return Status::Fail;
				};

				self.cache = Some((w, o));
				w
			}
		};

		Status::Success(t)
	}

	/// The word after the next one.
	pub fn peek2(&mut self, sum: &mut Summary) -> Status<Word> {
		self.peek(sum)?;
		let Some((_, off)) = self.cache else {
			unreachable!()
		};
		match self.lex(off).0 {
			Some(w) => Status::Success(w),
			None => {
				self.end(sum);
				Status::Fail
			}
		}
	}

	pub fn peek_safe(&mut self) -> Option<Word> {
		let t = match self.cache {
			Some((w, ..)) => w,
			None => {
				let (w, o) = self.lex(self.off);

				let w = w?;

				self.cache = Some((w, o));
				w
			}
		};

		Some(t)
	}

	pub fn peek_k(&mut self, sum: &mut Summary) -> Status<(WK, Word)> {
		let a = self.peek(sum)?;
		Status::Success((a.kind(), a))
	}


	pub fn get(&mut self, sum: &mut Summary) -> Status<Word> {
		match self.get_safe() {
			Some(w) => Status::Success(w),
			None => {
				self.end(sum);
				Status::Fail
			}
		}
	}

	pub fn get_safe(&mut self) -> Option<Word> {
		let (w, off) = match self.cache.take() {
			Some((w, off)) => (Some(w), off),
			None => self.lex(self.off),
		};
		self.off = off;
		self.note(w?);
		w
	}

	pub fn get_k(&mut self, sum: &mut Summary) -> Status<(WK, Word)> {
		let a = self.get(sum)?;
		Status::Success((a.kind(), a))
	}


	/// Leaves only the first sign of a word like `>>=`; the rest is read again.
	pub fn split_token(&mut self, sum: &mut Summary) -> Status<()> {
		let fk = match self.peek(sum)?.kind {
			WK::Caret2 => WK::Caret,
			WK::Amp2 => WK::Amp,
			WK::Gt2 | WK::GtEq | WK::Gt2Eq => WK::Gt,
			WK::Lt2 => WK::Lt,

			_ => return Success(()),
		};

		let Some(cache) = &mut self.cache else {
			unreachable!()
		}; // because self.peek() cached word

		cache.0.kind = fk;
		cache.1 -= usize::from(cache.0.len.get()) - 1;
		cache.0.len = NonZero::<u16>::MIN;

		Status::Success(())
	}


	pub fn bump(&mut self, sum: &mut Summary) -> Status<()> {
		self.get(sum)?;
		Status::Success(())
	}


	pub fn pos_extend(&self, start: impl Into<Span>) -> Span {
		let start = start.into().to();
		assert_eq!(self.fid, start.2);

		let len = self.off.saturating_sub(start.0 as usize).max(1);

		Span::new(
			start.0,
			NonZeroU16::new(self.fit_len(start.0 as usize, len) as u16).unwrap_or(NonZeroU16::MIN),
			self.fid,
		)
	}

	pub fn pos_extend_file(&self) -> Span {
		let len = self.fi.map().len().saturating_sub(8);

		Span::new(
			0,
			NonZeroU16::new(self.fit_len(0, len) as u16).unwrap_or(NonZeroU16::MIN),
			self.fid,
		)
	}


	pub fn fid(&self) -> u16 {
		self.fid
	}

	pub fn file(&self) -> &'a File {
		self.fi
	}

	pub fn str(&self, w: Word) -> &'a str {
		assert_eq!(self.fid, w.fid);

		str::from_utf8(&self.fi.map()[(w.off as usize)..((w.off as usize) + (w.len.get() as usize))])
			.unwrap()
	}


	#[inline(always)]
	fn kind(c: u8) -> CharKind {
		CHAR_LUT[c as usize]
	}


	#[inline(always)]
	fn char_at(bytes: &[u8], off: usize) -> Option<(char, usize)> {
		let len = Self::utf8_len(bytes[off]).min(bytes.len() - off);

		str::from_utf8(&bytes[off..off + len])
			.ok()?
			.chars()
			.next()
			.map(|c| (c, len))
	}

	#[inline(always)]
	fn start_len(bytes: &[u8], off: usize) -> usize {
		let b = bytes[off];

		if b.is_ascii() {
			return (b.is_ascii_alphabetic() || b == b'_') as usize;
		}

		match Self::char_at(bytes, off) {
			Some((c, len)) if c == '_' || unicode_ident::is_xid_start(c) => len,
			_ => 0,
		}
	}

	/// The length of an exponent such as `e10` or `E-3` at the start of `bytes`.
	fn exponent_len(bytes: &[u8]) -> Option<usize> {
		let sign = match bytes {
			[b'e' | b'E', b'+' | b'-', ..] => 1,
			[b'e' | b'E', ..] => 0,
			_ => return None,
		};
		let count = bytes[1 + sign..]
			.iter()
			.take_while(|b| b.is_ascii_digit())
			.count();
		(count > 0).then_some(1 + sign + count)
	}

	#[inline(always)]
	fn continue_len(bytes: &[u8], off: usize) -> usize {
		let b = bytes[off];

		if b.is_ascii() {
			return (b.is_ascii_alphanumeric() || b == b'_') as usize;
		}

		match Self::char_at(bytes, off) {
			Some((c, len)) if c == '_' || unicode_ident::is_xid_continue(c) => len,
			_ => 0,
		}
	}

	#[inline(always)]
	fn utf8_len(lead: u8) -> usize {
		match lead {
			0xF0..=0xF7 => 4,
			0xE0..=0xEF => 3,
			0xC0..=0xDF => 2,
			_ => 1,
		}
	}

	#[inline(always)]
	fn fit_len(&self, off: usize, len: usize) -> usize {
		if len <= u16::MAX as usize {
			return len;
		}

		let map = self.fi.map();
		let mut n = u16::MAX as usize;
		while n > 1 && (map[off + n] & 0xC0) == 0x80 {
			n -= 1;
		}
		n
	}

	#[inline(always)]
	fn make(&self, off: usize, len: usize, kind: WK) -> Word {
		let fit = self.fit_len(off, len);
		let kind = if fit < len { WK::Unknown } else { kind };

		Word::new_safe(off, fit, self.fid, kind)
	}


	fn lex(&self, mut off: usize) -> (Option<Word>, usize) {
		let size = self.fi.map().len() - 8;

		loop {
			macro_rules! get {
				() => {
					match self.fi.map().get(off) {
						Some(val) => *val,
						None => return (None, off),
					}
				};
			}

			macro_rules! geti {
				($i:expr) => {
					match self.fi.map().get(off + $i) {
						Some(val) => *val,
						None => return (None, off),
					}
				};
			}

			// EOF
			if off >= size {
				return (None, off);
			}

			let knd = Lexer::kind(get!());

			// String
			match knd {
				CharKind::String => {
					let str_sym = get!();
					let legoff = off;
					off += 1;

					while off < size && get!() != str_sym {
						if get!() == b'\\' && off + 1 < size {
							off += 2;
						} else {
							off += 1;
						}
					}

					let kind = if off < size {
						off += 1;
						WK::String
					} else {
						WK::Unknown
					};

					return (Some(self.make(legoff, off - legoff, kind)), off);
				}

				CharKind::Ignored => {
					while off < size && Lexer::kind(get!()) == CharKind::Ignored {
						off += 1;
					}
					continue;
				}

				CharKind::Symbol => {
					let legoff = off;

					let (s, k) = match [geti!(0) as char, geti!(1) as char, geti!(2) as char] {
						// Comment
						['/', '/', _] => {
							while off < size && get!() != b'\n' {
								off += 1;
							}
							continue;
						}
						['/', '*', _] => {
							off += 2;
							let mut depth = 1;
							while off < size && depth > 0 {
								match [geti!(0) as char, geti!(1) as char] {
									['/', '*'] => {
										depth += 1;
										off += 2;
									}
									['*', '/'] => {
										depth -= 1;
										off += 2;
									}

									[..] => off += 1,
								}
							}

							// An unterminated block comment runs to the end of the file; report it as Unknown
							if depth > 0 {
								return (Some(self.make(legoff, off - legoff, WK::Unknown)), off);
							}

							continue;
						}

						// < >
						['<', '<', '='] => (3, WK::Lt2Eq),
						['<', '<', _] => (2, WK::Lt2),
						['<', '>', _] => (2, WK::LtGt),
						['<', '=', '>'] => (3, WK::LtEqGt),
						['<', '=', _] => (2, WK::LtEq),
						['<', '-', _] => (2, WK::ArrowLeft),
						['<', _, _] => (1, WK::Lt),

						['>', '>', '='] => (3, WK::Gt2Eq),
						['>', '>', _] => (2, WK::Gt2),
						['>', '<', _] => (2, WK::GtLt),
						['>', '=', '<'] => (3, WK::GtEqLt),
						['>', '=', _] => (2, WK::GtEq),
						['>', _, _] => (1, WK::Gt),

						// & | ^
						['&', '&', '='] => (3, WK::Amp2Eq),
						['&', '&', _] => (2, WK::Amp2),
						['&', '=', _] => (2, WK::AmpEq),
						['&', _, _] => (1, WK::Amp),

						['|', '|', '='] => (3, WK::Pipe2Eq),
						['|', '|', _] => (2, WK::Pipe2),
						['|', '=', _] => (2, WK::PipeEq),
						['|', _, _] => (1, WK::Pipe),

						['^', '^', '='] => (3, WK::Caret2Eq),
						['^', '^', _] => (2, WK::Caret2),
						['^', '=', _] => (2, WK::CaretEq),
						['^', _, _] => (1, WK::Caret),

						// + - * / %
						['+', '|', _] => (2, WK::AddPipe),
						['+', '=', _] => (2, WK::AddEq),
						['+', _, _] => (1, WK::Add),

						['-', '|', _] => (2, WK::SubPipe),
						['-', '>', _] => (2, WK::ArrowRight),
						['-', '=', _] => (2, WK::SubEq),
						['-', _, _] => (1, WK::Sub),

						['*', '|', _] => (2, WK::MulPipe),
						['*', '=', _] => (2, WK::MulEq),
						['*', _, _] => (1, WK::Mul),

						['/', '=', _] => (2, WK::DivEq),
						['/', _, _] => (1, WK::Div),

						['%', '=', _] => (2, WK::RemEq),
						['%', _, _] => (1, WK::Rem),

						// () [] {}
						['(', _, _] => (1, WK::ParenL),
						[')', _, _] => (1, WK::ParenR),
						['[', _, _] => (1, WK::BracketL),
						[']', _, _] => (1, WK::BracketR),
						['{', _, _] => (1, WK::BraceL),
						['}', _, _] => (1, WK::BraceR),

						// =
						['=', '=', _] => (2, WK::Eq2),
						['=', '>', _] => (2, WK::FatArrow),
						['=', _, _] => (1, WK::Eq),

						// . , : ;
						['.', '.', '.'] => (3, WK::Dot3),
						['.', '.', '='] => (3, WK::Dot2Eq),
						['.', '.', _] => (2, WK::Dot2),
						['.', _, _] => (1, WK::Dot),
						[',', _, _] => (1, WK::Comma),
						[':', ':', _] => (2, WK::Colon2),
						[':', _, _] => (1, WK::Colon),
						[';', _, _] => (1, WK::Semicolon),

						// !
						['!', '[', _] => (2, WK::BangAttr),
						['!', '=', _] => (2, WK::BangEq),
						['!', '!', _] => (2, WK::Bang2),
						['!', _, _] => (1, WK::Bang),

						// #
						['#', '[', _] => (2, WK::HashAttr),
						['#', _, _] => (1, WK::Hash),

						// @ ? ~ ` _
						['@', _, _] => (1, WK::At),
						['?', _, _] => (1, WK::Question),
						['~', _, _] => (1, WK::Tilde),
						['`', _, _] => (1, WK::Backtick),
						['_', _, _] => (1, WK::Underscore),

						[..] => (1, WK::Unknown),
					};


					off += s;

					return (Some(self.make(legoff, s, k)), off);
				}

				CharKind::Numeral => {
					let start = off;
					let bytes = &self.fi.map()[..size];

					off += 1;
					let mut has_dot = false;
					let mut has_exp = false;
					// Whether only digits came so far; `0x1e` and the `e` of a suffix are no exponent.
					let mut digits = true;

					while off < size {
						let b = bytes[off];
						let n = Self::continue_len(bytes, off);

						if digits && let Some(len) = Self::exponent_len(&bytes[off..]) {
							off += len;
							has_exp = true;
							digits = false;
						} else if n > 0 {
							digits &= b.is_ascii_digit();
							off += n;
						} else if b == b'.' && !has_dot && !has_exp {
							if off + 1 < size && bytes[off + 1].is_ascii_digit() {
								has_dot = true;
								off += 1;
							} else {
								break;
							}
						} else {
							break;
						}
					}

					return (
						Some(self.make(
							start,
							off - start,
							if has_dot || has_exp {
								WK::NumberPoint
							} else {
								WK::Number
							},
						)),
						off,
					);
				}

				CharKind::Word => {
					let start = off;
					let bytes = &self.fi.map()[..size];

					let first = bytes[start];

					if first == b'_' {
						let next_is_word = (start + 1 < size) && Self::continue_len(bytes, start + 1) > 0;
						if !next_is_word {
							off += 1;
							return (Some(self.make(start, 1, WK::Underscore)), off);
						}
					}

					let first_len = Self::start_len(bytes, start);

					if first_len > 0 {
						off += first_len;

						while off < size {
							let n = Self::continue_len(bytes, off);
							if n == 0 {
								break;
							}

							off += n;
						}

						let len = off - start;
						let slice = &bytes[start..off];

						let kind = match slice {
							b"if" => WK::If,
							b"else" => WK::Else,
							b"match" => WK::Match,
							b"loop" => WK::Loop,
							b"while" => WK::While,
							b"for" => WK::For,
							b"in" => WK::In,
							b"let" => WK::Let,
							b"var" => WK::Var,
							b"fun" => WK::Fun,
							b"prop" => WK::Prop,
							b"task" => WK::Task,

							b"using" => WK::Using,
							b"struct" => WK::Struct,
							b"dyn" => WK::Dyn,
							b"trait" => WK::Trait,
							b"enum" => WK::Enum,
							b"variant" => WK::Variant,
							b"flags" => WK::Flags,
							b"generic" => WK::Generic,
							b"mod" => WK::Mod,
							b"use" => WK::Use,
							b"impl" => WK::Impl,

							b"pub" => WK::Pub,
							b"priv" => WK::Priv,
							b"prot" => WK::Prot,
							b"crate" => WK::Crate,
							b"super" => WK::Super,
							b"mut" => WK::Mut,
							b"uniq" => WK::Uniq,
							b"reqs" => WK::Reqs,

							b"ret" => WK::Ret,
							b"break" => WK::Break,
							b"continue" => WK::Continue,

							b"unsafe" => WK::Unsafe,
							b"relaxed" => WK::Relaxed,
							b"volatile" => WK::Volatile,
							b"move" => WK::Move,

							b"true" => WK::True,
							b"false" => WK::False,
							b"undef" => WK::Undef,
							b"unreachable" => WK::Unreachable,

							b"self" => WK::SelfS,
							b"Self" => WK::SelfB,
							b"type" => WK::Type,
							b"as" => WK::As,

							_ => WK::Word,
						};

						return (Some(self.make(start, len, kind)), off);
					}

					let len = Self::utf8_len(first).min(size - start);
					off += len;

					return (Some(self.make(start, len, WK::Unknown)), off);
				}
			}
		}
	}
}
