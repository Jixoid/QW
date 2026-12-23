// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::ops::Range;
use std::path::Path;
use qwc_arena::Files;
use qwc_lexer::{Lexer, WK};
use qwc_diagnostic::Span;

use crate::guide::Guide;


pub(crate) struct Token {
	pub(crate) kind: WK,
	pub(crate) rng: Range<usize>,
}

pub(crate) struct Comment<'a> {
	pub(crate) text: &'a str,
	/// The line breaks between it and what is before.
	pub(crate) breaks: usize,
}

/// What is between two words.
#[derive(Default)]
pub(crate) struct Gap<'a> {
	pub(crate) comments: Vec<Comment<'a>>,
	/// The line breaks after the last comment.
	pub(crate) breaks: usize,
	pub(crate) is_empty: bool,
}

impl Gap<'_> {
	pub(crate) fn has_break(&self) -> bool {
		self.breaks > 0 || self.comments.iter().any(|it| it.breaks > 0)
	}
}


/// A text as its words and what is between them.
pub(crate) struct Source<'a> {
	pub(crate) text: &'a str,
	pub(crate) tokens: Vec<Token>,
	/// The bracket that belongs to the one at an index.
	pub(crate) pair: Vec<Option<usize>>,
}

impl<'a> Source<'a> {
	pub(crate) fn new(text: &'a str) -> Self {
		let mut far = Files::default();
		let fid = far.add_buffer(Path::new("<text>"), text.as_bytes().to_vec());
		let mut lex = Lexer::new(far.get(fid));
		let mut tokens = vec![];
		while let Some(word) = lex.get_safe() {
			tokens.push(Token {
				kind: word.kind(),
				rng: Span::from(word).range(),
			});
		}

		let mut pair = vec![None; tokens.len()];
		let mut open = vec![];
		for (at, token) in tokens.iter().enumerate() {
			if Self::opens(token.kind) {
				open.push(at);
			} else if Self::closes(token.kind)
				&& let Some(start) = open.pop()
			{
				pair[start] = Some(at);
				pair[at] = Some(start);
			}
		}
		Self { text, tokens, pair }
	}

	pub(crate) fn opens(kind: WK) -> bool {
		matches!(
			kind,
			WK::ParenL | WK::BracketL | WK::BraceL | WK::BangAttr | WK::HashAttr
		)
	}

	pub(crate) fn closes(kind: WK) -> bool {
		matches!(kind, WK::ParenR | WK::BracketR | WK::BraceR)
	}

	pub(crate) fn len(&self) -> usize {
		self.tokens.len()
	}

	pub(crate) fn kind(&self, at: usize) -> WK {
		self.tokens[at].kind
	}

	pub(crate) fn is(&self, at: usize, kind: WK) -> bool {
		self.tokens.get(at).is_some_and(|token| token.kind == kind)
	}

	pub(crate) fn before(&self, at: usize, kind: WK) -> bool {
		at > 0 && self.is(at - 1, kind)
	}

	pub(crate) fn str(&self, at: usize) -> &'a str {
		&self.text[self.tokens[at].rng.clone()]
	}

	/// The word that starts at `off`.
	pub(crate) fn at(&self, off: usize) -> Option<usize> {
		self
			.tokens
			.binary_search_by_key(&off, |token| token.rng.start)
			.ok()
	}

	/// The last word that ends at `off` or before it.
	pub(crate) fn last_by(&self, off: usize) -> Option<usize> {
		self
			.tokens
			.partition_point(|token| token.rng.end <= off)
			.checked_sub(1)
	}

	/// The first `kind` from `at` on.
	pub(crate) fn find(&self, at: usize, kind: WK) -> Option<usize> {
		(at..self.len()).find(|&at| self.is(at, kind))
	}

	/// What is before the word `at`, or after all of them.
	pub(crate) fn gap(&self, at: usize) -> Gap<'a> {
		let start = at
			.checked_sub(1)
			.map_or(0, |last| self.tokens[last].rng.end);
		let end = self
			.tokens
			.get(at)
			.map_or(self.text.len(), |token| token.rng.start);
		let text = &self.text[start..end];

		let mut gap = Gap {
			is_empty: text.is_empty(),
			..Default::default()
		};
		let mut rest = text;
		loop {
			let body = rest.trim_start();
			let breaks = rest[..rest.len() - body.len()].matches('\n').count();
			if body.is_empty() {
				gap.breaks = breaks;
				return gap;
			}
			let len = match body.starts_with("//") {
				true => body.find('\n').unwrap_or(body.len()),
				false => Self::block_comment(body),
			};
			gap.comments.push(Comment {
				text: body[..len].trim_end(),
				breaks,
			});
			rest = &body[len..];
		}
	}

	fn block_comment(text: &str) -> usize {
		let (mut depth, mut at) = (0, 0);
		loop {
			match text.as_bytes().get(at..at + 2) {
				Some(b"/*") => (depth, at) = (depth + 1, at + 2),
				Some(b"*/") => (depth, at) = (depth - 1, at + 2),
				Some(_) => at += 1,
				None => return text.len(),
			}
			if depth == 0 {
				return at;
			}
		}
	}

	/// Where the attribute right before `at` starts.
	pub(crate) fn attr_before(&self, at: usize) -> Option<usize> {
		let last = at.checked_sub(1)?;
		let open = self.pair[last]?;
		(open < last && self.is(open, WK::BangAttr)).then_some(open)
	}

	/// Whether the word `at` is the comma after the last requirement of a `generic`.
	pub(crate) fn ends_reqs(&self, at: usize) -> bool {
		if !self.is(at, WK::Comma) || !self.is(at + 1, WK::BraceL) {
			return false;
		}
		let mut at = at;
		while let Some(last) = at.checked_sub(1) {
			match self.kind(last) {
				WK::Reqs => return true,
				WK::Semicolon | WK::BraceL | WK::BraceR => return false,
				kind if Self::opens(kind) => return false,
				kind if Self::closes(kind) => at = self.pair[last].unwrap_or(last),
				_ => at = last,
			}
		}
		false
	}

	/// Whether both have the same words and comments, but for a comma that ends a list.
	pub(crate) fn same_code(&self, guide: &Guide, other: &Source, others: &Guide) -> bool {
		self.essence(guide) == other.essence(others)
	}

	fn essence(&self, guide: &Guide) -> (Vec<&str>, Vec<String>) {
		let mut words = vec![];
		let mut commas = vec![0];
		for at in 0..self.len() {
			let kind = self.kind(at);
			if Self::opens(kind) {
				commas.push(0);
			} else if Self::closes(kind) {
				commas.pop();
			}
			if self.ends_reqs(at) {
				continue;
			}
			if kind == WK::Comma && !guide.angled.contains(&at) {
				// `(a,)` is not `(a)`.
				let ends = self
					.tokens
					.get(at + 1)
					.is_some_and(|next| Self::closes(next.kind));
				let alone = self.is(at + 1, WK::ParenR) && commas.last() == Some(&0);
				if ends && !alone {
					continue;
				}
				if let Some(count) = commas.last_mut() {
					*count += 1;
				}
			}
			words.push(self.str(at));
		}
		let gaps = (0..=self.len()).map(|at| self.gap(at));
		let comments = gaps
			.flat_map(|gap| gap.comments)
			.map(|it| it.text.replace('\r', ""));
		(words, comments.collect())
	}
}
