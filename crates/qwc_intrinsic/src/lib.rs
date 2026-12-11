// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_hir::{
	DefPath, Item, ItemAttr, ItemKind, ItemVis, Krate, Layout, PrimTypes, SymVis, Thing, Type,
	TypeAttr, TypeKind, LangKey,
};
use qwc_string_interner::StrInterner;

mod core_krate;

pub use core_krate::CoreKrate;


pub struct Intrinsic;

impl Intrinsic {
	/// Adds to the `core` crate the items its source does not declare yet: `size_of`,
	/// `align_of` and the syscalls.
	pub fn extend(
		cre: &mut Krate,
		sin: &mut StrInterner,
		prim_ty: &PrimTypes,
		target: qwc_target::Arch,
	) {
		let root_id = cre.root().unwrap();
		let path_root = cre.get(root_id).path;
		let ItemKind::RootNS { rng: root_rng } = cre.get(root_id).kind else {
			unreachable!()
		};
		let mut root: Vec<_> = cre.extra_get(root_rng).collect();


		// Direct syscall intrinsics: core::syscall0 .. core::syscall6
		if !target.is_circt() {
			let arg_names = [
				sin.sid("nr"),
				sin.sid("a1"),
				sin.sid("a2"),
				sin.sid("a3"),
				sin.sid("a4"),
				sin.sid("a5"),
				sin.sid("a6"),
			];
			let fn_names = [
				"syscall0", "syscall1", "syscall2", "syscall3", "syscall4", "syscall5", "syscall6",
			];

			for (arity, &fname) in fn_names.iter().enumerate() {
				let name_sid = sin.sid(fname);
				let path_sc = cre.push(DefPath::Path {
					base: path_root,
					name: name_sid,
				});

				let mut params = Vec::with_capacity(arity + 1);
				for &aname in arg_names.iter().take(arity + 1) {
					params.push(cre.push(Thing::NamedType(aname, prim_ty.ty_usize)));
				}
				let args_rng = cre.extra(&params);

				let ty_fn = cre.push(Type {
					kind: TypeKind::Fun {
						self_kind: None,
						args: args_rng,
						ret: prim_ty.ty_isize,
					},
					layout: Layout::DSAT,
					attr: TypeAttr::empty(),
				});

				let item_sc = cre.push(Item {
					vis: ItemVis::Public(SymVis::Import),
					name: Some(name_sid),
					kind: ItemKind::Function {
						kind: ty_fn,
						expr: None,
					},
					path: path_sc,
					attr: ItemAttr::empty(),
				});

				root.push(item_sc);
				cre.push_lang(lang(&format!("fn::{fname}")), item_sc);
			}
		}

		// Layout intrinsics: core::size_of<T>() -> usize, core::align_of<T>() -> usize
		{
			let sid_t = sin.sid("T");
			for (fname, is_size) in [("size_of", true), ("align_of", false)] {
				let name_sid = sin.sid(fname);
				let path_fn = cre.push(DefPath::Path {
					base: path_root,
					name: name_sid,
				});

				let thing_t = cre.push(Thing::Name(sid_t));
				let generic_args = cre.extra(&[thing_t]);
				let empty_items: &[qwc_hir::ItemId] = &[];
				let empty_rng = cre.extra(empty_items);

				let generic_item = cre.push(Item {
					vis: ItemVis::Public(SymVis::Internal),
					name: None,
					kind: ItemKind::GenericNS {
						rng: empty_rng,
						args: generic_args,
					},
					path: path_fn,
					attr: ItemAttr::empty(),
				});

				let ty_t = cre.push(Type {
					kind: TypeKind::GenericType {
						generic: generic_item,
						idx: 0,
					},
					layout: Layout::STATIC,
					attr: TypeAttr::empty(),
				});

				let empty_params: &[qwc_hir::ThingId] = &[];
				let fn_args = cre.extra(empty_params);
				let ty_fn = cre.push(Type {
					kind: TypeKind::Fun {
						self_kind: None,
						args: fn_args,
						ret: prim_ty.ty_usize,
					},
					layout: Layout::DSAT,
					attr: TypeAttr::empty(),
				});

				let body_expr = cre.push(qwc_hir::Expr {
					kind: if is_size {
						qwc_hir::ExprKind::SizeOf(ty_t)
					} else {
						qwc_hir::ExprKind::AlignOf(ty_t)
					},
					category: qwc_hir::ExprCategory::RValue,
					ety: prim_ty.ty_usize,
					pos: qwc_hir::Span::BUILTIN,
				});

				let fn_item = cre.push(Item {
					vis: ItemVis::Public(SymVis::Internal),
					name: Some(name_sid),
					kind: ItemKind::Function {
						kind: ty_fn,
						expr: Some(body_expr),
					},
					path: path_fn,
					attr: ItemAttr::empty(),
				});

				cre.push_lang(lang(&format!("fn::{fname}")), fn_item);
				let fn_rng = cre.extra(&[fn_item]);
				*cre.get_mut(generic_item) = Item {
					vis: ItemVis::Public(SymVis::Internal),
					name: None,
					kind: ItemKind::GenericNS {
						rng: fn_rng,
						args: generic_args,
					},
					path: path_fn,
					attr: ItemAttr::empty(),
				};

				root.push(generic_item);
			}
		}


		// root
		let rng = cre.extra(&root);
		cre.get_mut(root_id).kind = ItemKind::RootNS { rng };
	}
}


fn lang(name: &str) -> LangKey {
	LangKey::parse(name).unwrap_or_else(|| panic!("unknown lang item `{name}`"))
}


#[cfg(test)]
mod tests {
	use std::path::Path;
	use qwc_arena::Files;
	use qwc_hir::{Deps, LangNs};
	use qwc_target::{DialectOption, Triple};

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
		// Operations are bound by every impl that uses them, also outside `core` (enums, flags).
		for &key in LangKey::ALL.iter().filter(|key| key.ns() != LangNs::Op) {
			let count = cre.lang_items().iter().filter(|&&(k, _)| k == key).count();
			assert_eq!(count, 1, "`{}` is bound {count} times", key.name());
		}
	}
}
