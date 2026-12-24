// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::Summary;
use qwc_hir::{AnyId, Deps, Item, ItemAttr, ItemId, ItemKind, ItemVis, Krate, ReExport, TypeId};
use qwc_mangling::{Mangler, ManglerBare, ManglerQW};

use qwc_string_interner::StrInterner;

use crate::{Export, ExportKind, ExportMap};


impl ExportMap {
	pub fn visit(cre: &Krate, deps: &Deps, sin: &StrInterner) -> Result<Self, Summary> {
		ExportCollector::collect(cre, deps, sin)
	}
}


pub struct ExportCollector<'a> {
	cre: &'a Krate,
	deps: &'a Deps,
	sin: &'a StrInterner,
	scp: ExportMap,
	sum: Summary,
}

impl<'a> ExportCollector<'a> {
	pub fn collect(
		cre: &'a Krate,
		deps: &'a Deps,
		sin: &'a StrInterner,
	) -> Result<ExportMap, Summary> {
		let mut collector = Self {
			cre,
			deps,
			sin,
			scp: ExportMap::new(cre.cid(), cre.root()),
			sum: Summary::new(),
		};

		if let Some(root_id) = cre.root() {
			collector.process_container(root_id.to_any());
		}

		// Instances have no name of their own, but the templates that use them do.
		for idx in 0..cre.len::<Item>() {
			let id = cre.id_at::<Item>(idx);
			let it = cre.get(id);
			if it.attr.contains(ItemAttr::Reached) && matches!(it.kind, ItemKind::Function { .. }) {
				collector.add_symbol(id);
			}
		}

		if collector.sum.is_empty() {
			Ok(collector.scp)
		} else {
			Err(collector.sum)
		}
	}


	fn add_symbol(&mut self, id: ItemId) {
		let it = self.cre.get(id);
		let sym = match it.name {
			Some(name) if it.attr.is_bare_mangling() => self.sin.str(name).to_string(),
			None if it.attr.is_bare_mangling() => {
				ManglerBare::generate(self.cre, self.deps, self.sin, it.path)
			}
			_ => ManglerQW::generate(self.cre, self.deps, self.sin, it.path),
		};
		self.scp.add_symbol(id, sym);
	}

	/// Keeps the names of the cases of `ty`, for a `use` that names one.
	fn note_members(&mut self, ty: TypeId) {
		if ty.cid() == self.cre.cid()
			&& let Some(names) = self.cre.member_names(ty)
		{
			let names = names.iter().map(|&name| self.sin.str(name).to_string());
			self.scp.members.insert(ty, names.collect());
		}
	}

	fn process_container(&mut self, container_id: AnyId) {
		// Export tablosunda 'parent' zinciri tutulmaz; sadece sembol sözlüğü üretilir:
		let mut current_exports = Export::new(Some(container_id));


		let mut generic = None;

		// Kapsayıcının içindeki HIR item ID listesini al
		let item_ids = match self.cre.get(ItemId::from_any(container_id)).kind {
			ItemKind::RootNS { rng } | ItemKind::NameSpace { rng } => self.cre.extra_get(rng).collect(),

			ItemKind::GenericNS { rng, .. } => {
				generic = Some(ItemId::from_any(container_id));
				self.cre.extra_get(rng).collect()
			}

			_ => vec![],
		};


		// Mevcut modülün dışa açtığı tüm sembolleri kaydet
		for &id in &item_ids {
			let it = self.cre.get(id);

			let (name_sid, kind) = match it.kind {
				// Modüller / İsim Alanları
				ItemKind::NameSpace { .. } => (it.name, ExportKind::NameSpace(id)),
				ItemKind::GenericNS { rng, .. } => {
					for sub_id in self.cre.extra_get(rng) {
						let sub = self.cre.get(sub_id);
						if matches!(sub.vis, ItemVis::Private) {
							continue;
						}
						if let ItemKind::Using { kind } = sub.kind
							&& let Some(sub_name) = sub.name
						{
							self.note_members(kind);
							current_exports.insert(
								self.sin.str(sub_name).to_string(),
								ExportKind::GenericType(id, kind),
							);
						} else if let ItemKind::Function { kind, .. } = sub.kind
							&& let Some(sub_name) = sub.name
						{
							current_exports.insert(
								self.sin.str(sub_name).to_string(),
								ExportKind::GenericExpr(id, sub_id, kind),
							);
						}
					}
					continue;
				}

				ItemKind::Using { kind } => (
					it.name,
					if let Some(generic) = generic {
						ExportKind::GenericType(generic, kind)
					} else {
						ExportKind::Type(kind)
					},
				),

				ItemKind::Variable { kind, .. } | ItemKind::Function { kind, .. } => {
					self.add_symbol(id);
					(it.name, ExportKind::Expr(id, kind))
				}

				ItemKind::Impl { methods, .. } => {
					for method_id in self.cre.extra_get(methods) {
						if let ItemKind::Function { .. } = self.cre.get(method_id).kind {
							self.add_symbol(method_id);
						}
					}
					continue;
				}

				_ => continue,
			};

			if matches!(it.vis, ItemVis::Private) {
				continue;
			}
			// A closure has no name.
			let Some(name_sid) = name_sid else {
				continue;
			};
			let name = self.sin.str(name_sid).to_string();
			if let ExportKind::Type(ty) = kind {
				self.note_members(ty);
			}
			current_exports.insert(name, kind);
		}

		let ns = ItemId::from_any(container_id);
		for &(_, name, kind) in self.cre.reexports().iter().filter(|r| r.0 == ns) {
			let kind = match kind {
				ReExport::Type(ty) => ExportKind::Type(ty),
				ReExport::GenericType(generic, ty) => ExportKind::GenericType(generic, ty),
				ReExport::Expr(id, ty) => ExportKind::Expr(id, ty),
				ReExport::GenericExpr(generic, id, ty) => ExportKind::GenericExpr(generic, id, ty),
				ReExport::Member(generic, ty, idx) => ExportKind::Member(generic, ty, idx),
				ReExport::NameSpace(id) => ExportKind::NameSpace(id),
			};
			current_exports
				.map
				.entry(self.sin.str(name).to_string())
				.or_insert(kind);
		}

		// Kapsamı kaydet
		self.scp.map.insert(container_id, current_exports);

		// Yalnızca alt NameSpace'lerin içine gir
		for &id in &item_ids {
			let item = self.cre.get(id);

			if let ItemKind::NameSpace { .. } = item.kind {
				self.process_container(id.to_any())
			}
		}
	}
}
