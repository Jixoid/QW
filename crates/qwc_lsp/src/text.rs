// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::ops::Range;
use tower_lsp::lsp_types::{self as lsp, Position, SelectionRange};

use crate::complete::Cursor;


/// How offsets in the text last analysed map to the text in the editor.
pub(crate) struct Shift {
	prefix: usize,
	old_tail: usize,
	delta: isize,
}

impl Shift {
	pub(crate) fn new(old: &[u8], new: &[u8]) -> Self {
		let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
		let max = old.len().min(new.len()) - prefix;
		let suffix = old
			.iter()
			.rev()
			.zip(new.iter().rev())
			.take(max)
			.take_while(|(a, b)| a == b)
			.count();
		Self {
			prefix,
			old_tail: old.len() - suffix,
			delta: new.len() as isize - old.len() as isize,
		}
	}

	pub(crate) fn map(&self, off: usize) -> Option<usize> {
		if off <= self.prefix {
			Some(off)
		} else if off >= self.old_tail {
			Some((off as isize + self.delta) as usize)
		} else {
			None
		}
	}

	/// Where a place of the old text is now, if nothing in it changed.
	pub(crate) fn range(&self, rng: Range<usize>) -> Option<Range<usize>> {
		if rng.end > self.prefix && rng.start < self.old_tail {
			return None;
		}
		let start = match rng.end <= self.prefix {
			true => rng.start,
			false => (rng.start as isize + self.delta) as usize,
		};
		Some(start..start + rng.len())
	}
}


/// A text with its lines, to go between offsets and the editor's positions.
pub(crate) struct Text<'a> {
	text: &'a str,
	lines: Vec<usize>,
}

impl<'a> Text<'a> {
	pub(crate) fn new(text: &'a str) -> Self {
		let starts = text.match_indices('\n').map(|(at, _)| at + 1);
		Self {
			text,
			lines: std::iter::once(0).chain(starts).collect(),
		}
	}

	pub(crate) fn offset(&self, pos: Position) -> usize {
		let Some(&start) = self.lines.get(pos.line as usize) else {
			return self.text.len();
		};
		let line = self.text[start..].split('\n').next().unwrap_or("");
		start + Cursor::byte_col(line, pos.character)
	}

	pub(crate) fn position(&self, off: usize) -> Position {
		let off = self.text.floor_char_boundary(off);
		let line = self.lines.partition_point(|&start| start <= off) - 1;
		let col = self.text[self.lines[line]..off].encode_utf16().count();
		Position::new(line as u32, col as u32)
	}

	pub(crate) fn range(&self, rng: Range<usize>) -> lsp::Range {
		lsp::Range::new(self.position(rng.start), self.position(rng.end))
	}

	/// `text` after an edit the editor describes.
	pub(crate) fn edit(text: String, change: lsp::TextDocumentContentChangeEvent) -> String {
		let Some(range) = change.range else {
			return change.text;
		};
		let lines = Text::new(&text);
		let (start, end) = (lines.offset(range.start), lines.offset(range.end));
		format!(
			"{}{}{}",
			&text[..start],
			change.text,
			&text[end.max(start)..]
		)
	}
}


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PieceKind {
	Word,
	LineComment,
	BlockComment,
	Literal,
	Open,
	Close,
}

#[derive(Clone, Debug)]
pub(crate) struct Piece {
	pub(crate) kind: PieceKind,
	pub(crate) rng: Range<usize>,
}

impl Piece {
	/// The words, comments, literals and brackets of `text`, which may be broken code.
	pub(crate) fn all(text: &str) -> Vec<Self> {
		let bytes = text.as_bytes();
		let mut out = vec![];
		let mut at = 0;
		while let Some(ch) = text[at..].chars().next() {
			let rest = &text[at..];
			let (kind, len) = if rest.starts_with("//") {
				(
					Some(PieceKind::LineComment),
					rest.find('\n').unwrap_or(rest.len()),
				)
			} else if rest.starts_with("/*") {
				(Some(PieceKind::BlockComment), Self::block_comment(rest))
			} else if ch == '"' || ch == '\'' {
				(Some(PieceKind::Literal), Self::quoted(&bytes[at..]))
			} else if Cursor::is_word(ch) {
				let len = rest.find(|c| !Cursor::is_word(c)).unwrap_or(rest.len());
				let kind = match ch.is_ascii_digit() {
					true => PieceKind::Literal,
					false => PieceKind::Word,
				};
				(Some(kind), len)
			} else {
				let kind = match ch {
					'(' | '[' | '{' => Some(PieceKind::Open),
					')' | ']' | '}' => Some(PieceKind::Close),
					_ => None,
				};
				(kind, ch.len_utf8())
			};
			let end = text.ceil_char_boundary(at + len);
			if let Some(kind) = kind {
				out.push(Self { kind, rng: at..end });
			}
			at = end;
		}
		out
	}

	fn block_comment(text: &str) -> usize {
		let (mut depth, mut at) = (0, 0);
		while at < text.len() {
			let two = text.as_bytes().get(at..at + 2);
			match two {
				Some(b"/*") => (depth, at) = (depth + 1, at + 2),
				Some(b"*/") => (depth, at) = (depth - 1, at + 2),
				_ => at += 1,
			}
			if depth == 0 {
				return at;
			}
		}
		text.len()
	}

	/// The length of the literal at the start of `text`; one that is not closed ends with its line.
	fn quoted(text: &[u8]) -> usize {
		let mut at = 1;
		while at < text.len() {
			match text[at] {
				b'\\' => at += 1,
				b'\n' if text[0] == b'\'' => return at,
				b if b == text[0] => return at + 1,
				_ => {}
			}
			at += 1;
		}
		text.len()
	}

	/// The brackets of `pieces` that belong together, as the places of both in the text.
	pub(crate) fn pairs(pieces: &[Self]) -> Vec<Range<usize>> {
		let mut open = vec![];
		let mut out = vec![];
		for piece in pieces {
			match piece.kind {
				PieceKind::Open => open.push(piece.rng.start),
				PieceKind::Close => {
					if let Some(start) = open.pop() {
						out.push(start..piece.rng.end);
					}
				}
				_ => {}
			}
		}
		out
	}
}


pub(crate) struct Structure;

impl Structure {
	/// What an editor can fold: brackets over several lines, comments and groups of `use`.
	pub(crate) fn folds(text: &str) -> Vec<lsp::FoldingRange> {
		let lines = Text::new(text);
		let pieces = Piece::all(text);
		let line = |off| lines.position(off).line;
		let fold = |start: u32, end: u32, kind| lsp::FoldingRange {
			start_line: start,
			end_line: end,
			kind,
			..Default::default()
		};

		let mut out: Vec<_> = Piece::pairs(&pieces)
			.into_iter()
			.map(|pair| (line(pair.start), line(pair.end - 1)))
			.filter(|(start, end)| end > &(start + 1))
			.map(|(start, end)| fold(start, end - 1, None))
			.collect();

		let mut groups: Vec<(u32, u32, lsp::FoldingRangeKind)> = vec![];
		let mut add = |start: u32, end: u32, kind: lsp::FoldingRangeKind| match groups.last_mut() {
			Some(last) if last.2 == kind && last.1 + 1 == start => last.1 = end,
			_ => groups.push((start, end, kind)),
		};
		for (at, row) in text.lines().enumerate() {
			let row = row.trim_start();
			let at = at as u32;
			if row.starts_with("//") {
				add(at, at, lsp::FoldingRangeKind::Comment);
			} else if row.starts_with("use ") || row.starts_with("pub use ") {
				let start = lines.lines[at as usize];
				let end = text[start..].find(';').map_or(at, |len| line(start + len));
				add(at, end, lsp::FoldingRangeKind::Imports);
			}
		}
		for piece in pieces
			.iter()
			.filter(|it| it.kind == PieceKind::BlockComment)
		{
			let kind = lsp::FoldingRangeKind::Comment;
			groups.push((line(piece.rng.start), line(piece.rng.end), kind));
		}
		let groups = groups.into_iter().filter(|(start, end, _)| end > start);
		out.extend(groups.map(|(start, end, kind)| fold(start, end, Some(kind))));
		out
	}

	/// The word at `pos`, then what is around it, bracket by bracket, up to the whole text.
	pub(crate) fn selection(text: &str, pos: Position) -> SelectionRange {
		let lines = Text::new(text);
		let off = lines.offset(pos);
		let pieces = Piece::all(text);
		let holds = |rng: &Range<usize>| rng.start <= off && off <= rng.end;

		let whole = 0..text.len();
		let mut around = vec![whole];
		let mut pairs = Piece::pairs(&pieces);
		pairs.retain(holds);
		pairs.sort_by_key(|pair| std::cmp::Reverse(pair.len()));
		for pair in pairs {
			let statement = Self::statement(text, &pieces, &pair);
			let inner = pair.start + 1..pair.end - 1;
			around.push(statement);
			around.push(pair);
			if holds(&inner) {
				around.push(inner);
			}
		}
		let line_start = text[..off].rfind('\n').map_or(0, |at| at + 1);
		let line_end = text[off..].find('\n').map_or(text.len(), |len| off + len);
		let row = &text[line_start..line_end];
		let indent = row.len() - row.trim_start().len();
		around.push(line_start + indent..line_start + row.trim_end().len().max(indent));
		around.extend(
			pieces
				.iter()
				.filter(|it| !matches!(it.kind, PieceKind::Open | PieceKind::Close))
				.map(|it| it.rng.clone())
				.filter(holds),
		);

		let mut out: Option<SelectionRange> = None;
		let mut last = 0..usize::MAX;
		for rng in around {
			let within = last.start <= rng.start && rng.end <= last.end;
			if !within || rng == last || !holds(&rng) {
				continue;
			}
			out = Some(SelectionRange {
				range: lines.range(rng.clone()),
				parent: out.map(Box::new),
			});
			last = rng;
		}
		out.unwrap()
	}

	/// `pair` with what is written before it, as `if x {..}` or `call(..)`.
	fn statement(text: &str, pieces: &[Piece], pair: &Range<usize>) -> Range<usize> {
		let before = &text[..pair.start];
		let mut start = before
			.rfind(['\n', ';', '{', '}', '(', '[', ','])
			.map_or(0, |at| at + 1);
		start += text[start..].len() - text[start..].trim_start().len();
		let comment = pieces.iter().any(|it| {
			matches!(it.kind, PieceKind::LineComment | PieceKind::BlockComment) && it.rng.contains(&start)
		});
		if comment {
			pair.clone()
		} else {
			start.min(pair.start)..pair.end
		}
	}
}
