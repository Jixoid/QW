// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::cell::RefCell;
use rustc_hash::FxHashMap;
use qwc_lexer::WK;

use crate::{
	guide::{Brace, Guide, Role, StretchKind},
	print::{Op, Printer},
	source::Source,
};


/// How words follow each other in some brackets.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
	/// Statements or items, a line for each.
	Lines(Brace),
	/// A list that breaks after its commas.
	List,
	/// The same, for the cases of a type: their attributes have lines of their own.
	Cases,
	/// Like `List`, with as many on a line as fit.
	Fill,
	Plain,
}

/// An open group.
#[derive(Default)]
struct Group {
	/// Its place in the output.
	at: usize,
	forced: bool,
	/// Something in it is broken.
	holds_broken: bool,
	/// Something in it other than its last element is.
	holds_early: bool,
}


/// Decides what stands between the words and where lines can break.
pub(crate) struct Layout<'a> {
	src: &'a Source<'a>,
	guide: &'a Guide,
	ops: Vec<Op<'a>>,
	groups: Vec<Group>,
	/// The spans that are open, by their last words.
	spans: Vec<(usize, StretchKind)>,
	/// The width of the space before the `=` of a case, by its place.
	pads: FxHashMap<usize, usize>,
	joined: RefCell<FxHashMap<(&'a str, &'a str), bool>>,
}

impl<'a> Layout<'a> {
	/// The longest elements that share lines in a broken list.
	const SHORT: usize = 12;

	pub(crate) fn new(src: &'a Source<'a>, guide: &'a Guide) -> Self {
		Self {
			src,
			guide,
			ops: vec![],
			groups: vec![Group::default()],
			spans: vec![],
			pads: Default::default(),
			joined: Default::default(),
		}
	}

	pub(crate) fn print(mut self) -> String {
		let end = self.src.len();
		if end > 0 {
			self.comments(0, 2);
			self.run(0, end, Flow::Lines(Brace::Items), 2);
		}
		self.tail(end, 2);
		Printer::print(self.ops)
	}


	// Groups

	fn open(&mut self) {
		self.groups.push(Group {
			at: self.ops.len(),
			..Default::default()
		});
		self.ops.push(Op::Open { forced: false });
	}

	fn close(&mut self) {
		let group = self.groups.pop().unwrap();
		if let Op::Open { forced } = &mut self.ops[group.at] {
			*forced = group.forced;
		}
		self.ops.push(Op::Close);
		self.groups.last_mut().unwrap().holds_broken |= group.forced || group.holds_broken;
	}

	fn force(&mut self) {
		self.groups.last_mut().unwrap().forced = true;
	}

	fn hard(&mut self, blanks: usize) {
		self.force();
		self.ops.push(Op::Hard { blanks });
	}


	// Between words

	/// The comments before the word `at` and the lines they stand on. Gives whether there are
	/// any; what follows them is placed too.
	fn comments(&mut self, at: usize, blanks: usize) -> bool {
		let gap = self.src.gap(at);
		if gap.comments.is_empty() {
			return false;
		}
		let first = at == 0 || Source::opens(self.src.kind(at - 1));
		for (idx, comment) in gap.comments.iter().enumerate() {
			if comment.breaks > 0 {
				let blanks = if first && idx == 0 {
					0
				} else {
					blanks.min(comment.breaks - 1)
				};
				self.hard(blanks);
			} else if self.after_line_comment() {
				self.hard(0);
			} else if at > 0 || idx > 0 {
				self.ops.push(Op::Space);
			}
			self.ops.push(Op::Comment(comment.text));
		}
		match gap.breaks {
			0 => self.ops.push(Op::Space),
			breaks => self.hard(blanks.min(breaks - 1)),
		}
		true
	}

	fn after_line_comment(&self) -> bool {
		matches!(self.ops.last(), Some(Op::Comment(text)) if text.starts_with("//"))
	}

	/// The comments before the end of some brackets or of the text, or before a comma, which
	/// they are put after.
	fn tail(&mut self, at: usize, blanks: usize) {
		for comment in &self.src.gap(at).comments {
			match comment.breaks {
				0 if self.after_line_comment() => self.hard(0),
				0 => self.ops.push(Op::Space),
				breaks => self.hard(blanks.min(breaks - 1)),
			}
			self.ops.push(Op::Comment(comment.text));
			if comment.text.starts_with("//") {
				self.force();
			}
		}
	}

	/// A line for what starts at `at`, unless comments bring their own.
	fn line(&mut self, at: usize, flat: &'static str, blanks: usize) {
		let gap = self.src.gap(at);
		if gap.comments.is_empty() {
			let blanks = blanks.min(gap.breaks.saturating_sub(1));
			self.ops.push(Op::Line { flat, blanks });
			return;
		}
		if gap.has_break() || self.after_line_comment() {
			self.comments(at, blanks);
			return;
		}
		// `a, /* x */ b`: the comment goes with what follows.
		self.ops.push(Op::Line { flat, blanks: 0 });
		for comment in gap.comments {
			self.ops.push(Op::Comment(comment.text));
			self.ops.push(Op::Space);
		}
	}

	/// What stands between the words `at - 1` and `at` in `flow`.
	fn between(&mut self, at: usize, flow: Flow, blanks: usize) {
		let last = self.src.kind(at - 1);
		let ends = match flow {
			Flow::Lines(brace) => self.is_start(at, brace),
			Flow::List | Flow::Cases | Flow::Fill => {
				last == WK::Comma && !self.guide.angled.contains(&(at - 1))
			}
			Flow::Plain => false,
		};
		if ends {
			let moved = matches!(self.ops.last(), Some(Op::Comment(_)));
			if flow != Flow::Fill || moved || !self.src.gap(at).comments.is_empty() {
				self.line(at, " ", blanks);
			} else {
				self.ops.push(Op::Fill);
			}
			return;
		}

		let after_generic = self.guide.after_generic.contains(&at);
		let own_line = self.ends_attr(at, flow) || after_generic && self.src.is(at, WK::BangAttr);
		if own_line || after_generic && self.src.gap(at).has_break() {
			self.comments(at, 0);
			if !matches!(self.ops.last(), Some(Op::Hard { .. })) {
				self.hard(0);
			}
			return;
		}
		if self.guide.breaks.contains(&at) {
			let flat = if self.space(at) { " " } else { "" };
			self.line(at, flat, 0);
			return;
		}
		if self.comments(at, 0) {
			return;
		}
		if let Some(&width) = self.pads.get(&at) {
			self.ops.push(Op::Pad(width));
		} else if self.space(at) {
			self.ops.push(Op::Space);
		}
	}

	/// Whether an attribute of a whole item, statement or case ends before `at`; those of
	/// parameters and types stay with them.
	fn ends_attr(&self, at: usize, flow: Flow) -> bool {
		let mut at = at;
		while let Some(open) = self.src.attr_before(at) {
			let first = open == 0
				|| Source::opens(self.src.kind(open - 1))
				|| self.guide.after_generic.contains(&open);
			let leads = match flow {
				Flow::Lines(brace) => first || self.is_start(open, brace),
				Flow::Cases => first || self.src.is(open - 1, WK::Comma),
				_ => return false,
			};
			if leads {
				return true;
			}
			at = open;
		}
		false
	}

	/// Whether a statement or an item starts at `at`.
	fn is_start(&self, at: usize, brace: Brace) -> bool {
		let last = self.src.kind(at - 1);
		if matches!(brace, Brace::Code | Brace::Body) {
			return match last {
				WK::Semicolon => true,
				WK::BraceR => self.guide.statements.contains(&at),
				_ => false,
			};
		}
		match last {
			WK::Semicolon => true,
			WK::BraceR => {
				let open = self.src.pair[at - 1].unwrap();
				let ends = matches!(self.brace(open), Brace::Body | Brace::Items | Brace::Cases);
				ends && !self.src.is(at, WK::Semicolon)
			}
			// `pub:`
			WK::Colon => {
				at > 1
					&& matches!(
						self.src.kind(at - 2),
						WK::Pub | WK::Priv | WK::Prot | WK::Crate | WK::Super
					)
			}
			_ => false,
		}
	}

	/// Whether there is a space before the word `at`.
	fn space(&self, at: usize) -> bool {
		let tight = !self.wants_space(at);
		if !tight || self.src.gap(at).is_empty {
			return !tight;
		}
		// `! !x` is not `!!x`.
		self.joins(self.src.str(at - 1), self.src.str(at))
	}

	fn joins(&self, a: &'a str, b: &'a str) -> bool {
		let mut joined = self.joined.borrow_mut();
		*joined.entry((a, b)).or_insert_with(|| {
			let text = format!("{a}{b}");
			let both = Source::new(&text);
			both.len() != 2 || both.str(0) != a
		})
	}

	fn wants_space(&self, at: usize) -> bool {
		let (a, b) = (self.src.kind(at - 1), self.src.kind(at));
		let (role_a, role_b) = (self.guide.role(at - 1), self.guide.role(at));
		if role_b == Some(Role::Infix) {
			return true;
		}
		if self.guide.apart.contains(&at) || role_a == Some(Role::Infix) {
			return !matches!(b, WK::Gt | WK::Gt2);
		}
		if role_b == Some(Role::Joint) || matches!(role_a, Some(Role::Joint | Role::Prefix)) {
			return false;
		}
		if role_a == Some(Role::ClosureEnd) {
			return true;
		}
		if matches!(role_b, Some(Role::Postfix | Role::ClosureEnd)) && b != WK::Pipe2 {
			return false;
		}

		let postfix = role_a == Some(Role::Postfix);
		let joint = matches!(
			a,
			WK::ParenL
				| WK::BracketL
				| WK::BangAttr
				| WK::HashAttr
				| WK::Lt
				| WK::Dot
				| WK::Colon2
				| WK::Dot2
				| WK::Dot2Eq
				| WK::Dot3
				| WK::Bang
				| WK::Bang2
				| WK::Amp
				| WK::Amp2
				| WK::Caret
				| WK::Caret2
				| WK::Question
				| WK::At
				| WK::Tilde
				| WK::Hash
				| WK::Backtick
		);
		if joint && !postfix {
			return a == WK::Bang && b == WK::BraceL;
		}
		if matches!(
			b,
			WK::Comma
				| WK::Semicolon
				| WK::ParenR
				| WK::BracketR
				| WK::Gt
				| WK::Gt2
				| WK::Colon
				| WK::Dot
				| WK::Colon2
		) {
			// `[f32 *]`
			return a == WK::Mul && b == WK::BracketR;
		}
		if !postfix && self.leads(a) {
			let is_call = matches!(a, WK::Fun | WK::Task) && b == WK::ParenL;
			return !is_call && !(a == WK::Generic && b == WK::Lt);
		}
		!matches!(
			b,
			WK::ParenL | WK::BracketL | WK::Lt | WK::Dot2 | WK::Dot2Eq | WK::Dot3
		)
	}

	/// Whether a space follows `kind` whatever comes: it is not the end of a value or type.
	fn leads(&self, kind: WK) -> bool {
		!matches!(
			kind,
			WK::Number
				| WK::NumberPoint
				| WK::String
				| WK::Word
				| WK::Underscore
				| WK::ParenR
				| WK::BracketR
				| WK::BraceR
				| WK::Gt
				| WK::Gt2
				| WK::Crate
				| WK::Super
				| WK::True
				| WK::False
				| WK::Undef
				| WK::Unreachable
				| WK::SelfB
				| WK::SelfS
		)
	}


	// Words

	/// The words from `start` to `end`; what is before the first is already placed.
	fn run(&mut self, start: usize, end: usize, flow: Flow, blanks: usize) {
		let mut at = start;
		while at < end {
			if at > start {
				let is_head = self.end_spans(at - 1);
				if is_head && self.src.is(at, WK::BraceL) {
					if !self.comments(at, 0) {
						self.ops.push(Op::Line {
							flat: " ",
							blanks: 0,
						});
					}
					self.close();
				} else {
					if is_head {
						self.close();
					}
					self.between(at, flow, blanks);
				}
			}
			for span in self.guide.spans.get(&at).into_iter().flatten() {
				self.spans.push((span.end, span.kind));
				self.open();
				if span.kind != StretchKind::If {
					self.ops.push(Op::Indent);
				}
			}

			at = match self.src.pair[at] {
				Some(close) if close > at => {
					self.brackets(at, close);
					close + 1
				}
				_ if self.src.ends_reqs(at) => at + 1,
				_ => {
					self.ops.push(Op::Text(self.src.str(at)));
					at + 1
				}
			};
		}
		if end > start && self.end_spans(end - 1) {
			self.close();
		}
	}

	/// Closes the spans whose last word is `at`. Gives whether the last of them is a head, which
	/// is left open.
	fn end_spans(&mut self, at: usize) -> bool {
		while let Some(&(end, kind)) = self.spans.last()
			&& end == at
		{
			self.spans.pop();
			if kind != StretchKind::If {
				self.ops.push(Op::Dedent);
			}
			if kind == StretchKind::Reqs {
				self.ops.push(Op::Comma);
			}
			if matches!(kind, StretchKind::Head | StretchKind::Reqs) {
				return true;
			}
			let forced = kind == StretchKind::If && self.groups.last().unwrap().holds_broken;
			if forced {
				self.force();
			}
			// What does not fit because of a chain breaks around it; so does one with comments.
			let forced = kind == StretchKind::Chain && self.groups.last().unwrap().forced;
			self.close();
			if forced {
				self.force();
			}
		}
		false
	}

	fn brace(&self, open: usize) -> Brace {
		if let Some(&brace) = self.guide.braces.get(&open) {
			return brace;
		}
		// What is left are views, `use` lists and the bodies of items.
		let mut at = open;
		while at > 0 {
			match self.src.kind(at - 1) {
				WK::Amp | WK::Colon2 | WK::Use => return Brace::List,
				WK::BraceL | WK::Comma => at -= 1,
				_ => break,
			}
		}
		Brace::Items
	}

	fn brackets(&mut self, open: usize, close: usize) {
		self.ops.push(Op::Text(self.src.str(open)));
		if open + 1 == close && self.src.gap(close).comments.is_empty() {
			self.ops.push(Op::Text(self.src.str(close)));
			return;
		}
		match self.src.is(open, WK::BraceL) {
			true => match self.brace(open) {
				Brace::List | Brace::Cases => self.list(open, close),
				brace => self.block(open, close, brace),
			},
			false => self.list(open, close),
		}
		self.ops.push(Op::Text(self.src.str(close)));
	}

	fn block(&mut self, open: usize, close: usize, brace: Brace) {
		let in_if = self.guide.if_blocks.contains(&open);
		if !in_if {
			self.open();
		}

		// What is written on one line may stay there.
		let one_line = match self.src.gap(open + 1).has_break() {
			true => false,
			false if brace != Brace::Items && self.count(open, close, brace) <= 1 => true,
			false => !(open + 1..=close).any(|at| self.src.gap(at).has_break()),
		};
		if !one_line {
			self.force();
		}

		self.ops.push(Op::Indent);
		if open + 1 < close {
			self.line(open + 1, " ", 0);
			self.run(open + 1, close, Flow::Lines(brace), 1);
		}
		self.tail(close, 1);
		self.ops.push(Op::Dedent);
		self.ops.push(Op::Line {
			flat: " ",
			blanks: 0,
		});

		if self.groups.last().unwrap().holds_broken {
			self.force();
		}
		if !in_if {
			self.close();
		}
	}

	/// The statements in a block.
	fn count(&self, open: usize, close: usize, brace: Brace) -> usize {
		let mut count = 1;
		let mut at = open + 1;
		while at < close {
			count += (at > open + 1 && self.is_start(at, brace)) as usize;
			at = match self.src.pair[at] {
				Some(end) if end > at => end + 1,
				_ => at + 1,
			};
		}
		count
	}

	/// The places of the commas between the elements of a list, and whether it ends with one.
	fn commas(&self, open: usize, close: usize) -> (Vec<usize>, bool) {
		let mut commas = vec![];
		let mut at = open + 1;
		while at < close {
			if self.src.is(at, WK::Comma) && !self.guide.angled.contains(&at) {
				commas.push(at);
			}
			at = match self.src.pair[at] {
				Some(end) if end > at => end + 1,
				_ => at + 1,
			};
		}
		let ends = commas.last() == Some(&(close - 1));
		if ends {
			commas.pop();
		}
		(commas, ends)
	}

	/// Whether the brackets have a `;` between their elements.
	fn repeats(&self, open: usize, close: usize) -> bool {
		let mut at = open + 1;
		while at < close {
			if self.src.is(at, WK::Semicolon) {
				return true;
			}
			at = match self.src.pair[at] {
				Some(end) if end > at => end + 1,
				_ => at + 1,
			};
		}
		false
	}

	fn list(&mut self, open: usize, close: usize) {
		let braces = self.src.is(open, WK::BraceL);
		let (commas, ends) = self.commas(open, close);
		let comments =
			!self.src.gap(open + 1).comments.is_empty() || !self.src.gap(close).comments.is_empty();

		// `f(S { .. })` and `f(g(..))` break where the inner brackets do.
		let whole = commas.is_empty() && !ends && !comments && !braces;
		let hugs = whole && {
			let tail = self.src.pair[close - 1].is_some_and(|start| start > open && start < close - 1);
			let chain = self.guide.spans.get(&(open + 1)).into_iter().flatten();
			tail && !chain.into_iter().any(|span| span.end == close - 1)
		};
		if hugs {
			self.run(open + 1, close, Flow::Plain, 0);
			return;
		}

		let one = commas.is_empty() && !braces;
		// `[a, b; 4]`
		let takes_comma = !one && !self.repeats(open, close);
		let end = if ends && !one { close - 1 } else { close };
		let bounds: Vec<usize> = std::iter::once(open).chain(commas).chain([end]).collect();
		let short = |pair: &[usize]| {
			let words = pair[0] + 1..pair[1];
			let len: usize = words.clone().map(|at| self.src.str(at).len() + 1).sum();
			let plain = |at: usize| self.src.gap(at).comments.is_empty();
			len <= Self::SHORT + 1 && words.clone().skip(1).all(plain)
		};
		let paren = self.src.is(open, WK::ParenL);
		let in_attr = paren && open > 1 && self.src.is(open - 2, WK::BangAttr);
		let fills =
			(!paren || in_attr) && (!braces || self.in_use(open)) && bounds.windows(2).all(short);
		let cases = braces && self.brace(open) == Brace::Cases;
		if cases {
			self.align(&bounds);
		}
		let flow = match () {
			_ if fills => Flow::Fill,
			_ if cases => Flow::Cases,
			_ => Flow::List,
		};

		self.open();
		if braces && self.src.gap(open + 1).has_break() && !self.in_use(open) {
			self.force();
		}
		self.ops.push(Op::Indent);
		// `S { a: 1 }`, but `use a::{b, c}` and `&{a} T`.
		let pad = if braces && self.guide.braces.contains_key(&open) {
			" "
		} else {
			""
		};
		if open + 1 < close {
			self.line(open + 1, pad, 0);
			for (idx, pair) in bounds.windows(2).enumerate() {
				let start = if idx == 0 { pair[0] + 1 } else { pair[0] };
				let before = std::mem::take(&mut self.groups.last_mut().unwrap().holds_broken);
				self.groups.last_mut().unwrap().holds_early |= before;
				if idx > 0 {
					self.ops.push(Op::Text(","));
					self.tail(start, 0);
					self.between(start + 1, flow, braces as usize);
				}
				self.run(start + (idx > 0) as usize, pair[1], flow, braces as usize);
			}
			if takes_comma {
				self.ops.push(Op::Comma);
			}
			if end < close {
				self.tail(close - 1, 0);
			}
		}
		self.tail(close, braces as usize);
		self.ops.push(Op::Dedent);
		self.ops.push(Op::Line {
			flat: pad,
			blanks: 0,
		});

		let group = self.groups.last().unwrap();
		if group.holds_early
			|| (group.holds_broken && !paren && bounds.len() > 2 || group.holds_broken && braces)
		{
			self.force();
		}
		self.groups.last_mut().unwrap().holds_broken |= self.groups.last().unwrap().holds_early;
		self.close();
	}

	/// Puts the `=` of the cases under each other.
	fn align(&mut self, bounds: &[usize]) {
		let mut signs = vec![];
		for pair in bounds.windows(2) {
			let mut name = pair[0] + 1;
			while self.src.is(name, WK::BangAttr) {
				name = self.src.pair[name].unwrap() + 1;
			}
			if name + 1 < pair[1] && self.src.is(name + 1, WK::Eq) {
				signs.push((name + 1, self.src.str(name).chars().count()));
			}
		}
		let longest = signs.iter().map(|&(_, width)| width).max().unwrap_or(0);
		let pads = signs.iter().map(|&(at, width)| (at, longest - width + 1));
		self.pads.extend(pads);
	}

	/// The lists of `use` fill their lines whatever breaks they were written with.
	fn in_use(&self, open: usize) -> bool {
		!self.guide.braces.contains_key(&open)
	}
}
