// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::fmt;

use owo_colors::OwoColorize;
use qwc_dump::{kw, name, punct, write_indent};
use qwc_hir::{AnyId, DumpCtx, DumpHandler, Krate, Deps};
use qwc_string_interner::StrInterner;

use crate::{Export, ExportKind, ExportMap};


pub struct Dump<'a> {
	pub exp: &'a ExportMap,
	pub cre: &'a Krate,
	pub deps: Option<&'a Deps>,
	pub sin: &'a StrInterner,
	pub root: AnyId,
}

impl<'a> Dump<'a> {
	pub fn new(exp: &'a ExportMap, cre: &'a Krate, sin: &'a StrInterner, root: AnyId) -> Self {
		Self {
			exp,
			cre,
			deps: None,
			sin,
			root,
		}
	}

	pub fn with_deps(
		exp: &'a ExportMap,
		cre: &'a Krate,
		deps: &'a Deps,
		sin: &'a StrInterner,
		root: AnyId,
	) -> Self {
		Self {
			exp,
			cre,
			deps: Some(deps),
			sin,
			root,
		}
	}
}

impl<'a> fmt::Display for Dump<'a> {
	fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
		writeln!(f, "{}", "Export Dump".cyan().bold())?;

		if let Some(root_export) = self.exp.get(&self.root) {
			if root_export.map.is_empty() {
				writeln!(f, "  {}", "<empty export>".bright_black())?;
			} else {
				dump(self, root_export, 0, f)?;
			}
		} else {
			writeln!(f, "  {}", "<empty export>".bright_black())?;
		}

		Ok(())
	}
}


fn dump(dmp: &Dump, exp: &Export, indent: usize, f: &mut fmt::Formatter) -> fmt::Result {
	let mut entries: Vec<_> = exp.map.iter().collect();
	entries.sort_by_key(|(name_str, _)| *name_str);

	for (name_str, kind) in entries {
		match kind {
			ExportKind::NameSpace(id) => {
				write_indent(f, indent)?;
				writeln!(f, "{} {} {{", kw("namespace"), name(name_str))?;

				if let Some(sub_export) = dmp.exp.get(&id.to_any()) {
					dump(dmp, sub_export, indent + 1, f)?;
				}

				write_indent(f, indent)?;
				writeln!(f, "}}")?;
			}

			ExportKind::Member(..) => {
				write_indent(f, indent)?;
				writeln!(f, "{} {}{}", kw("case"), name(name_str), punct(";"))?;
			}

			ExportKind::Type(..) => {
				write_indent(f, indent)?;
				writeln!(f, "{} {}{}", kw("type"), name(name_str), punct(";"))?;
			}

			ExportKind::GenericType(..) => {
				write_indent(f, indent)?;
				writeln!(
					f,
					"{}{} {}{}",
					kw("type"),
					punct("<>"),
					name(name_str),
					punct(";")
				)?;
			}

			ExportKind::Expr(_id, ty_id) | ExportKind::GenericExpr(_, _id, ty_id) => {
				write_indent(f, indent)?;
				write!(f, "{} {}{} ", kw("expr"), name(name_str), punct(":"))?;
				let dummy = Deps::default();
				let deps = dmp.deps.unwrap_or(&dummy);
				let ctx = DumpCtx::new(dmp.cre, deps, dmp.sin);
				ty_id.dump(&ctx, f, indent)?;
				writeln!(f, "{}", punct(";"))?;
			}
		}
	}

	Ok(())
}
