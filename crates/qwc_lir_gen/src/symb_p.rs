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
use qwc_lir::{self as mir, PushOkApi};
use qwc_mangling::{Mangler, ManglerBare, ManglerQW};

use crate::{BlokLow, Ctx, TypeLow, FunBuilder, Layouter, expr_p::ExprLow};


fn tier_suffix(tier: mir::SimdTier) -> &'static str {
	match tier {
		mir::SimdTier::Sse2 => "sse2",
		mir::SimdTier::Avx2 => "avx2",
		mir::SimdTier::Avx512 => "avx512",
	}
}

pub struct SymbLow;

impl SymbLow {
	pub fn low(ctx: &mut Ctx, sum: &mut Summary, id: hir::ItemId) -> Status<Option<mir::SymbId>> {
		if let Some(tier) = ctx.simd_tier
			&& id.cid() == ctx.src.cid()
		{
			let it = ctx.src.get(id);
			if let hir::ItemKind::Function {
				kind,
				expr: Some(expr),
			} = it.kind
				&& !it.attr.contains(ItemAttr::C)
				&& !it.attr.contains(ItemAttr::Template)
				&& !it.attr.contains(ItemAttr::SimdDispatch)
			{
				if let Some(&cached) = ctx.cmap.cache_tier_item.get(&(id, tier)) {
					return Success(cached);
				}
				let symb = Some(Self::low_function(ctx, sum, id, it, kind, Some(expr))?);
				ctx.cmap.cache_tier_item.insert((id, tier), symb);
				return Success(symb);
			}
		}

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
					let space = Self::space_of(it);
					let sym = ctx.get_symbol(id).unwrap().to_string();
					let ety = TypeLow::low(ctx, sum, kind)?;
					let symb = mir::Symbol {
						name: ctx.cre.sym(&sym),
						stat: mir::SymbolStat::Import,
						ety,
						shader: None,
						kind: mir::SymbolKind::Variable {
							value: None,
							ism,
							space,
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


	/// The address space of a module variable: its target's default, or workgroup memory.
	fn space_of(it: &hir::Item) -> u16 {
		if it.attr.contains(ItemAttr::Workgroup) {
			qwc_target::GpuAddrSpace::Workgroup as u16
		} else {
			0
		}
	}

	fn low_variable(
		ctx: &mut Ctx,
		sum: &mut Summary,
		it: &hir::Item,
		kind: hir::TypeId,
		expr: Option<hir::ExprId>,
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

		let value = match expr {
			Some(expr) => {
				let value = ExprLow::low(ctx, sum, &mut FunBuilder::new(ctx), expr)?.unwrap();
				assert_matches!(value, mir::Value::Const(..) | mir::Value::GlobalRef(..));
				Some(value)
			}
			None => None,
		};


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
			kind: mir::SymbolKind::Variable {
				value,
				ism,
				space: Self::space_of(it),
			},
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
		let mut sym = if it.attr.contains(ItemAttr::Entry) {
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
		let active_tier = if !it.attr.contains(ItemAttr::SimdDispatch) {
			ctx.simd_tier
		} else {
			None
		};
		if let Some(tier) = active_tier {
			sym.push_str("__");
			sym.push_str(tier_suffix(tier));
		}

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

		let stat = if active_tier.is_some() {
			mir::SymbolStat::Private
		} else if it.attr.contains(ItemAttr::Entry) || it.attr.is_shader() {
			mir::SymbolStat::Export
		} else {
			match convert_vis(it) {
				mir::SymbolStat::Private => mir::SymbolStat::Private,
				_ => mir::SymbolStat::Export,
			}
		};

		let symb = Self::push_function_stub(ctx, id, &sym, stat, ety, shader);
		if !it.attr.contains(ItemAttr::C) && shader.is_none() {
			let aliases = compute_param_aliases(ctx, kind, &param_tys);
			if aliases.iter().any(|a| *a != mir::ParamAlias::None) {
				ctx.cre.set_param_alias(symb, aliases);
			}
		}

		if it.attr.contains(ItemAttr::SimdDispatch)
			&& shader.is_none()
			&& !ctx
				.dialect
				.intersects(qwc_target::DialectOption::DENY_STACK | qwc_target::DialectOption::SPECIFIED_ADDRESS_SPACES)
		{
			let saved_bits = ctx.simd_bits;
			let tiers = [
				("sse2", 128u32, mir::SimdTier::Sse2),
				("avx2", 256u32, mir::SimdTier::Avx2),
				("avx512", 512u32, mir::SimdTier::Avx512),
			];
			let mut clone_syms = Vec::with_capacity(3);
			for (suffix, bits, tier) in tiers {
				ctx.simd_bits = bits;
				ctx.simd_tier = Some(tier);
				ctx.cmap.cache_type.clear();
				let clone_ety = TypeLow::low(ctx, sum, kind)?;
				let clone_param_tys: Vec<mir::TypeId> =
					if let mir::TypeKind::Fun { args, .. } = (ctx.cre.get(clone_ety) as &mir::Type).kind {
						ctx.cre.extra_get(args).collect()
					} else {
						unreachable!()
					};
				let clone_name = format!("{sym}__{suffix}");
				let clone_sym = mir::Symbol {
					name: ctx.cre.sym(&clone_name),
					stat: mir::SymbolStat::Private,
					ety: clone_ety,
					shader: None,
					kind: mir::SymbolKind::Function {
						entry: mir::BlokId::from_any(mir::AnyId::new(0, mir::id::NodeKind::Blok)),
						blocks: mir::BlokRng::empty(),
					},
				}
				.push(ctx.cre);
				if !it.attr.contains(ItemAttr::C) {
					let aliases = compute_param_aliases(ctx, kind, &clone_param_tys);
					if aliases.iter().any(|a| *a != mir::ParamAlias::None) {
						ctx.cre.set_param_alias(clone_sym, aliases);
					}
				}
				let (entry, blocks) =
					BlokLow::low_fn(ctx, sum, id, expr, is_ret_unit, &clone_param_tys)?;
				ctx.cre.get_mut(clone_sym).kind = mir::SymbolKind::Function { entry, blocks };
				ctx.cre.set_simd_tier(clone_sym, tier);
				clone_syms.push(clone_sym);
			}
			ctx.simd_bits = saved_bits;
			ctx.simd_tier = None;
			ctx.cmap.cache_type.clear();
			ctx.cre
				.set_simd_dispatch(symb, (clone_syms[0], clone_syms[1], clone_syms[2]));
			return Success(symb);
		}

		let (entry, blocks) = BlokLow::low_fn(ctx, sum, id, expr, is_ret_unit, &param_tys)?;
		ctx.cre.get_mut(symb).kind = mir::SymbolKind::Function { entry, blocks };
		if let Some(tier) = active_tier {
			ctx.cre.set_simd_tier(symb, tier);
		}
		if let Some(stage) = shader {
			Self::entry_point(ctx, sum, id, kind, symb, stage)?;
		}

		Success(symb)
	}

	/// The pipeline values of the shader entry point `id`, from its attributes in HIR.
	fn entry_point(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: hir::ItemId,
		kind: hir::TypeId,
		fun: mir::SymbId,
		stage: mir::ShaderStage,
	) -> Status<()> {
		let hir::TypeKind::Fun { args, ret, .. } = ctx.get(kind).kind else {
			unreachable!()
		};
		let params: Vec<hir::TypeId> = ctx
			.get_krate(kind.cid())
			.extra_get(args)
			.map(|t| match *ctx.get(t) {
				hir::Thing::NamedType(_, ty) => ty,
				_ => unreachable!(),
			})
			.collect();

		let mut inputs = vec![];
		for (idx, ty) in params.into_iter().enumerate() {
			let idx = idx as u32;
			if let Some(attr) = ctx.src.io_of(hir::IoOwner::Param(id, idx)) {
				let writable = matches!(ctx.get(ty).kind, hir::TypeKind::Ref { ism: true, .. });
				let ty = TypeLow::low(ctx, sum, ty)?;
				let mut value = Self::io_value(mir::IoSlot::Param(idx), ty, attr);
				if let mir::IoKind::Resource { writable: w, .. } = &mut value.kind {
					*w = writable;
				}
				inputs.push(value);
			}
		}

		let mut outputs = vec![];
		if let Some(attr) = ctx.src.io_of(hir::IoOwner::Ret(id)) {
			let ty = TypeLow::low(ctx, sum, ret)?;
			outputs.push(Self::io_value(mir::IoSlot::Ret, ty, attr));
		} else if let hir::TypeKind::ItemStruct { fields, .. } = ctx.get(ret).kind {
			let fields: Vec<hir::TypeId> = ctx
				.get_krate(ret.cid())
				.extra_get(fields)
				.map(|t| match *ctx.get(t) {
					hir::Thing::NamedType(_, ty) => ty,
					_ => unreachable!(),
				})
				.collect();
			for (idx, field) in fields.into_iter().enumerate() {
				let idx = idx as u32;
				let attr = ctx
					.get_krate(ret.cid())
					.io_of(hir::IoOwner::Field(ret, idx));
				if let Some(attr) = attr {
					let ty = TypeLow::low(ctx, sum, field)?;
					outputs.push(Self::io_value(mir::IoSlot::RetField(idx), ty, attr));
				}
			}
		}

		let workgroup = ctx.src.workgroup_of(id).unwrap_or([1, 1, 1]);
		ctx.cre.push_entry(mir::EntryPoint {
			fun,
			stage,
			inputs,
			outputs,
			workgroup,
		});
		Success(())
	}

	fn io_value(slot: mir::IoSlot, ty: mir::TypeId, attr: hir::IoAttr) -> mir::IoValue {
		let kind = match attr.kind {
			hir::IoKind::Location(loc) => mir::IoKind::Location(loc),
			hir::IoKind::PushConstant => mir::IoKind::PushConstant,
			hir::IoKind::Resource { group, binding } => mir::IoKind::Resource {
				group,
				binding,
				writable: false,
			},
			hir::IoKind::Builtin(b) => mir::IoKind::Builtin(Self::builtin(b)),
		};

		let interp = match attr.interp {
			hir::Interpolation::Smooth => mir::Interpolation::Smooth,
			hir::Interpolation::Flat => mir::Interpolation::Flat,
			hir::Interpolation::NoPerspective => mir::Interpolation::NoPerspective,
		};
		mir::IoValue {
			slot,
			ty,
			kind,
			interp,
			invariant: attr.invariant,
		}
	}

	pub(crate) fn builtin(b: hir::Builtin) -> mir::Builtin {
		use hir::Builtin as H;
		use mir::Builtin as M;
		match b {
			H::Position => M::Position,
			H::PointSize => M::PointSize,
			H::VertexIndex => M::VertexIndex,
			H::InstanceIndex => M::InstanceIndex,
			H::FragCoord => M::FragCoord,
			H::FrontFacing => M::FrontFacing,
			H::FragDepth => M::FragDepth,
			H::SampleIndex => M::SampleIndex,
			H::GlobalInvocationId => M::GlobalInvocationId,
			H::LocalInvocationId => M::LocalInvocationId,
			H::LocalInvocationIndex => M::LocalInvocationIndex,
			H::WorkgroupId => M::WorkgroupId,
			H::NumWorkgroups => M::NumWorkgroups,
			H::SubgroupSize => M::SubgroupSize,
			H::SubgroupInvocationId => M::SubgroupInvocationId,
		}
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
		if let Some(tier) = ctx.simd_tier {
			ctx.cmap.cache_tier_item.insert((id, tier), Some(symb));
		} else {
			ctx.cmap.cache_item.insert(id, Some(symb));
		}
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
		let (entry, blocks) = BlokLow::low_fn(ctx, sum, id, expr, is_ret_unit, &param_tys)?;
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
			.map(|id| {
				!ctx.dialect
					.contains(qwc_target::DialectOption::SPECIFIED_ADDRESS_SPACES)
					&& is_dyn_compatible_trait(ctx, id)
			})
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
			let struct_kind = mir::TypeKind::Struct(rng, mir::StructRule::NATURAL);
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
				let struct_kind = mir::TypeKind::Struct(rng, mir::StructRule::NATURAL);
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

fn compute_param_aliases(
	ctx: &Ctx,
	hir_fn_ty: hir::TypeId,
	lir_param_tys: &[mir::TypeId],
) -> Vec<mir::ParamAlias> {
	let unsafe_cell_path = ctx
		.src
		.lang_item(hir::LangKey::TypeUnsafeCell)
		.or_else(|| ctx.deps.lang_item(hir::LangKey::TypeUnsafeCell))
		.and_then(|item_id| {
			let item = ctx.get(item_id);
			if let hir::ItemKind::Using { kind } = item.kind {
				unwrap_hir_type_path(ctx, kind).or(Some(item.path))
			} else {
				Some(item.path)
			}
		});

	let fn_owner = hir_krate(ctx, hir_fn_ty.cid());
	let hir::TypeKind::Fun {
		self_kind, args, ..
	} = fn_owner.get(hir_fn_ty).kind
	else {
		return Vec::new();
	};

	let mut hir_params = Vec::new();
	if let Some(st) = self_kind {
		hir_params.push(st);
	}
	for arg_id in fn_owner.extra_get(args) {
		if let hir::Thing::NamedType(_, t) = *ctx.get(arg_id) {
			hir_params.push(t);
		}
	}

	hir_params
		.iter()
		.zip(lir_param_tys.iter())
		.map(|(&hty, &lty)| {
			// Only emit LLVM pointer attributes on thin LIR pointer parameters.
			if !matches!((ctx.cre.get(lty) as &mir::Type).kind, mir::TypeKind::Ptr { .. }) {
				return mir::ParamAlias::None;
			}
			match ctx.get(hty).kind {
				// Partial borrow views share the base struct pointer across disjoint fields;
				// never emit `noalias` or `readonly` on the whole struct pointer!
				hir::TypeKind::Ref { view, .. } if view.is_partial() => mir::ParamAlias::None,
				hir::TypeKind::Ref { poly_mut: true, .. } => mir::ParamAlias::None,
				hir::TypeKind::Ref { ism: true, .. } => mir::ParamAlias::NoAlias,
				hir::TypeKind::Ref {
					kind: inner,
					ism: false,
					..
				} => {
					if contains_unsafe_cell(ctx, inner, unsafe_cell_path) {
						mir::ParamAlias::None
					} else {
						mir::ParamAlias::ReadOnly
					}
				}
				_ => mir::ParamAlias::None,
			}
		})
		.collect()
}

fn is_dyn_compatible_trait(ctx: &Ctx, trait_ty: hir::TypeId) -> bool {
	let hir::TypeKind::ItemTrait { methods, .. } = ctx.get(trait_ty).kind else {
		return false;
	};
	let krate = ctx.get_krate(trait_ty.cid());
	let mut any = false;
	for mid in krate.extra_get(methods) {
		any = true;
		let hir::Thing::NamedType(_, fn_ty) = *krate.get(mid) else {
			return false;
		};
		let hir::TypeKind::Fun {
			self_kind, ret, ..
		} = ctx.get(fn_ty).kind
		else {
			return false;
		};
		if !self_kind.is_some_and(|st| matches!(ctx.get(st).kind, hir::TypeKind::Ref { .. })) {
			return false;
		}
		if matches!(ctx.get(ret).kind, hir::TypeKind::GenericSelfType) {
			return false;
		}
	}
	any
}

fn hir_krate<'a>(ctx: &'a Ctx, cid: hir::CID) -> &'a hir::Krate {
	if cid == ctx.src.cid() {
		ctx.src
	} else {
		ctx.deps.get(cid)
	}
}

fn unwrap_hir_type_path(ctx: &Ctx, mut ty: hir::TypeId) -> Option<hir::DefPathId> {
	loop {
		let node = ctx.get(ty);
		match node.kind {
			hir::TypeKind::GenericRaw { kind, .. } => ty = kind,
			_ => return node.path(),
		}
	}
}

fn contains_unsafe_cell(
	ctx: &Ctx,
	ty: hir::TypeId,
	unsafe_cell_path: Option<hir::DefPathId>,
) -> bool {
	let Some(uc_path) = unsafe_cell_path else {
		return false;
	};
	let mut visiting = rustc_hash::FxHashSet::default();
	contains_unsafe_cell_inner(ctx, ty, uc_path, &mut visiting)
}

fn contains_unsafe_cell_inner(
	ctx: &Ctx,
	ty: hir::TypeId,
	uc_path: hir::DefPathId,
	visiting: &mut rustc_hash::FxHashSet<hir::TypeId>,
) -> bool {
	if !visiting.insert(ty) {
		return false;
	}
	let node = ctx.get(ty);
	if let Some(p) = node.path() {
		if p == uc_path {
			return true;
		}
		if let hir::DefPath::Spec { origin, .. } = *ctx.get(p) {
			let orig = match origin {
				hir::SpecOrigin::Item(id) => Some(ctx.get(id).path),
				hir::SpecOrigin::Type(id) => ctx.get(id).path(),
			};
			if orig == Some(uc_path) {
				return true;
			}
		}
	}
	let owner = hir_krate(ctx, ty.cid());
	match node.kind {
		hir::TypeKind::Array(elem, _) | hir::TypeKind::Range(elem) => {
			contains_unsafe_cell_inner(ctx, elem, uc_path, visiting)
		}
		hir::TypeKind::Tuple(elems) | hir::TypeKind::ItemTuple { fields: elems, .. } => owner
			.extra_get(elems)
			.any(|e| contains_unsafe_cell_inner(ctx, e, uc_path, visiting)),
		hir::TypeKind::Struct(fields) | hir::TypeKind::ItemStruct { fields, .. } => {
			owner.extra_get(fields).any(|fid| {
				if let hir::Thing::NamedType(_, fty) = *ctx.get(fid) {
					contains_unsafe_cell_inner(ctx, fty, uc_path, visiting)
				} else {
					false
				}
			})
		}
		hir::TypeKind::ItemVariant { cases, .. } => owner.extra_get(cases).any(|cid| {
			if let hir::Thing::NamedType(_, cty) = *ctx.get(cid) {
				contains_unsafe_cell_inner(ctx, cty, uc_path, visiting)
			} else {
				false
			}
		}),
		_ => false,
	}
}
