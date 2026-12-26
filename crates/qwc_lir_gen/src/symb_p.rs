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
use qwc_lir::{self as lir, PushOkApi};
use qwc_mangling::{Mangler, ManglerBare, ManglerQW};
use qwc_target::DialectOption;

use crate::{
	BlokLow, Ctx, TypeLow, FunBuilder, RawTerminator, Layouter, builder::ExprEmit, expr_p::ExprLow,
};


fn tier_suffix(tier: lir::SimdTier) -> &'static str {
	match tier {
		lir::SimdTier::Sse2 => "sse2",
		lir::SimdTier::Avx2 => "avx2",
		lir::SimdTier::Avx512 => "avx512",
	}
}

pub struct SymbLow;

impl SymbLow {
	pub fn low(ctx: &mut Ctx, sum: &mut Summary, id: hir::ItemId) -> Status<Option<lir::SymbId>> {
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
			if ctx.dialect.contains(DialectOption::NO_LINKER)
				&& matches!(
					it.kind,
					hir::ItemKind::Function { expr: Some(_), .. } | hir::ItemKind::Variable { .. }
				) {
				let src = std::mem::replace(&mut ctx.src, ctx.deps.get(id.cid()));
				let symb = Self::low(ctx, sum, id);
				ctx.src = src;
				return symb;
			}
			let symb = match it.kind {
				hir::ItemKind::Function { kind, .. } => {
					let sym = ctx.get_symbol(id).unwrap().to_string();
					let ety = TypeLow::low_sign(ctx, sum, kind)?;
					let symb = lir::Symbol {
						name: ctx.cre.sym(&sym),
						stat: lir::SymbolStat::Import,
						ety,
						shader: None,
						kind: lir::SymbolKind::Function {
							entry: lir::BlokId::from_any(lir::AnyId::new(0, lir::id::NodeKind::Blok)),
							blocks: lir::BlokRng::empty(),
						},
					}
					.push(ctx.cre);
					Some(symb)
				}
				hir::ItemKind::Variable { kind, ism, .. } => {
					let space = Self::space_of(it);
					let sym = ctx.get_symbol(id).unwrap().to_string();
					let ety = TypeLow::low(ctx, sum, kind)?;
					let symb = lir::Symbol {
						name: ctx.cre.sym(&sym),
						stat: lir::SymbolStat::Import,
						ety,
						shader: None,
						kind: lir::SymbolKind::Variable {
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
				trait_ty, methods, ..
			} => {
				Self::low_impl(ctx, sum, trait_ty.is_some(), methods)?;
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
	) -> Status<lir::SymbId> {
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
				assert_matches!(value, lir::Value::Const(..) | lir::Value::GlobalRef(..));
				Some(value)
			}
			None => None,
		};


		let stat = match convert_vis(it) {
			_ if ctx.src.cid() != ctx.home.cid() => lir::SymbolStat::Private,
			lir::SymbolStat::Private => lir::SymbolStat::Private,
			_ => lir::SymbolStat::Export,
		};

		// Post
		lir::Symbol {
			name: ctx.cre.sym(&sym),
			stat,
			ety,
			shader: None,
			kind: lir::SymbolKind::Variable {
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
	) -> Status<lir::SymbId> {
		let mut sym = if it.attr.is_bare_mangling() {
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
			Some(lir::ShaderStage::Vertex)
		} else if it.attr.contains(ItemAttr::ShaderFragment) {
			Some(lir::ShaderStage::Fragment)
		} else if it.attr.contains(ItemAttr::ShaderCompute) {
			Some(lir::ShaderStage::Compute)
		} else {
			None
		};

		let ety = TypeLow::low_sign(ctx, sum, kind)?;

		let Some(expr) = expr else {
			return lir::Symbol {
				name: ctx.cre.sym(&sym),
				stat: lir::SymbolStat::Import,
				ety,
				shader: None,
				kind: lir::SymbolKind::Function {
					entry: lir::BlokId::from_any(lir::AnyId::new(0, lir::id::NodeKind::Blok)),
					blocks: lir::BlokRng::empty(),
				},
			}
			.push_ok(ctx.cre);
		};

		let is_ret_unit = {
			let ty: &lir::Type = ctx.cre.get(ety);
			match ty.kind {
				lir::TypeKind::Fun { ret, .. } => {
					let ret_ty: &lir::Type = ctx.cre.get(ret);
					matches!(ret_ty.kind, lir::TypeKind::Unit)
				}
				_ => false,
			}
		};

		let param_tys: Vec<lir::TypeId> =
			if let lir::TypeKind::Fun { args, .. } = (ctx.cre.get(ety) as &lir::Type).kind {
				ctx.cre.extra_get(args).collect()
			} else {
				unreachable!()
			};

		let stat = if active_tier.is_some() || ctx.src.cid() != ctx.home.cid() {
			lir::SymbolStat::Private
		} else if it.attr.contains(ItemAttr::Entry) || it.attr.is_shader() {
			lir::SymbolStat::Export
		} else {
			match convert_vis(it) {
				lir::SymbolStat::Private => lir::SymbolStat::Private,
				_ => Self::exported(ctx, it),
			}
		};

		let symb = Self::push_function_stub(ctx, id, &sym, stat, ety, shader);
		if !it.attr.contains(ItemAttr::C) && shader.is_none() {
			let aliases = compute_param_aliases(ctx, kind, &param_tys);
			if aliases.iter().any(|a| *a != lir::ParamAlias::None) {
				ctx.cre.set_param_alias(symb, aliases);
			}
		}

		if it.attr.contains(ItemAttr::SimdDispatch)
			&& shader.is_none()
			&& !ctx
				.dialect
				.intersects(DialectOption::DENY_STACK | DialectOption::SPECIFIED_ADDRESS_SPACES)
		{
			let saved_bits = ctx.simd_bits;
			let tiers = [
				("sse2", 128u32, lir::SimdTier::Sse2),
				("avx2", 256u32, lir::SimdTier::Avx2),
				("avx512", 512u32, lir::SimdTier::Avx512),
			];
			let mut clone_syms = Vec::with_capacity(3);
			for (suffix, bits, tier) in tiers {
				ctx.simd_bits = bits;
				ctx.simd_tier = Some(tier);
				ctx.cmap.cache_type.clear();
				let clone_ety = TypeLow::low_sign(ctx, sum, kind)?;
				let clone_param_tys: Vec<lir::TypeId> =
					if let lir::TypeKind::Fun { args, .. } = (ctx.cre.get(clone_ety) as &lir::Type).kind {
						ctx.cre.extra_get(args).collect()
					} else {
						unreachable!()
					};
				let clone_name = format!("{sym}__{suffix}");
				let clone_sym = lir::Symbol {
					name: ctx.cre.sym(&clone_name),
					stat: lir::SymbolStat::Private,
					ety: clone_ety,
					shader: None,
					kind: lir::SymbolKind::Function {
						entry: lir::BlokId::from_any(lir::AnyId::new(0, lir::id::NodeKind::Blok)),
						blocks: lir::BlokRng::empty(),
					},
				}
				.push(ctx.cre);
				if !it.attr.contains(ItemAttr::C) {
					let aliases = compute_param_aliases(ctx, kind, &clone_param_tys);
					if aliases.iter().any(|a| *a != lir::ParamAlias::None) {
						ctx.cre.set_param_alias(clone_sym, aliases);
					}
				}
				let (entry, blocks) = BlokLow::low_fn(ctx, sum, id, expr, is_ret_unit, &clone_param_tys)?;
				ctx.cre.get_mut(clone_sym).kind = lir::SymbolKind::Function { entry, blocks };
				ctx.cre.set_simd_tier(clone_sym, tier);
				clone_syms.push(clone_sym);
			}
			ctx.simd_bits = saved_bits;
			ctx.simd_tier = None;
			ctx.cmap.cache_type.clear();
			ctx
				.cre
				.set_simd_dispatch(symb, (clone_syms[0], clone_syms[1], clone_syms[2]));
			return Success(symb);
		}

		let (entry, blocks) = BlokLow::low_fn(ctx, sum, id, expr, is_ret_unit, &param_tys)?;
		ctx.cre.get_mut(symb).kind = lir::SymbolKind::Function { entry, blocks };
		if let Some(tier) = active_tier {
			ctx.cre.set_simd_tier(symb, tier);
		}
		if let Some(stage) = shader {
			Self::entry_point(ctx, sum, id, kind, symb, stage)?;
		}
		if it.attr.contains(ItemAttr::Entry)
			&& active_tier.is_none()
			&& ctx.src.cid() == ctx.home.cid()
			&& !ctx
				.dialect
				.intersects(DialectOption::DENY_STACK | DialectOption::SPECIFIED_ADDRESS_SPACES)
		{
			Self::start(ctx, sum, symb, ety)?;
		}

		Success(symb)
	}

	/// The function `qw_entry` that the runtime starts. It calls `main`, whose type is `ety`, and
	/// gives the exit code: what `main` gives if that is a number, else 0.
	fn start(ctx: &mut Ctx, sum: &mut Summary, main: lir::SymbId, ety: lir::TypeId) -> Status<()> {
		let lir::TypeKind::Fun { args, ret } = ctx.cre.get(ety).kind else {
			unreachable!()
		};
		let gives_code = matches!(ctx.cre.get(ret).kind, lir::TypeKind::Int { .. });

		let mut fbld = FunBuilder::new(ctx);
		let code = lir::Expr::Call {
			callee: lir::Value::GlobalRef(main),
			args: lir::ValueRng::empty(),
		}
		.emit(&mut fbld);
		let code = match code {
			Some(code) if gives_code => code.into(),
			_ => lir::Const::Int { bits: 32, val: 0 }.into(),
		};
		RawTerminator::Return(Some(code)).terminate(&mut fbld);
		let (entry, blocks) = fbld.finish(ctx.cre, false);

		let kind = lir::TypeKind::Fun {
			args,
			ret: ctx.tin.ty_i32(),
		};
		let ety = lir::Type {
			kind,
			layout: Layouter::layout(sum, &kind, ctx.tin.layinfo, ctx.cre)?,
		}
		.push(ctx.cre);
		let _: lir::SymbId = lir::Symbol {
			name: ctx.cre.sym("qw_entry"),
			stat: lir::SymbolStat::Export,
			ety,
			shader: None,
			kind: lir::SymbolKind::Function { entry, blocks },
		}
		.push(ctx.cre);
		Success(())
	}

	/// The pipeline values of the shader entry point `id`, from its attributes in HIR.
	fn entry_point(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: hir::ItemId,
		kind: hir::TypeId,
		fun: lir::SymbId,
		stage: lir::ShaderStage,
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
				let mut value = Self::io_value(lir::IoSlot::Param(idx), ty, attr);
				if let lir::IoKind::Resource { writable: w, .. } = &mut value.kind {
					*w = writable;
				}
				inputs.push(value);
			}
		}

		let mut outputs = vec![];
		if let Some(attr) = ctx.src.io_of(hir::IoOwner::Ret(id)) {
			let ty = TypeLow::low(ctx, sum, ret)?;
			outputs.push(Self::io_value(lir::IoSlot::Ret, ty, attr));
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
					outputs.push(Self::io_value(lir::IoSlot::RetField(idx), ty, attr));
				}
			}
		}

		let workgroup = ctx.src.workgroup_of(id).unwrap_or([1, 1, 1]);
		ctx.cre.push_entry(lir::EntryPoint {
			fun,
			stage,
			inputs,
			outputs,
			workgroup,
		});
		Success(())
	}

	fn io_value(slot: lir::IoSlot, ty: lir::TypeId, attr: hir::IoAttr) -> lir::IoValue {
		let kind = match attr.kind {
			hir::IoKind::Location(loc) => lir::IoKind::Location(loc),
			hir::IoKind::PushConstant => lir::IoKind::PushConstant,
			hir::IoKind::Resource { group, binding } => lir::IoKind::Resource {
				group,
				binding,
				writable: false,
			},
			hir::IoKind::Builtin(b) => lir::IoKind::Builtin(Self::builtin(b)),
		};

		let interp = match attr.interp {
			hir::Interpolation::Smooth => lir::Interpolation::Smooth,
			hir::Interpolation::Flat => lir::Interpolation::Flat,
			hir::Interpolation::NoPerspective => lir::Interpolation::NoPerspective,
		};
		lir::IoValue {
			slot,
			ty,
			kind,
			interp,
			invariant: attr.invariant,
		}
	}

	pub(crate) fn builtin(b: hir::Builtin) -> lir::Builtin {
		use hir::Builtin as H;
		use lir::Builtin as M;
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
		stat: lir::SymbolStat,
		ety: lir::TypeId,
		shader: Option<lir::ShaderStage>,
	) -> lir::SymbId {
		let symb = lir::Symbol {
			name: ctx.cre.sym(sym),
			stat,
			ety,
			shader,
			kind: lir::SymbolKind::Function {
				entry: lir::BlokId::from_any(lir::AnyId::new(0, lir::id::NodeKind::Blok)),
				blocks: lir::BlokRng::empty(),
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


	fn exported(ctx: &Ctx, it: &hir::Item) -> lir::SymbolStat {
		match *ctx.get(it.path) {
			hir::DefPath::Spec { .. } => lir::SymbolStat::Shared,
			_ => lir::SymbolStat::Export,
		}
	}

	fn low_method_sym(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: hir::ItemId,
		it: &hir::Item,
		kind: hir::TypeId,
		expr: hir::ExprId,
		is_trait: bool,
	) -> Status<lir::SymbId> {
		let sym = if it.attr.is_bare_mangling() {
			if let Some(name) = it.name {
				ctx.sin.str(name).to_string()
			} else {
				ManglerBare::generate(ctx.src, ctx.deps, ctx.sin, it.path)
			}
		} else {
			ManglerQW::generate(ctx.src, ctx.deps, ctx.sin, it.path)
		};

		let ety = TypeLow::low_sign(ctx, sum, kind)?;

		let is_ret_unit = {
			let lir::TypeKind::Fun { ret, .. } = ctx.cre.get(ety).kind else {
				unreachable!()
			};

			let ret_ty = ctx.cre.get(ret);
			matches!(ret_ty.kind, lir::TypeKind::Unit)
		};

		let param_tys: Vec<lir::TypeId> = if let lir::TypeKind::Fun { args, .. } = ctx.cre.get(ety).kind
		{
			ctx.cre.extra_get(args).collect()
		} else {
			unreachable!()
		};

		let stat = if is_trait {
			Self::exported(ctx, it)
		} else {
			match convert_vis(it) {
				lir::SymbolStat::Private => lir::SymbolStat::Private,
				_ => Self::exported(ctx, it),
			}
		};

		let symb = Self::push_function_stub(ctx, id, &sym, stat, ety, None);
		let (entry, blocks) = BlokLow::low_fn(ctx, sum, id, expr, is_ret_unit, &param_tys)?;
		ctx.cre.get_mut(symb).kind = lir::SymbolKind::Function { entry, blocks };

		Success(symb)
	}

	fn low_impl(
		ctx: &mut Ctx,
		sum: &mut Summary,
		is_trait: bool,
		methods: hir::ItemRng,
	) -> Status<()> {
		for id in ctx.src.extra_get(methods) {
			Self::low_impl_method(ctx, sum, id, is_trait)?;
		}
		Success(())
	}

	fn low_impl_method(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: hir::ItemId,
		is_trait: bool,
	) -> Status<Option<lir::SymbId>> {
		if let Some(&symb) = ctx.cmap.cache_item.get(&id) {
			return Success(symb);
		}
		let it = ctx.src.get(id);
		let symb = if let hir::ItemKind::Function {
			kind,
			expr: Some(expr),
		} = it.kind
			&& !it.attr.contains(hir::ItemAttr::Template)
		{
			Some(Self::low_method_sym(
				ctx, sum, id, it, kind, expr, is_trait,
			)?)
		} else {
			None
		};
		ctx.cmap.cache_item.insert(id, symb);
		Success(symb)
	}

	/// The impl of exactly these two types, of this crate or a dependency.
	fn find_impl(
		ctx: &Ctx,
		type_ty: hir::TypeId,
		trait_ty: hir::TypeId,
	) -> Option<(hir::ItemId, hir::ItemRng)> {
		std::iter::once(ctx.src)
			.chain(ctx.deps.iter())
			.find_map(|krate| {
				krate
					.impl_items()
					.into_iter()
					.find_map(|id| match krate.get(id).kind {
						hir::ItemKind::Impl {
							type_ty: ty,
							trait_ty: Some(of),
							methods,
							..
						} if ty == type_ty && of == trait_ty => Some((id, methods)),
						_ => None,
					})
			})
	}

	pub fn get_or_low_vmt(
		ctx: &mut Ctx,
		sum: &mut Summary,
		struct_ty: hir::TypeId,
		iface_ty: hir::TypeId,
	) -> Status<lir::SymbId> {
		let key = (ctx.conv.ty(struct_ty), ctx.conv.ty(iface_ty));
		if let Some(&symb_id) = ctx.cmap.cache_vmt.get(&key) {
			return Success(symb_id);
		}

		// The methods in the order `TypeLow::low_iface` gives them slots
		let mut table = vec![];
		for method in hir::DynMethod::all(&|cid| ctx.get_krate(cid), iface_ty) {
			let found = Self::find_impl(ctx, struct_ty, method.trait_ty).and_then(|(_, methods)| {
				hir_krate(ctx, methods.cid())
					.extra_get(methods)
					.find(|&id| ctx.get(id).name == Some(method.name))
			});
			let id = found.expect("the impl behind a `&dyn` must exist");
			let symb = if id.cid() == ctx.src.cid() {
				Self::low_impl_method(ctx, sum, id, true)?
			} else {
				Self::low(ctx, sum, id)?
			};
			table.push(symb.expect("a method behind a `&dyn` must have a symbol"));
		}

		let ty = TypeLow::low(ctx, sum, struct_ty)?;
		let layout = ctx.cre.get(ty).layout;
		let size = layout.size().unwrap_or(0);
		let align = layout.align().unwrap_or(1) as u64;

		let base = match Self::find_impl(ctx, struct_ty, iface_ty) {
			Some((id, _)) => ManglerQW::generate(
				hir_krate(ctx, id.cid()),
				ctx.deps,
				ctx.sin,
				ctx.get(id).path,
			),
			None => ctx.cmap.cache_vmt.len().to_string(),
		};
		let table = ctx.cre.extra(&table);
		let vmt_id = lir::Symbol {
			name: ctx.cre.sym(&format!("vmt_{base}")),
			kind: lir::SymbolKind::Vmt { size, align, table },
			stat: lir::SymbolStat::Private,
			ety: TypeLow::low(ctx, sum, iface_ty)?,
			shader: None,
		}
		.push(ctx.cre);
		ctx.cmap.cache_vmt.insert(key, vmt_id);
		Success(vmt_id)
	}
}


fn convert_vis(it: &hir::Item) -> lir::SymbolStat {
	match it.vis {
		hir::ItemVis::Private if it.attr.contains(hir::ItemAttr::Reached) => lir::SymbolStat::Internal,
		hir::ItemVis::Private => lir::SymbolStat::Private,

		hir::ItemVis::Public(svis) => match svis {
			hir::SymVis::Import => lir::SymbolStat::Import,
			hir::SymVis::Export => lir::SymbolStat::Export,
			hir::SymVis::Internal => lir::SymbolStat::Internal,
		},
	}
}

fn compute_param_aliases(
	ctx: &Ctx,
	hir_fn_ty: hir::TypeId,
	lir_param_tys: &[lir::TypeId],
) -> Vec<lir::ParamAlias> {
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
			if !matches!(
				(ctx.cre.get(lty) as &lir::Type).kind,
				lir::TypeKind::Ptr { .. }
			) {
				return lir::ParamAlias::None;
			}
			match ctx.get(hty).kind {
				// Partial borrow views share the base struct pointer across disjoint fields;
				// never emit `noalias` or `readonly` on the whole struct pointer!
				hir::TypeKind::Ref { view, .. } if view.is_partial() => lir::ParamAlias::None,
				hir::TypeKind::Ref { poly_mut: true, .. } => lir::ParamAlias::None,
				hir::TypeKind::Ref { ism: true, .. } => lir::ParamAlias::NoAlias,
				hir::TypeKind::Ref {
					kind: inner,
					ism: false,
					..
				} => {
					if contains_unsafe_cell(ctx, inner, unsafe_cell_path) {
						lir::ParamAlias::None
					} else {
						lir::ParamAlias::ReadOnly
					}
				}
				_ => lir::ParamAlias::None,
			}
		})
		.collect()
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
