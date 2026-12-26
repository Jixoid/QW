// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{
	Status::{self, Success},
	Summary,
};
use qwc_lir::{self as lir, PushOkApi, Value};
use qwc_mir as mir;
use qwc_string_interner::Sid;
use qwc_target::{DialectOption, GpuAddrSpace};

use crate::{
	Ctx, Layouter, TypeLow,
	body::{self, BodyLow},
	builder::{FunBuilder, RawTerminator},
};


pub struct SymbLow;

impl SymbLow {
	/// Lowers what the crate has to hold, and all that it uses.
	pub fn low_all(ctx: &mut Ctx, sum: &mut Summary) -> Status<()> {
		for &id in &ctx.mir.roots {
			Self::get(ctx, sum, id)?;
		}
		while let Some((id, tier, symb)) = ctx.cmap.pending.pop_front() {
			ctx.set_tier(tier);
			Self::body(ctx, sum, id, symb)?;
		}
		Success(())
	}

	fn has_tiers(ctx: &Ctx, fun: &mir::Fun) -> bool {
		(fun.simd_dispatch && fun.shader.is_none())
			&& !(ctx.dialect)
				.intersects(DialectOption::DENY_STACK | DialectOption::SPECIFIED_ADDRESS_SPACES)
	}

	/// The symbol `id`; the body of a function follows later.
	pub fn get(ctx: &mut Ctx, sum: &mut Summary, id: mir::SymId) -> Status<lir::SymbId> {
		let symbol = ctx.mir.symbol(id);
		// What a function made for a tier of SIMD calls is made for the same tier.
		let tier = match &symbol.kind {
			mir::SymbolKind::Fun(fun) if fun.body.is_some() && !fun.c && !fun.simd_dispatch => {
				ctx.simd_tier
			}
			_ => None,
		};
		if let Some(&symb) = ctx.cmap.symbols.get(&(id, tier)) {
			return Success(symb);
		}
		let before = ctx.simd_tier;
		ctx.set_tier(tier);
		let symb = Self::make(ctx, sum, id, tier)?;
		ctx.set_tier(before);
		Success(symb)
	}

	fn make(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: mir::SymId,
		tier: Option<lir::SimdTier>,
	) -> Status<lir::SymbId> {
		let mir = ctx.mir;
		let symbol = mir.symbol(id);
		let mut it = lir::Symbol {
			name: ctx.cre.sym(&symbol.name),
			stat: symbol.stat,
			ety: ctx.tin.ty_unit(),
			shader: None,
			kind: Self::no_body(),
		};
		match &symbol.kind {
			mir::SymbolKind::Fun(fun) => {
				it.ety = TypeLow::sign(ctx, sum, fun.sig)?;
				it.shader = fun.shader.as_ref().map(|shader| shader.stage);
				if let Some(tier) = tier {
					it.name = (ctx.cre).sym(&format!("{}__{}", symbol.name, tier_suffix(tier)));
					it.stat = lir::SymbolStat::Private;
				}
				let symb = it.push(ctx.cre);
				ctx.cmap.symbols.insert((id, tier), symb);
				if fun.body.is_some() {
					Self::aliases(ctx, fun, symb);
					ctx.cmap.pending.push_back((id, tier, symb));
				}
				Success(symb)
			}
			mir::SymbolKind::Var {
				ty,
				value,
				ism,
				workgroup,
			} => {
				it.ety = TypeLow::of(ctx, sum, *ty)?;
				let value = match value {
					Some(value) => Some(body::constant(ctx, sum, value)?),
					None => None,
				};
				it.kind = lir::SymbolKind::Variable {
					value,
					ism: *ism,
					space: match workgroup {
						true => GpuAddrSpace::Workgroup as u16,
						false => 0,
					},
				};
				let symb = it.push(ctx.cre);
				ctx.cmap.symbols.insert((id, tier), symb);
				Success(symb)
			}
			mir::SymbolKind::Vmt { of, iface, methods } => {
				let mut table = vec![];
				for &method in methods {
					table.push(Self::get(ctx, sum, method)?);
				}
				let of = TypeLow::of(ctx, sum, *of)?;
				let layout = ctx.cre.get(of).layout;
				it.ety = TypeLow::of(ctx, sum, *iface)?;
				it.kind = lir::SymbolKind::Vmt {
					size: layout.size().unwrap_or(0),
					align: layout.align().unwrap_or(1) as u64,
					table: ctx.cre.extra(&table),
				};
				let symb = it.push(ctx.cre);
				ctx.cmap.symbols.insert((id, tier), symb);
				Success(symb)
			}
		}
	}

	fn no_body() -> lir::SymbolKind {
		lir::SymbolKind::Function {
			entry: lir::BlokId::from_any(lir::AnyId::new(0, lir::id::NodeKind::Blok)),
			blocks: lir::BlokRng::empty(),
		}
	}

	fn body(ctx: &mut Ctx, sum: &mut Summary, id: mir::SymId, symb: lir::SymbId) -> Status<()> {
		let mir = ctx.mir;
		let mir::SymbolKind::Fun(fun) = &mir.symbol(id).kind else {
			unreachable!()
		};
		let body = &mir.bodies[fun.body.unwrap()];
		if Self::has_tiers(ctx, fun) {
			return Self::tiers(ctx, sum, id, fun, body, symb);
		}

		let ety = ctx.cre.get(symb).ety;
		let lir::TypeKind::Fun { ret, .. } = ctx.cre.get(ety).kind else {
			unreachable!()
		};
		let (entry, blocks) = BodyLow::low(ctx, sum, body, ret)?;
		ctx.cre.get_mut(symb).kind = lir::SymbolKind::Function { entry, blocks };
		if let Some(tier) = ctx.simd_tier {
			ctx.cre.set_simd_tier(symb, tier);
		}
		if let Some(shader) = &fun.shader {
			let entry = lir::EntryPoint {
				fun: symb,
				stage: shader.stage,
				inputs: Self::io_values(ctx, sum, &shader.inputs)?,
				outputs: Self::io_values(ctx, sum, &shader.outputs)?,
				workgroup: shader.workgroup,
			};
			ctx.cre.push_entry(entry);
		}
		if fun.main
			&& !(ctx.dialect)
				.intersects(DialectOption::DENY_STACK | DialectOption::SPECIFIED_ADDRESS_SPACES)
		{
			Self::start(ctx, sum, symb, ety)?;
		}
		Success(())
	}

	/// Makes the function once for each tier of SIMD; `symb` picks one of them as it runs.
	fn tiers(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: mir::SymId,
		fun: &mir::Fun,
		body: &mir::Body,
		symb: lir::SymbId,
	) -> Status<()> {
		let mut clones = vec![];
		for tier in [
			lir::SimdTier::Sse2,
			lir::SimdTier::Avx2,
			lir::SimdTier::Avx512,
		] {
			ctx.set_tier(Some(tier));
			let ety = TypeLow::sign(ctx, sum, fun.sig)?;
			let lir::TypeKind::Fun { ret, .. } = ctx.cre.get(ety).kind else {
				unreachable!()
			};
			let name = format!("{}__{}", ctx.mir.symbol(id).name, tier_suffix(tier));
			let clone = lir::Symbol {
				name: ctx.cre.sym(&name),
				stat: lir::SymbolStat::Private,
				ety,
				shader: None,
				kind: Self::no_body(),
			}
			.push(ctx.cre);
			Self::aliases(ctx, fun, clone);
			let (entry, blocks) = BodyLow::low(ctx, sum, body, ret)?;
			ctx.cre.get_mut(clone).kind = lir::SymbolKind::Function { entry, blocks };
			ctx.cre.set_simd_tier(clone, tier);
			clones.push(clone);
		}
		(ctx.cre).set_simd_dispatch(symb, (clones[0], clones[1], clones[2]));
		Success(())
	}

	/// The function `qw_entry` that the runtime starts. It calls `main`, whose type is `ety`, and
	/// gives the exit code: what `main` gives if that is a number, else 0.
	fn start(ctx: &mut Ctx, sum: &mut Summary, main: lir::SymbId, ety: lir::TypeId) -> Status<()> {
		let lir::TypeKind::Fun { args, ret } = ctx.cre.get(ety).kind else {
			unreachable!()
		};
		let gives_code = matches!(ctx.cre.get(ret).kind, lir::TypeKind::Int { .. });

		let mut fbld = FunBuilder::new(ctx);
		let code = fbld.emit(lir::Expr::Call {
			callee: Value::GlobalRef(main),
			args: lir::ValueRng::empty(),
		});
		let code = match code {
			Some(code) if gives_code => code.into(),
			_ => lir::Const::int(32, 0).into(),
		};
		fbld.terminate(RawTerminator::Return(Some(code)));
		let (entry, blocks) = fbld.finish(ctx.cre);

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

	fn io_values(
		ctx: &mut Ctx,
		sum: &mut Summary,
		vals: &[lir::IoValue<mir::TypeId>],
	) -> Status<Vec<lir::IoValue<lir::TypeId>>> {
		let mut all = vec![];
		for it in vals {
			all.push(lir::IoValue {
				slot: it.slot,
				ty: TypeLow::of(ctx, sum, it.ty)?,
				kind: it.kind,
				interp: it.interp,
				invariant: it.invariant,
			});
		}
		Success(all)
	}

	/// Notes what the reference types of the parameters promise.
	fn aliases(ctx: &mut Ctx, fun: &mir::Fun, symb: lir::SymbId) {
		if fun.c || fun.shader.is_some() {
			return;
		}
		let types = &ctx.mir.types;
		let mir::TypeKind::Fun { args, .. } = types.kind(fun.sig) else {
			unreachable!()
		};
		let lir::TypeKind::Fun { args: tys, .. } = ctx.cre.get(ctx.cre.get(symb).ety).kind else {
			unreachable!()
		};
		let aliases: Vec<_> = (args.iter())
			.zip(ctx.cre.extra_get(tys))
			.map(|(&arg, ty)| {
				if !matches!(ctx.cre.get(ty).kind, lir::TypeKind::Ptr { .. }) {
					return lir::ParamAlias::None;
				}
				match *types.kind(arg) {
					// Views of disjoint fields share the address of the struct.
					mir::TypeKind::Ref { view, poly, .. } if view.is_partial() || poly => {
						lir::ParamAlias::None
					}
					mir::TypeKind::Ref { uniq: true, .. } => lir::ParamAlias::NoAlias,
					mir::TypeKind::Ref { to, .. } if !types.has_unsafe_cell(to) => lir::ParamAlias::ReadOnly,
					_ => lir::ParamAlias::None,
				}
			})
			.collect();
		if aliases.iter().any(|it| *it != lir::ParamAlias::None) {
			ctx.cre.set_param_alias(symb, aliases);
		}
	}

	/// The value of a string literal.
	pub fn str(ctx: &mut Ctx, sum: &mut Summary, sid: Sid) -> Status<Value> {
		let len = ctx.sin.str(sid).len();
		let symb = match ctx.cmap.strs.get(&sid) {
			Some(&symb) => symb,
			None => {
				// The data ends with a NUL that the length does not count, for C functions.
				let kind = lir::TypeKind::Array(ctx.tin.ty_u8(), len as u64 + 1);
				let ety = ctx.tin.ty_of(ctx.cre, sum, kind)?;
				let symb = lir::Symbol {
					name: ctx.cre.sym(&format!("qw_str_{}", sid.as_u32())),
					kind: lir::SymbolKind::Variable {
						value: Some(lir::Const::Str(sid).into()),
						ism: false,
						space: 0,
					},
					stat: lir::SymbolStat::Private,
					ety,
					shader: None,
				}
				.push(ctx.cre);
				ctx.cmap.strs.insert(sid, symb);
				symb
			}
		};
		let kind = ctx.tin.ty_fatptrint(ctx.cre, sum, 0)?;
		let len = lir::Const::int(ctx.tin.layinfo.nint.unwrap(), len as u128);
		let parts = [Value::GlobalRef(symb), len.into()];
		let ids = parts.map(|it| it.push(ctx.cre) as lir::ValueId);
		let rng = ctx.cre.extra(&ids);
		Success(lir::Const::Struct { kind, rng }.into())
	}
}

fn tier_suffix(tier: lir::SimdTier) -> &'static str {
	match tier {
		lir::SimdTier::Sse2 => "sse2",
		lir::SimdTier::Avx2 => "avx2",
		lir::SimdTier::Avx512 => "avx512",
	}
}
