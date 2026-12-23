// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_string_interner::StrInterner;
use qwc_target::{Sys, Triple};
use rustc_hash::FxHashSet;

use crate::{
	AnyId, AttrKind, Attribute, ExprKind, FieldId, FieldKind, FieldRng, Ident, ItemId, ItemKind,
	ItemRng, Krate, TypeKind,
};


#[derive(Clone)]
pub struct CfgCtx {
	pub triple: Triple,
	pub feats: FxHashSet<String>,
	/// Whether the tests of the crate are built (`![cfg(test)]`, `![test]`).
	pub test: bool,
}

impl CfgCtx {
	pub fn new(triple: Triple) -> Self {
		Self {
			triple,
			feats: FxHashSet::default(),
			test: false,
		}
	}

	pub fn with_feats(triple: Triple, feats: FxHashSet<String>) -> Self {
		Self {
			triple,
			feats,
			test: false,
		}
	}

	pub fn with_tests(self) -> Self {
		Self { test: true, ..self }
	}
}


fn extract_str_val<'a>(cre: &Krate, sin: &'a StrInterner, kind: &AttrKind) -> Option<&'a str> {
	match kind {
		AttrKind::Set(expr_id) => match cre.get(*expr_id).kind {
			ExprKind::String(_, sid) => Some(sin.str(sid)),
			ExprKind::Nick(ident) => Some(sin.str(ident.sid())),
			_ => None,
		},
		AttrKind::Bin(ident) => Some(sin.str(ident.sid())),
		_ => None,
	}
}

fn eval_pred(cre: &Krate, sin: &StrInterner, pred: &Attribute, cfg: &CfgCtx) -> bool {
	let key = sin.str(pred.ident.sid());

	match (key, &pred.kind) {
		("all", AttrKind::List(list)) => list.iter().all(|p| eval_pred(cre, sin, p, cfg)),
		("any", AttrKind::List(list)) => list.iter().any(|p| eval_pred(cre, sin, p, cfg)),
		("not", AttrKind::List(list)) => list.len() == 1 && !eval_pred(cre, sin, &list[0], cfg),

		("os", kind) => extract_str_val(cre, sin, kind).is_some_and(|v| cfg.triple.2.matches_cfg(v)),

		("arch", kind) => extract_str_val(cre, sin, kind).is_some_and(|v| cfg.triple.0.matches_cfg(v)),

		("abi", kind) => extract_str_val(cre, sin, kind).is_some_and(|v| cfg.triple.3.matches_cfg(v)),

		("vendor", kind) => {
			extract_str_val(cre, sin, kind).is_some_and(|v| cfg.triple.1.matches_cfg(v))
		}

		("pointer_width", kind) => {
			let bits = cfg.triple.0.pointer_bits();
			extract_str_val(cre, sin, kind)
				.and_then(|v| v.parse::<u32>().ok())
				.is_some_and(|v| v == bits)
		}

		("endian", kind) => extract_str_val(cre, sin, kind).is_some_and(|v| v == cfg.triple.0.endian()),

		("feature", kind) => extract_str_val(cre, sin, kind).is_some_and(|v| cfg.feats.contains(v)),

		("test", AttrKind::One()) => cfg.test,
		("unix", AttrKind::One()) => cfg.triple.2.is_unix(),
		("windows", AttrKind::One()) => matches!(cfg.triple.2, Sys::Window),

		_ => false,
	}
}

/// Evaluates all `![cfg(...)]` attributes attached to an AST node.
/// Returns `true` if no `cfg` attribute is attached or if every `cfg` attribute holds.
pub fn eval_cfg_attrs(cre: &Krate, sin: &StrInterner, id: impl Into<AnyId>, cfg: &CfgCtx) -> bool {
	let Some(attrs) = cre.get_attached::<Vec<Attribute>>(id) else {
		return true;
	};

	for attr in attrs {
		if sin.str(attr.ident.sid()) == "cfg" {
			let pass = match &attr.kind {
				AttrKind::List(preds) => {
					!preds.is_empty() && preds.iter().all(|p| eval_pred(cre, sin, p, cfg))
				}
				_ => false,
			};

			if !pass {
				return false;
			}
		}
	}

	true
}

/// The `test` of `![test]`, if `id` has it.
pub fn test_attr(cre: &Krate, sin: &StrInterner, id: impl Into<AnyId>) -> Option<Ident> {
	let attrs = cre.get_attached::<Vec<Attribute>>(id)?;
	let attr = attrs
		.iter()
		.find(|attr| sin.str(attr.ident.sid()) == "test")?;
	Some(attr.ident)
}

fn strip_cfg_attrs(cre: &mut Krate, sin: &StrInterner, id: impl Into<AnyId>) {
	if let Some(attrs) = cre.get_attached_mut::<Vec<Attribute>>(id) {
		attrs.retain(|a| sin.str(a.ident.sid()) != "cfg");
	}
}

/// Filters a range of AST fields by their `![cfg(...)]` attributes, recursing into nested `ImplIn`.
pub fn filter_cfg_fields(
	cre: &mut Krate,
	sin: &StrInterner,
	rng: FieldRng,
	cfg: &CfgCtx,
) -> FieldRng {
	let all_ids: Vec<FieldId> = cre.extra_get(rng).collect();
	let mut kept: Vec<FieldId> = Vec::with_capacity(all_ids.len());

	for id in &all_ids {
		if eval_cfg_attrs(cre, sin, *id, cfg) {
			kept.push(*id);
		}
	}

	for &id in &kept {
		strip_cfg_attrs(cre, sin, id);
		if let FieldKind::ImplIn { trait_ty, ctn } = cre.get(id).kind {
			let new_ctn = filter_cfg_fields(cre, sin, ctn, cfg);
			cre.get_mut(id).kind = FieldKind::ImplIn {
				trait_ty,
				ctn: new_ctn,
			};
		}
	}

	if kept.len() == all_ids.len() {
		rng
	} else {
		cre.extra(&kept)
	}
}

/// Filters a range of AST items by their `![cfg(...)]` attributes, recursing into nested modules,
/// generics, impls, traits, and ifaces.
pub fn filter_cfg_items(cre: &mut Krate, sin: &StrInterner, rng: ItemRng, cfg: &CfgCtx) -> ItemRng {
	let all_ids: Vec<ItemId> = cre.extra_get(rng).collect();
	let mut kept: Vec<ItemId> = Vec::with_capacity(all_ids.len());

	for id in &all_ids {
		let unused_test = !cfg.test && test_attr(cre, sin, *id).is_some();
		if !unused_test && eval_cfg_attrs(cre, sin, *id, cfg) {
			kept.push(*id);
		}
	}

	for &id in &kept {
		strip_cfg_attrs(cre, sin, id);
		match cre.get(id).kind {
			ItemKind::Module(sub_rng) => {
				let new_rng = filter_cfg_items(cre, sin, sub_rng, cfg);
				cre.get_mut(id).kind = ItemKind::Module(new_rng);
			}
			ItemKind::ModuleFile(sub_rng, fid) => {
				let new_rng = filter_cfg_items(cre, sin, sub_rng, cfg);
				cre.get_mut(id).kind = ItemKind::ModuleFile(new_rng, fid);
			}
			ItemKind::Krate(sub_rng) => {
				let new_rng = filter_cfg_items(cre, sin, sub_rng, cfg);
				cre.get_mut(id).kind = ItemKind::Krate(new_rng);
			}
			ItemKind::Generic { params, reqs, ctn } => {
				let new_ctn = filter_cfg_items(cre, sin, ctn, cfg);
				cre.get_mut(id).kind = ItemKind::Generic {
					params,
					reqs,
					ctn: new_ctn,
				};
			}
			ItemKind::Impl {
				type_ty,
				trait_ty,
				ctn,
			} => {
				let new_ctn = filter_cfg_fields(cre, sin, ctn, cfg);
				cre.get_mut(id).kind = ItemKind::Impl {
					type_ty,
					trait_ty,
					ctn: new_ctn,
				};
			}
			ItemKind::ItemTy(ty_id) => {
				if let TypeKind::Trait { fields, reqs, path } = cre.get(ty_id).kind {
					let new_fields = filter_cfg_fields(cre, sin, fields, cfg);
					cre.get_mut(ty_id).kind = TypeKind::Trait {
						fields: new_fields,
						reqs,
						path,
					};
				}
			}
			_ => {}
		}
	}

	if kept.len() == all_ids.len() {
		rng
	} else {
		cre.extra(&kept)
	}
}
