// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


mod core_krate;

pub use core_krate::CoreKrate;


#[cfg(test)]
mod tests {
	use std::path::Path;
	use qwc_arena::Files;
	use qwc_hir::{Deps, LangNs};
	use qwc_target::{DialectOption, Triple};

	use qwc_hir::LangKey;
	use qwc_string_interner::StrInterner;

	use super::*;

	#[test]
	fn core_binds_every_lang_key() {
		let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../core");
		let mut deps = Deps::default();
		let core = CoreKrate::build_from(
			&dir,
			&mut deps,
			&mut StrInterner::default(),
			&mut Files::default(),
			&qwc_ast::CfgCtx::new(Triple::parse("x86_64-linux-gnu").unwrap()),
			DialectOption::empty(),
		)
		.unwrap_or_else(|_| panic!("core does not compile"));
		let cre = deps.get(core.cid);
		// Operations are bound by every impl that uses them, also outside `core` (enums, flags);
		// case keys are kept on the cases of the variants.
		let items = LangKey::ALL
			.iter()
			.filter(|key| !matches!(key.ns(), LangNs::Op | LangNs::Case));
		for &key in items {
			let count = cre.lang_items().iter().filter(|&&(k, _)| k == key).count();
			assert_eq!(count, 1, "`{}` is bound {count} times", key.name());
		}
	}
}
