// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use owo_colors::OwoColorize;


/// The texts, a section for each code.
pub const CODES: &str = include_str!("codes.md");

/// The section of `code`: the lines after its heading.
pub fn section(code: u16) -> Option<&'static str> {
	let (_, rest) = CODES.split_once(&format!("\n## E{code:04x}\n"))?;
	Some(rest.split("\n## ").next().unwrap_or(rest).trim())
}

/// Shows what `code`, such as `E000c`, is about. Gives whether there is such a code.
pub fn explain(code: &str) -> bool {
	let digits = code.trim().trim_start_matches(['E', 'e']);
	let text = u16::from_str_radix(digits, 16).ok().and_then(section);
	let Some(text) = text else {
		eprintln!(
			"{}{} {code} is not a valid error code",
			"error".red().bold(),
			":".bright_black()
		);
		return false;
	};
	let mut in_code = false;
	for line in text.lines() {
		if line.starts_with("```") {
			in_code = !in_code;
		} else if in_code {
			println!("{}", format!("    {line}").trim_end().bright_blue());
		} else {
			println!("{line}");
		}
	}
	true
}
