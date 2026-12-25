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
	use qwc_target::{Triple, get_dialect};

	use qwc_hir::LangKey;
	use qwc_string_interner::StrInterner;

	use super::*;

	/// The keys `core` binds when built for `triple`, with how many times each is bound.
	fn bound_keys(triple: &str) -> Vec<(LangKey, usize)> {
		let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../libs/core");
		let triple = Triple::parse(triple).unwrap();
		let mut deps = Deps::with_size_bits(triple.0.size_bits());
		let core = CoreKrate::build_from(
			&dir,
			&mut deps,
			&mut StrInterner::default(),
			&mut Files::default(),
			&qwc_ast::CfgCtx::new(triple),
			get_dialect(triple),
		)
		.unwrap_or_else(|_| panic!("core does not compile"));
		let cre = deps.get(core.cid);
		LangKey::ALL
			.iter()
			.map(|&key| {
				(
					key,
					cre.lang_items().iter().filter(|&&(k, _)| k == key).count(),
				)
			})
			.collect()
	}

	#[test]
	fn core_binds_every_lang_key() {
		// Operations are bound by every impl that uses them, also outside `core` (enums, flags);
		// case keys are kept on the cases of the variants. Some keys exist on one target only
		// (`fn::gpu::*` on SPIR-V).
		let native = bound_keys("x86_64-linux-gnu");
		let gpu = bound_keys("spirv64-unknown-vulkan");
		for ((key, n), (_, g)) in native.into_iter().zip(gpu) {
			if matches!(key.ns(), LangNs::Op | LangNs::Case) {
				continue;
			}
			assert!(n <= 1 && g <= 1, "`{}` is bound more than once", key.name());
			assert!(n + g > 0, "`{}` is not bound", key.name());
		}
	}
}
