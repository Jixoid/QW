// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::fmt::Write;
use std::path::Path;
use qwc_arena::Files;
use qwc_ast as ast;
use qwc_ast::ItemKind;
use qwc_parse::Parse;
use qwc_string_interner::StrInterner;


/// Turns a crate into the program that runs one of its tests, whose number is in `QW_TEST`.
///
/// Each module with tests gets a function that calls its own ones and those of the modules in it,
/// so that tests need not be visible outside of their module.
pub struct Harness<'a> {
	cre: &'a mut ast::Krate,
	sin: &'a mut StrInterner,
	far: &'a mut Files,
	names: Vec<String>,
}

impl<'a> Harness<'a> {
	/// A line for each test, in the order of their numbers.
	pub const FILE: &'static str = "out.tests";

	const MAIN: &'static str = r#"
mod __qw_test_main {
	use super::__qw_tests;

	![C] fun getenv(name: ^u8) -> ^u8;
	![C] fun atoi(text: ^u8) -> i32;

	![entry]
	pub fun main() {
		let text = getenv(unsafe { "QW_TEST\0".ptr() });
		if unsafe { text as usize } != 0 { __qw_tests(atoi(text)); }
	}
}
"#;

	/// Gives the paths of the tests.
	pub fn add(cre: &'a mut ast::Krate, sin: &'a mut StrInterner, far: &'a mut Files) -> Vec<String> {
		let root = cre.root().unwrap();
		let mut this = Self {
			cre,
			sin,
			far,
			names: vec![],
		};
		this.module(root, "");
		this.names
	}

	/// Gives whether there are tests in the module `id`, whose items' paths start with `prefix`.
	fn module(&mut self, id: ast::ItemId, prefix: &str) -> bool {
		let it = self.cre.get(id);
		let (path, is_root) = (it.path, matches!(it.kind, ItemKind::Krate(_)));
		let (ItemKind::Krate(rng) | ItemKind::Module(rng) | ItemKind::ModuleFile(rng, _)) = it.kind
		else {
			return false;
		};
		let mut items: Vec<ast::ItemId> = self.cre.extra_get(rng).collect();

		let mut calls = String::new();
		for &id in &items {
			// The program starts with the tests.
			if let Some(attrs) = self.cre.get_attached_mut::<Vec<ast::Attribute>>(id) {
				attrs.retain(|attr| attr.ident.sid() != self.sin.sid_entry());
			}
			let Some(name) = self.cre.get(id).name else {
				continue;
			};
			let name = self.sin.str(name.sid()).to_string();
			if self.module(id, &format!("{prefix}{name}::")) {
				let _ = writeln!(calls, "{name}::__qw_tests(__qw_test);");
			} else if ast::test_attr(self.cre, self.sin, id).is_some() {
				let _ = writeln!(
					calls,
					"if __qw_test == {} {{ {name}(); }}",
					self.names.len()
				);
				self.names.push(format!("{prefix}{name}"));
			}
		}
		if calls.is_empty() && !is_root {
			return false;
		}

		let main = if is_root { Self::MAIN } else { "" };
		let text = format!("pub fun __qw_tests(__qw_test: i32) {{\n{calls}}}\n{main}");
		let fid = self.far.add_buffer(Path::new("<tests>"), text.into_bytes());
		let (_, added, sum) = Parse::parse(self.cre, path, self.sin, self.far, self.far.get(fid));
		debug_assert_eq!(sum.sumerr(), 0);
		items.extend(self.cre.extra_get(added));
		let all = self.cre.extra(&items);
		let (ItemKind::Krate(rng) | ItemKind::Module(rng) | ItemKind::ModuleFile(rng, _)) =
			&mut self.cre.get_mut(id).kind
		else {
			unreachable!()
		};
		*rng = all;
		true
	}
}
