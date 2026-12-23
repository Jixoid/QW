// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use crate::Formatter;


pub(crate) enum Op<'a> {
	Text(&'a str),
	/// One up to the end of the line takes no room, so that code does not break because of it.
	Comment(&'a str),
	Space,
	/// As many spaces if the group is broken, else one.
	Pad(usize),
	/// A line break if the group is broken, else `flat`.
	Line {
		flat: &'static str,
		blanks: usize,
	},
	/// Like `Line`, but breaks only if what comes up to the next one does not fit.
	Fill,
	Hard {
		blanks: usize,
	},
	/// A comma if the group is broken.
	Comma,
	/// Starts a group, which is broken if it is `forced` or does not fit.
	Open {
		forced: bool,
	},
	Close,
	/// What follows is one deeper if the group is broken.
	Indent,
	Dedent,
}


pub(crate) struct Printer<'a> {
	ops: Vec<Op<'a>>,
	out: String,
	col: usize,
	/// How deep the line is; what opens after the break does not count.
	depth: usize,
	/// Whether the groups around are broken.
	groups: Vec<bool>,
	indents: Vec<bool>,
}

impl<'a> Printer<'a> {
	pub(crate) fn print(ops: Vec<Op<'a>>) -> String {
		let mut this = Self {
			ops,
			out: String::new(),
			col: 0,
			depth: 0,
			groups: vec![true],
			indents: vec![],
		};
		for at in 0..this.ops.len() {
			this.step(at);
		}
		let text = this.out.trim();
		if text.is_empty() {
			String::new()
		} else {
			format!("{text}\n")
		}
	}

	fn broken(&self) -> bool {
		*self.groups.last().unwrap()
	}

	fn step(&mut self, at: usize) {
		match self.ops[at] {
			Op::Text(text) | Op::Comment(text) => self.text(text),
			Op::Space => self.text(" "),
			Op::Pad(width) if self.broken() => self.text(&" ".repeat(width)),
			Op::Pad(_) => self.text(" "),
			Op::Line { flat, .. } if !self.broken() => self.text(flat),
			Op::Line { blanks, .. } | Op::Hard { blanks } => self.line(blanks),
			Op::Fill => match self.broken() && !self.fits(at + 1, false) {
				true => self.line(0),
				false => self.text(" "),
			},
			Op::Comma if self.broken() => self.text(","),
			Op::Comma => {}
			Op::Open { forced } => {
				// A `{` on a line of its own, after a broken head, has its code under it.
				let line = self.out.rsplit('\n').next().unwrap_or("");
				let broken = forced || line.trim_start() == "{" || !self.fits(at + 1, true);
				self.groups.push(broken);
			}
			Op::Close => _ = self.groups.pop(),
			Op::Indent => self.indents.push(self.broken()),
			Op::Dedent => _ = self.indents.pop(),
		}
	}

	fn text(&mut self, text: &str) {
		if text.is_empty() {
			return;
		}
		if self.out.is_empty() || self.out.ends_with('\n') {
			if text == " " {
				return;
			}
			self.out.extend(std::iter::repeat_n('\t', self.depth));
		}
		self.out += text;
		self.col = match text.rfind('\n') {
			Some(line) => Self::width(&text[line + 1..]),
			None => self.col + Self::width(text),
		};
	}

	fn line(&mut self, blanks: usize) {
		let text = self.out.trim_end_matches([' ', '\n']).len();
		self.out.truncate(text);
		self.out.extend(std::iter::repeat_n('\n', blanks + 1));
		self.depth = self.indents.iter().filter(|&&deeper| deeper).count();
		self.col = self.depth * Formatter::TAB;
	}

	fn width(text: &str) -> usize {
		text
			.chars()
			.map(|c| if c == '\t' { Formatter::TAB } else { 1 })
			.sum()
	}

	/// Whether what is from `at` on fits in the line: a whole group and what is stuck to it, or
	/// (without `group`) what comes up to the next `Fill`.
	fn fits(&self, at: usize, group: bool) -> bool {
		let space = !group as usize;
		let mut left = (Formatter::WIDTH + 1).saturating_sub(self.col + space);
		// The groups entered here, over those around.
		let mut modes = vec![];
		let mut around = self.groups.iter().rev();
		let mut own = group;
		if group {
			modes.push(false);
		}
		for op in &self.ops[at..] {
			let broken = match modes.last() {
				Some(&broken) => broken,
				None => *around.clone().next().unwrap_or(&true),
			};
			let width = match op {
				Op::Comment(text) if text.starts_with("//") => 0,
				Op::Text(text) | Op::Comment(text) => match text.split_once('\n') {
					Some((line, _)) => return Self::width(line) < left,
					None => Self::width(text),
				},
				Op::Space => 1,
				Op::Pad(width) if broken => *width,
				Op::Pad(_) => 1,
				Op::Hard { .. } => return true,
				Op::Fill if !group && modes.is_empty() => return true,
				Op::Line { .. } | Op::Fill if broken => return true,
				Op::Line { flat, .. } => flat.len(),
				Op::Fill => 1,
				Op::Comma => broken as usize,
				Op::Open { forced } => {
					// After the group itself, a later one may still break.
					modes.push(*forced || (group && !own));
					0
				}
				Op::Close => {
					if modes.pop().is_none() {
						around.next();
					}
					own &= !modes.is_empty();
					0
				}
				Op::Indent | Op::Dedent => 0,
			};
			if width >= left {
				return false;
			}
			left -= width;
		}
		true
	}
}
