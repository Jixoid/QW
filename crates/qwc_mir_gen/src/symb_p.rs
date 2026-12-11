// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::assert_matches;

use qwc_diagnostic::{
	Status::{self, Success},
	Summary,
};
use qwc_hir::{self as hir, ItemAttr};
use qwc_mir::{self as mir, PushOkApi};
use qwc_mangling::{Mangler, ManglerBare, ManglerQW};

use crate::{BlokLow, Ctx, TypeLow, FunBuilder, Layouter, expr_p::ExprLow};


pub struct SymbLow;

impl SymbLow {
	pub fn low(ctx: &mut Ctx, sum: &mut Summary, id: hir::ItemId) -> Status<Option<mir::SymbId>> {
		if let Some(&id) = ctx.cmap.cache_item.get(&id) {
			return Success(id);
		}

		if id.cid() != ctx.src.cid() {
			let it = ctx.get(id);
			let symb = match it.kind {
				hir::ItemKind::Function { kind, .. } => {
					let sym = ctx.get_symbol(id).unwrap().to_string();
					let ety = TypeLow::low(ctx, sum, kind)?;
					let symb = mir::Symbol {
						name: ctx.cre.sym(&sym),
						stat: mir::SymbolStat::Import,
						ety,
						shader: None,
						kind: mir::SymbolKind::Function {
							entry: mir::BlokId::from_any(mir::AnyId::new(0, mir::id::NodeKind::Blok)),
							blocks: mir::BlokRng::empty(),
						},
					}
					.push(ctx.cre);
					Some(symb)
				}
				hir::ItemKind::Variable { kind, ism, .. } => {
					let sym = ctx.get_symbol(id).unwrap().to_string();
					let ety = TypeLow::low(ctx, sum, kind)?;
					let symb = mir::Symbol {
						name: ctx.cre.sym(&sym),
						stat: mir::SymbolStat::Import,
						ety,
						shader: None,
						kind: mir::SymbolKind::Variable {
							value: mir::Value::Const(mir::Const::Unit),
							ism,
						},
					}
					.push(ctx.cre);
					Some(symb)
				}
				_ => None,
			};
			ctx.cmap.cache_item.insert(id, symb);
			return Success(symb);
		}

		let it = ctx.src.get(id);

		use hir::ItemKind::*;

		let it = match it.kind {
			RootNS { rng } => {
				Self::low_root(ctx, sum, rng)?;
				None
			}
			NameSpace { rng } => {
				Self::low_namespace(ctx, sum, rng)?;
				None
			}

			Using { .. } => None,

			Variable { kind, expr, ism } => Some(Self::low_variable(ctx, sum, it, kind, expr, ism)?),
			Function { .. } if it.attr.contains(hir::ItemAttr::Template) => None,
			// Bound with `![lang]`: every call is emitted inline.
			Function { expr: None, .. } if !it.attr.contains(hir::ItemAttr::C) => None,
			Function { kind, expr } => Some(Self::low_function(ctx, sum, id, it, kind, expr)?),

			Impl {
				type_ty,
				trait_ty,
				methods,
			} => {
				Self::low_impl(ctx, sum, it, type_ty, trait_ty, methods)?;
				None
			}

			GenericNS { .. } => None,

			_ => todo!("{it:#?}"),
		};

		ctx.cmap.cache_item.insert(id, it);

		Success(it)
	}


	fn low_root(ctx: &mut Ctx, sum: &mut Summary, rng: hir::ItemRng) -> Status<()> {
		for id in ctx.src.extra_get(rng) {
			Self::low(ctx, sum, id)?;
		}

		Success(())
	}

	fn low_namespace(ctx: &mut Ctx, sum: &mut Summary, rng: hir::ItemRng) -> Status<()> {
		for id in ctx.src.extra_get(rng) {
			Self::low(ctx, sum, id)?;
		}

		Success(())
	}


	fn low_variable(
		ctx: &mut Ctx,
		sum: &mut Summary,
		it: &hir::Item,
		kind: hir::TypeId,
		expr: hir::ExprId,
		ism: bool,
	) -> Status<mir::SymbId> {
		let sym = if it.attr.is_bare_mangling() {
			if let Some(name) = it.name {
				ctx.sin.str(name).to_string()
			} else {
				ManglerBare::generate(ctx.src, ctx.deps, ctx.sin, it.path)
			}
		} else {
			ManglerQW::generate(ctx.src, ctx.deps, ctx.sin, it.path)
		};

		let ety = TypeLow::low(ctx, sum, kind)?;

		let value = ExprLow::low(ctx, sum, &mut FunBuilder::new(ctx), expr)?.unwrap();

		assert_matches!(value, mir::Value::Const(..) | mir::Value::GlobalRef(..));


		let stat = match convert_vis(it) {
			mir::SymbolStat::Private => mir::SymbolStat::Private,
			_ => mir::SymbolStat::Export,
		};

		// Post
		mir::Symbol {
			name: ctx.cre.sym(&sym),
			stat,
			ety,
			shader: None,
			kind: mir::SymbolKind::Variable { value, ism },
		}
		.push_ok(ctx.cre)
	}

	fn low_function(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: hir::ItemId,
		it: &hir::Item,
		kind: hir::TypeId,
		expr: Option<hir::ExprId>,
	) -> Status<mir::SymbId> {
		let sym = if it.attr.contains(ItemAttr::Entry) {
			String::from("qw_entry")
		} else if it.attr.is_bare_mangling() {
			if let Some(name) = it.name {
				ctx.sin.str(name).to_string()
			} else {
				ManglerBare::generate(ctx.src, ctx.deps, ctx.sin, it.path)
			}
		} else {
			ManglerQW::generate(ctx.src, ctx.deps, ctx.sin, it.path)
		};

		let shader = if it.attr.contains(ItemAttr::ShaderVertex) {
			Some(mir::ShaderStage::Vertex)
		} else if it.attr.contains(ItemAttr::ShaderFragment) {
			Some(mir::ShaderStage::Fragment)
		} else if it.attr.contains(ItemAttr::ShaderCompute) {
			Some(mir::ShaderStage::Compute)
		} else {
			None
		};

		let ety = TypeLow::low(ctx, sum, kind)?;

		let Some(expr) = expr else {
			return mir::Symbol {
				name: ctx.cre.sym(&sym),
				stat: mir::SymbolStat::Import,
				ety,
				shader: None,
				kind: mir::SymbolKind::Function {
					entry: mir::BlokId::from_any(mir::AnyId::new(0, mir::id::NodeKind::Blok)),
					blocks: mir::BlokRng::empty(),
				},
			}
			.push_ok(ctx.cre);
		};

		let is_ret_unit = {
			let ty: &mir::Type = ctx.cre.get(ety);
			match ty.kind {
				mir::TypeKind::Fun { ret, .. } => {
					let ret_ty: &mir::Type = ctx.cre.get(ret);
					matches!(ret_ty.kind, mir::TypeKind::Unit)
				}
				_ => false,
			}
		};

		let param_tys: Vec<mir::TypeId> =
			if let mir::TypeKind::Fun { args, .. } = (ctx.cre.get(ety) as &mir::Type).kind {
				ctx.cre.extra_get(args).collect()
			} else {
				unreachable!()
			};

		let stat = if it.attr.contains(ItemAttr::Entry) || it.attr.is_shader() {
			mir::SymbolStat::Export
		} else {
			match convert_vis(it) {
				mir::SymbolStat::Private => mir::SymbolStat::Private,
				_ => mir::SymbolStat::Export,
			}
		};

		let symb = Self::push_function_stub(ctx, id, &sym, stat, ety, shader);
		let (entry, blocks) = BlokLow::low_fn(ctx, sum, expr, is_ret_unit, &param_tys)?;
		ctx.cre.get_mut(symb).kind = mir::SymbolKind::Function { entry, blocks };

		Success(symb)
	}

	fn push_function_stub(
		ctx: &mut Ctx,
		id: hir::ItemId,
		sym: &str,
		stat: mir::SymbolStat,
		ety: mir::TypeId,
		shader: Option<mir::ShaderStage>,
	) -> mir::SymbId {
		let symb = mir::Symbol {
			name: ctx.cre.sym(sym),
			stat,
			ety,
			shader,
			kind: mir::SymbolKind::Function {
				entry: mir::BlokId::from_any(mir::AnyId::new(0, mir::id::NodeKind::Blok)),
				blocks: mir::BlokRng::empty(),
			},
		}
		.push(ctx.cre);
		ctx.cmap.cache_item.insert(id, Some(symb));
		symb
	}


	fn low_method_sym(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: hir::ItemId,
		it: &hir::Item,
		kind: hir::TypeId,
		expr: hir::ExprId,
		is_trait: bool,
	) -> Status<mir::SymbId> {
		let sym = if it.attr.is_bare_mangling() {
			if let Some(name) = it.name {
				ctx.sin.str(name).to_string()
			} else {
				ManglerBare::generate(ctx.src, ctx.deps, ctx.sin, it.path)
			}
		} else {
			ManglerQW::generate(ctx.src, ctx.deps, ctx.sin, it.path)
		};

		let ety = TypeLow::low(ctx, sum, kind)?;

		let is_ret_unit = {
			let mir::TypeKind::Fun { ret, .. } = ctx.cre.get(ety).kind else {
				unreachable!()
			};

			let ret_ty = ctx.cre.get(ret);
			matches!(ret_ty.kind, mir::TypeKind::Unit)
		};

		let param_tys: Vec<mir::TypeId> = if let mir::TypeKind::Fun { args, .. } = ctx.cre.get(ety).kind
		{
			ctx.cre.extra_get(args).collect()
		} else {
			unreachable!()
		};

		let stat = if is_trait {
			mir::SymbolStat::Export
		} else {
			match convert_vis(it) {
				mir::SymbolStat::Private => mir::SymbolStat::Private,
				_ => mir::SymbolStat::Export,
			}
		};

		let symb = Self::push_function_stub(ctx, id, &sym, stat, ety, None);
		let (entry, blocks) = BlokLow::low_fn(ctx, sum, expr, is_ret_unit, &param_tys)?;
		ctx.cre.get_mut(symb).kind = mir::SymbolKind::Function { entry, blocks };

		Success(symb)
	}

	fn low_impl(
		ctx: &mut Ctx,
		sum: &mut Summary,
		it: &hir::Item,
		struct_ty: hir::TypeId,
		trait_ty: Option<hir::TypeId>,
		methods: hir::ItemRng,
	) -> Status<()> {
		let is_iface = trait_ty
			.map(|id| matches!(ctx.get(id).kind, hir::TypeKind::ItemIface { .. }))
			.unwrap_or(false);
		let is_trait = trait_ty.is_some();

		let mut method_symbs = vec![];

		for id in ctx.src.extra_get(methods) {
			if let Some(&mir_id) = ctx.cmap.cache_item.get(&id) {
				if let Some(symb_id) = mir_id {
					method_symbs.push(symb_id);
				}
				continue;
			}
			let it = ctx.src.get(id);
			let mir_id = if let hir::ItemKind::Function {
				kind,
				expr: Some(expr),
			} = it.kind
				&& !it.attr.contains(hir::ItemAttr::Template)
			{
				let symb_id = Self::low_method_sym(ctx, sum, id, it, kind, expr, is_trait)?;
				method_symbs.push(symb_id);
				Some(symb_id)
			} else {
				None
			};
			ctx.cmap.cache_item.insert(id, mir_id);
		}

		if is_iface {
			let struct_mir_ty = TypeLow::low(ctx, sum, struct_ty)?;
			let struct_type = ctx.cre.get(struct_mir_ty);
			let size = struct_type.layout.size().unwrap_or(0);
			let align = struct_type.layout.align().unwrap_or(1) as u64;

			let vmt_sym_name = format!(
				"vmt_{}",
				ManglerQW::generate(ctx.src, ctx.deps, ctx.sin, it.path)
			);
			let table = ctx.cre.extra(&method_symbs);

			let arch_int_ty = ctx.tin.ty_arch_int();
			let ptr_ty = ctx.tin.ty_ptr(ctx.cre, sum, 0)?;

			let mut vmt_fields = vec![arch_int_ty, arch_int_ty, ptr_ty];
			for _ in 0..method_symbs.len() {
				vmt_fields.push(ptr_ty);
			}

			let rng = ctx.cre.extra(&vmt_fields);
			let struct_kind = mir::TypeKind::Struct(rng);
			let ety = mir::Type {
				kind: struct_kind,
				layout: Layouter::layout(sum, &struct_kind, ctx.tin.layinfo, ctx.cre)?,
			}
			.push(ctx.cre);

			let vmt_id = mir::Symbol {
				name: ctx.cre.sym(&vmt_sym_name),
				kind: mir::SymbolKind::Vmt { size, align, table },
				stat: mir::SymbolStat::Private,
				ety,
				shader: None,
			}
			.push(ctx.cre);
			ctx
				.cmap
				.cache_vmt
				.insert((struct_ty, trait_ty.unwrap()), vmt_id);
		}

		Success(())
	}

	pub fn get_or_low_vmt(
		ctx: &mut Ctx,
		sum: &mut Summary,
		struct_ty: hir::TypeId,
		iface_ty: hir::TypeId,
	) -> Status<mir::SymbId> {
		if let Some(&symb_id) = ctx.cmap.cache_vmt.get(&(struct_ty, iface_ty)) {
			return Success(symb_id);
		}

		fn find_impl_in_ns(
			src: &hir::Krate,
			rng: hir::ItemRng,
			struct_ty: hir::TypeId,
			iface_ty: hir::TypeId,
		) -> Option<(hir::ItemId, hir::ItemRng)> {
			for id in src.extra_get(rng) {
				let it = src.get(id);
				match it.kind {
					hir::ItemKind::Impl {
						type_ty: s,
						trait_ty: Some(i),
						methods,
					} if s == struct_ty && i == iface_ty => return Some((id, methods)),
					hir::ItemKind::NameSpace { rng: sub_rng } => {
						if let Some(found) = find_impl_in_ns(src, sub_rng, struct_ty, iface_ty) {
							return Some(found);
						}
					}
					_ => {}
				}
			}
			None
		}

		let root = ctx.src.root().unwrap();
		let hir::ItemKind::RootNS { rng } = ctx.src.get(root).kind else {
			unreachable!()
		};

		if let Some((id, methods)) = find_impl_in_ns(ctx.src, rng, struct_ty, iface_ty) {
			let it = ctx.src.get(id);
			Self::low_impl(ctx, sum, it, struct_ty, Some(iface_ty), methods)?;
			return Success(
				*ctx
					.cmap
					.cache_vmt
					.get(&(struct_ty, iface_ty))
					.expect("vmt must be cached"),
			);
		}

		// Search dependency crates for cross-crate iface impl
		let mut candidate_cids = vec![struct_ty.cid()];
		if iface_ty.cid() != struct_ty.cid() {
			candidate_cids.push(iface_ty.cid());
		}
		for cid in candidate_cids {
			if cid == ctx.src.cid() {
				continue;
			}
			let dep_krate = ctx.get_krate(cid);
			let found = dep_krate.impl_items().into_iter().find_map(|impl_id| {
				if let hir::ItemKind::Impl {
					type_ty: s,
					trait_ty: Some(i),
					methods,
				} = dep_krate.get(impl_id).kind
					&& s == struct_ty
					&& i == iface_ty
				{
					Some((impl_id, methods))
				} else {
					None
				}
			});

			if let Some((impl_id, methods)) = found {
				let method_ids: Vec<hir::ItemId> = ctx.get_krate(cid).extra_get(methods).collect();
				let mut method_symbs = Vec::with_capacity(method_ids.len());
				for mid in method_ids {
					if let Some(sym_id) = Self::low(ctx, sum, mid)? {
						method_symbs.push(sym_id);
					}
				}

				let struct_mir_ty = TypeLow::low(ctx, sum, struct_ty)?;
				let struct_type = ctx.cre.get(struct_mir_ty);
				let size = struct_type.layout.size().unwrap_or(0);
				let align = struct_type.layout.align().unwrap_or(1) as u64;

				let impl_path = ctx.get(impl_id).path;
				let vmt_sym_name = format!(
					"vmt_{}",
					ManglerQW::generate(ctx.get_krate(cid), ctx.deps, ctx.sin, impl_path)
				);
				let table = ctx.cre.extra(&method_symbs);

				let arch_int_ty = ctx.tin.ty_arch_int();
				let ptr_ty = ctx.tin.ty_ptr(ctx.cre, sum, 0)?;

				let mut vmt_fields = vec![arch_int_ty, arch_int_ty, ptr_ty];
				for _ in 0..method_symbs.len() {
					vmt_fields.push(ptr_ty);
				}

				let rng = ctx.cre.extra(&vmt_fields);
				let struct_kind = mir::TypeKind::Struct(rng);
				let ety = mir::Type {
					kind: struct_kind,
					layout: Layouter::layout(sum, &struct_kind, ctx.tin.layinfo, ctx.cre)?,
				}
				.push(ctx.cre);

				let vmt_id = mir::Symbol {
					name: ctx.cre.sym(&vmt_sym_name),
					kind: mir::SymbolKind::Vmt { size, align, table },
					stat: mir::SymbolStat::Private,
					ety,
					shader: None,
				}
				.push(ctx.cre);
				ctx.cmap.cache_vmt.insert((struct_ty, iface_ty), vmt_id);
				return Success(vmt_id);
			}
		}

		panic!(
			"VMT not found for struct {:?} and iface {:?}",
			struct_ty, iface_ty
		);
	}
}


fn convert_vis(it: &hir::Item) -> mir::SymbolStat {
	match it.vis {
		hir::ItemVis::Private => mir::SymbolStat::Private,

		hir::ItemVis::Public(svis) => match svis {
			hir::SymVis::Import => mir::SymbolStat::Import,
			hir::SymVis::Export => mir::SymbolStat::Export,
			hir::SymVis::Internal => mir::SymbolStat::Internal,
		},
	}
}
