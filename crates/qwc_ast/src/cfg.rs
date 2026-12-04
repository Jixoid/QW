/*
	This file is part of QAOS

	This file is licensed under the GNU General Public License version 3 (GPL3).

	You should have received a copy of the GNU General Public License
	along with QAOS. If not, see <https://www.gnu.org/licenses/>.

	Copyright (c) 2025-2026 by Kadir Aydın.
*/


use qwc_string_interner::StrInterner;
use qwc_target::{Sys, Triple};
use rustc_hash::FxHashSet;

use crate::{
	AnyId, AttrKind, Attribute, ExprKind, FieldId, FieldKind, FieldRng, ItemId, ItemKind, ItemRng,
	Krate, TypeKind,
};


#[derive(Clone)]
pub struct CfgCtx {
	pub triple: Triple,
	pub feats: FxHashSet<String>,
}

impl CfgCtx {
	pub fn new(triple: Triple) -> Self {
		Self {
			triple,
			feats: FxHashSet::default(),
		}
	}

	pub fn with_feats(triple: Triple, feats: FxHashSet<String>) -> Self {
		Self { triple, feats }
	}
}


fn extract_str_val<'a>(cre: &Krate, sin: &'a StrInterner, kind: &AttrKind) -> Option<&'a str> {
	match kind {
		AttrKind::Set(expr_id) => match cre.get(*expr_id).kind {
			ExprKind::String(_, sid) => Some(sin.str(sid).trim_end_matches('\0')),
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
		("not", AttrKind::List(list)) => {
			list.len() == 1 && !eval_pred(cre, sin, &list[0], cfg)
		}

		("os" | "target_os", kind) => extract_str_val(cre, sin, kind)
			.is_some_and(|v| cfg.triple.2.matches_cfg(v)),

		("arch" | "target_arch", kind) => extract_str_val(cre, sin, kind)
			.is_some_and(|v| cfg.triple.0.matches_cfg(v)),

		("abi" | "target_abi", kind) => extract_str_val(cre, sin, kind)
			.is_some_and(|v| cfg.triple.3.matches_cfg(v)),

		("vendor" | "target_vendor", kind) => extract_str_val(cre, sin, kind)
			.is_some_and(|v| cfg.triple.1.matches_cfg(v)),

		("pointer_width" | "target_pointer_width", kind) => {
			let bits = cfg.triple.0.pointer_bits();
			extract_str_val(cre, sin, kind)
				.and_then(|v| v.parse::<u32>().ok())
				.is_some_and(|v| v == bits)
		}

		("feature", kind) => extract_str_val(cre, sin, kind)
			.is_some_and(|v| cfg.feats.contains(v)),

		("unix", AttrKind::One()) => cfg.triple.2.is_unix(),
		("windows", AttrKind::One()) => matches!(cfg.triple.2, Sys::Window),

		_ => false,
	}
}

/// Evaluates all `![cfg(...)]` attributes attached to an AST node.
/// Returns `true` if no `cfg` attribute is attached or if every `cfg` attribute holds.
pub fn eval_cfg_attrs(
	cre: &Krate,
	sin: &StrInterner,
	id: impl Into<AnyId>,
	cfg: &CfgCtx,
) -> bool {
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
pub fn filter_cfg_items(
	cre: &mut Krate,
	sin: &StrInterner,
	rng: ItemRng,
	cfg: &CfgCtx,
) -> ItemRng {
	let all_ids: Vec<ItemId> = cre.extra_get(rng).collect();
	let mut kept: Vec<ItemId> = Vec::with_capacity(all_ids.len());

	for id in &all_ids {
		if eval_cfg_attrs(cre, sin, *id, cfg) {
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
			ItemKind::ItemTy(ty_id) => match cre.get(ty_id).kind {
				TypeKind::Iface { fields, reqs, path } => {
					let new_fields = filter_cfg_fields(cre, sin, fields, cfg);
					cre.get_mut(ty_id).kind = TypeKind::Iface {
						fields: new_fields,
						reqs,
						path,
					};
				}
				TypeKind::Trait { fields, reqs, path } => {
					let new_fields = filter_cfg_fields(cre, sin, fields, cfg);
					cre.get_mut(ty_id).kind = TypeKind::Trait {
						fields: new_fields,
						reqs,
						path,
					};
				}
				_ => {}
			},
			_ => {}
		}
	}

	if kept.len() == all_ids.len() {
		rng
	} else {
		cre.extra(&kept)
	}
}
