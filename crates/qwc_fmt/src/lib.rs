// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::path::Path;
use qwc_arena::Files;
use qwc_ast as ast;
use qwc_diagnostic::Summary;
use qwc_parse::Parse;
use qwc_string_interner::StrInterner;


mod guide;
mod layout;
mod print;
mod source;

use guide::Guide;
use layout::Layout;
use source::Source;


/// Why a text is left as it is.
pub enum Refusal {
	/// It does not parse; the messages are for showing.
	Broken(Vec<String>),
	/// The result would not be the same code, which is a bug here.
	Changed,
}


/// Writes QW code in its one style.
///
/// The words and comments come from the text itself, and the syntax tree only tells what they
/// are, so nothing the tree leaves out can be lost. The result has to have the same words.
pub struct Formatter;

impl Formatter {
	pub const WIDTH: usize = 100;
	/// The columns a tab counts for.
	pub const TAB: usize = 2;
	const ROUNDS: usize = 6;

	pub fn format(text: &str) -> Result<String, Refusal> {
		let mut cre = Self::parse(text).map_err(Refusal::Broken)?;
		let mut now = text.to_string();
		let added = Guide::new(&Source::new(text), &cre).added;
		if !added.is_empty() {
			added
				.iter()
				.rev()
				.for_each(|(&at, &sign)| now.insert(at, sign));
			cre = Self::parse(&now).map_err(|_| Refusal::Changed)?;
		}
		// A block that had to open can let the code around it close up, so once may not be enough.
		for _ in 0..Self::ROUNDS {
			let src = Source::new(&now);
			let guide = Guide::new(&src, &cre);
			let out = Layout::new(&src, &guide).print();
			if out == now {
				break;
			}

			let new = Source::new(&out);
			let tree = Self::parse(&out).map_err(|_| Refusal::Changed)?;
			if !new.same_code(&Guide::new(&new, &tree), &src, &guide) {
				return Err(Refusal::Changed);
			}
			(now, cre) = (out, tree);
		}
		Ok(now)
	}

	/// The syntax tree of `text`, or what is wrong with it.
	fn parse(text: &str) -> Result<ast::Krate, Vec<String>> {
		let mut far = Files::default();
		let fid = far.add_buffer(Path::new("<text>"), text.as_bytes().to_vec());
		let mut cre = ast::Krate::default();
		let mut sin = StrInterner::default();
		let base = cre.push(ast::DefPath::Root(sin.sid("_")));
		let (_, _, sum) = Parse::parse(&mut cre, base, &mut sin, &far, far.get(fid));
		match sum.sumerr() {
			0 => Ok(cre),
			_ => Err(Self::messages(&sum, &far)),
		}
	}

	fn messages(sum: &Summary, far: &Files) -> Vec<String> {
		let shown = |msg: &qwc_diagnostic::Message| msg.display_human(far).to_string();
		sum.into_iter().map(shown).collect()
	}
}
