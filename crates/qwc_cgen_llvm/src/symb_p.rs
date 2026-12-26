// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use inkwell::{
	DLLStorageClass, GlobalVisibility,
	attributes::{Attribute, AttributeLoc},
	module::{Linkage, Module},
};
use qwc_lir::{AnyId, ParamAlias, SymbId, Symbol, SymbolKind, SymbolStat, Type, Value, id::NodeKind};

use crate::{BlokLow, CtxI, CtxM, TypeLow, cgen::SymbolVal, ValueLow};


pub struct SymbLow;

impl SymbLow {
	pub fn mark_dll_exports(mol: &Module<'_>, cre: &qwc_lir::Krate) {
		for idx in 0..cre.symbols_len() {
			let it = cre.get(SymbId::from_any(AnyId::new(idx as u32, NodeKind::Symb)));
			if !matches!(it.stat, SymbolStat::Export) {
				continue;
			}
			let name = cre.sym_str(it.name);
			let gv = match it.kind {
				SymbolKind::Function { .. } => mol.get_function(name).map(|f| f.as_global_value()),
				_ => mol.get_global(name),
			};
			if let Some(gv) = gv.filter(|gv| !gv.is_declaration()) {
				gv.set_dll_storage_class(DLLStorageClass::Export);
			}
		}
	}

	pub fn declare_symbols<'ctx>(uctx: &mut CtxM<'ctx>, ictx: &CtxI<'ctx, '_>) {
		let is_import =
			|id: &SymbId| matches!(ictx.cre.get(*id).stat, SymbolStat::Import | SymbolStat::Copy);
		let ids = (0..ictx.cre.symbols_len())
			.map(|idx| SymbId::from_any(AnyId::new(idx as u32, NodeKind::Symb)));
		let (imports, own): (Vec<_>, Vec<_>) = ids.partition(is_import);

		for symb_id in own.into_iter().chain(imports) {
			let it = ictx.cre.get(symb_id);
			let name = ictx.cre.sym_str(it.name);

			match it.kind {
				SymbolKind::Variable { ism, .. } => {
					let ty = match TypeLow::is_bools(ictx, it.ety) {
						true => TypeLow::low_part(ictx, it.ety),
						false => TypeLow::low_basic_cached(uctx, ictx, it.ety),
					};
					let gv = ictx.mol.add_global(ty, None, name);
					if !matches!(it.stat, SymbolStat::Import) {
						gv.set_initializer(&ty.const_zero());
					}
					gv.set_constant(!ism);

					match it.stat {
						SymbolStat::Private => {
							gv.set_linkage(Linkage::Private);
						}
						SymbolStat::Internal => {
							gv.set_linkage(Linkage::External);
							gv.set_visibility(GlobalVisibility::Hidden);
						}
						SymbolStat::Export => {
							gv.set_linkage(Linkage::External);
							gv.set_visibility(GlobalVisibility::Default);
						}
						SymbolStat::Shared => {
							gv.set_linkage(Linkage::WeakODR);
							gv.set_visibility(GlobalVisibility::Default);
						}
						SymbolStat::Import => {
							gv.set_linkage(Linkage::External);
						}
						SymbolStat::Copy => {
							gv.set_linkage(Linkage::AvailableExternally);
						}
					}

					uctx.symbols.insert(symb_id, SymbolVal::Global(gv));
				}

				SymbolKind::Function { .. } => {
					let fn_any_ty = TypeLow::low(ictx, ictx.cre.get(it.ety));
					let fn_ty = fn_any_ty.into_function_type();
					// Several modules may declare the same `![C]` function.
					if is_import(&symb_id)
						&& let Some(fv) = ictx.mol.get_function(name)
						&& fv.get_type() == fn_ty
					{
						uctx.symbols.insert(symb_id, SymbolVal::Function(fv));
						continue;
					}
					let fv = ictx.mol.add_function(name, fn_ty, None);
					fv.set_call_conventions(0);

					if let Some(aliases) = ictx.cre.param_alias(symb_id) {
						let noalias_id = Attribute::get_named_enum_kind_id("noalias");
						let readonly_id = Attribute::get_named_enum_kind_id("readonly");
						for (pi, &alias) in aliases.iter().enumerate() {
							let loc = AttributeLoc::Param(pi as u32);
							match alias {
								ParamAlias::NoAlias => {
									fv.add_attribute(loc, ictx.ctx.create_enum_attribute(noalias_id, 0));
								}
								ParamAlias::ReadOnly => {
									fv.add_attribute(loc, ictx.ctx.create_enum_attribute(readonly_id, 0));
								}
								ParamAlias::None => {}
							}
						}
					}

					if let Some(tier) = ictx.cre.simd_tier(symb_id) {
						let triple = ictx.mol.get_triple();
						let triple_str = triple.as_str().to_str().unwrap_or("");
						if triple_str.starts_with("x86_64") {
							let feats = match tier {
								qwc_lir::SimdTier::Sse2 => "+sse2",
								qwc_lir::SimdTier::Avx2 => "+avx2,+fma",
								qwc_lir::SimdTier::Avx512 => "+avx512f,+avx512bw,+avx512vl,+avx512dq",
							};
							let attr = ictx.ctx.create_string_attribute("target-features", feats);
							fv.add_attribute(AttributeLoc::Function, attr);
						}
					}

					match it.stat {
						SymbolStat::Private => {
							fv.set_linkage(Linkage::Private);
						}
						SymbolStat::Internal => {
							fv.set_linkage(Linkage::External);
							fv.as_global_value()
								.set_visibility(GlobalVisibility::Hidden);
						}
						SymbolStat::Export => {
							fv.set_linkage(Linkage::External);
							fv.as_global_value()
								.set_visibility(GlobalVisibility::Default);
						}
						SymbolStat::Shared => {
							fv.set_linkage(Linkage::WeakODR);
							fv.as_global_value()
								.set_visibility(GlobalVisibility::Default);
						}
						SymbolStat::Import => {
							fv.set_linkage(Linkage::External);
						}
						SymbolStat::Copy => {
							fv.set_linkage(Linkage::AvailableExternally);
						}
					}

					uctx.symbols.insert(symb_id, SymbolVal::Function(fv));
				}

				SymbolKind::Dropped => {}

				SymbolKind::Vmt { .. } => {
					let ty = TypeLow::low_basic_cached(uctx, ictx, it.ety);
					let gv = ictx.mol.add_global(ty, None, name);
					gv.set_constant(true);
					gv.set_linkage(Linkage::Private);

					uctx.symbols.insert(symb_id, SymbolVal::Global(gv));
				}
			}
		}
	}


	pub fn define_symbols<'ctx>(uctx: &mut CtxM<'ctx>, ictx: &CtxI<'ctx, '_>) {
		for idx in 0..ictx.cre.symbols_len() {
			let symb_id = SymbId::from_any(AnyId::new(idx as u32, NodeKind::Symb));
			let it: &Symbol = ictx.cre.get(symb_id);

			match it.kind {
				SymbolKind::Variable { value, .. } => {
					if it.stat != SymbolStat::Import
						&& let Some(SymbolVal::Global(gv)) = uctx.symbols.get(&symb_id).copied()
					{
						gv.set_initializer(&match value {
							Some(Value::Const(cons)) => match TypeLow::is_bools(ictx, it.ety) {
								true => ValueLow::low_const_in_memory(uctx, ictx, &cons),
								false => ValueLow::low_const(uctx, ictx, &cons),
							},
							Some(Value::GlobalRef(symb)) => ValueLow::low_global_ref(uctx, symb),
							None => continue,
							_ => unreachable!(),
						});
					}
				}

				SymbolKind::Function { entry, blocks } => {
					if it.stat != SymbolStat::Import
						&& let Some(SymbolVal::Function(fv)) = uctx.symbols.get(&symb_id).copied()
						// A copy can share its name with a function that is here already.
						&& (it.stat != SymbolStat::Copy
							|| fv.get_linkage() == Linkage::AvailableExternally
								&& fv.count_basic_blocks() == 0)
					{
						if let Some((sse2, avx2, avx512)) = ictx.cre.simd_dispatch(symb_id) {
							let Some(SymbolVal::Function(f_sse2)) = uctx.symbols.get(&sse2).copied() else {
								unreachable!()
							};
							let Some(SymbolVal::Function(f_avx2)) = uctx.symbols.get(&avx2).copied() else {
								unreachable!()
							};
							let Some(SymbolVal::Function(f_avx512)) = uctx.symbols.get(&avx512).copied() else {
								unreachable!()
							};
							Self::emit_simd_dispatcher(ictx, fv, f_sse2, f_avx2, f_avx512);
						} else {
							let ty: &Type = ictx.cre.get(it.ety);
							BlokLow::low_fn(uctx, ictx, fv, ty, entry, blocks);
						}
					}
				}

				SymbolKind::Dropped => {}

				SymbolKind::Vmt { size, align, table } => {
					if it.stat != SymbolStat::Import
						&& let Some(SymbolVal::Global(gv)) = uctx.symbols.get(&symb_id).copied()
					{
						let struct_ty = gv.get_value_type().into_struct_type();
						let arch_int_ty = struct_ty
							.get_field_type_at_index(0)
							.unwrap()
							.into_int_type();
						let ptr_ty = struct_ty
							.get_field_type_at_index(2)
							.unwrap()
							.into_pointer_type();

						let mut field_vals: Vec<inkwell::values::BasicValueEnum> = vec![
							arch_int_ty.const_int(size, false).into(),
							arch_int_ty.const_int(align, false).into(),
							ptr_ty.const_null().into(),
						];

						for method_symb_id in ictx.cre.extra_get(table) {
							if let Some(SymbolVal::Function(fv)) = uctx.symbols.get(&method_symb_id).copied() {
								field_vals.push(fv.as_global_value().as_pointer_value().into());
							}
						}

						let struct_val = ictx.ctx.const_struct(&field_vals, false);
						gv.set_initializer(&struct_val);
					}
				}
			}
		}
	}

	fn emit_simd_dispatcher<'ctx>(
		ictx: &CtxI<'ctx, '_>,
		fv: inkwell::values::FunctionValue<'ctx>,
		f_sse2: inkwell::values::FunctionValue<'ctx>,
		f_avx2: inkwell::values::FunctionValue<'ctx>,
		f_avx512: inkwell::values::FunctionValue<'ctx>,
	) {
		use inkwell::values::BasicMetadataValueEnum;

		let bld = &ictx.builder;
		let ctx = ictx.ctx;
		let entry_bb = ctx.append_basic_block(fv, "entry");
		let params: Vec<BasicMetadataValueEnum<'ctx>> = fv.get_param_iter().map(Into::into).collect();

		let emit_tail_call = |target: inkwell::values::FunctionValue<'ctx>| {
			let call = bld.build_call(target, &params, "").unwrap();
			match call.try_as_basic_value() {
				inkwell::values::ValueKind::Basic(v) => {
					bld.build_return(Some(&v)).unwrap();
				}
				inkwell::values::ValueKind::Instruction(_) => {
					bld.build_return(None).unwrap();
				}
			}
		};

		let triple = ictx.mol.get_triple();
		let triple_str = triple.as_str().to_str().unwrap_or("");
		if !triple_str.starts_with("x86_64") {
			bld.position_at_end(entry_bb);
			emit_tail_call(f_sse2);
			return;
		}

		let check_xgetbv_bb = ctx.append_basic_block(fv, "check_xgetbv");
		let check_avx2_bb = ctx.append_basic_block(fv, "check_avx2");
		let call_avx512_bb = ctx.append_basic_block(fv, "call_avx512");
		let call_avx2_bb = ctx.append_basic_block(fv, "call_avx2");
		let call_sse2_bb = ctx.append_basic_block(fv, "call_sse2");

		let i32_ty = ctx.i32_type();
		let cpuid_ret_ty = ctx.struct_type(&[i32_ty.into(); 4], false);
		let cpuid_fn_ty = cpuid_ret_ty.fn_type(&[i32_ty.into(), i32_ty.into()], false);
		let cpuid_asm = ctx.create_inline_asm(
			cpuid_fn_ty,
			"cpuid".to_string(),
			"={eax},={ebx},={ecx},={edx},{eax},{ecx},~{dirflag},~{fpsr},~{flags}".to_string(),
			false,
			false,
			None,
			false,
		);

		let xgetbv_ret_ty = ctx.struct_type(&[i32_ty.into(), i32_ty.into()], false);
		let xgetbv_fn_ty = xgetbv_ret_ty.fn_type(&[i32_ty.into()], false);
		let xgetbv_asm = ctx.create_inline_asm(
			xgetbv_fn_ty,
			"xgetbv".to_string(),
			"={eax},={edx},{ecx},~{dirflag},~{fpsr},~{flags}".to_string(),
			false,
			false,
			None,
			false,
		);

		// 1. CPUID leaf 1: check OSXSAVE (bit 27) & AVX (bit 28) & FMA (bit 12) in ECX
		bld.position_at_end(entry_bb);
		let leaf1 = bld
			.build_indirect_call(
				cpuid_fn_ty,
				cpuid_asm,
				&[
					i32_ty.const_int(1, false).into(),
					i32_ty.const_zero().into(),
				],
				"leaf1",
			)
			.unwrap()
			.try_as_basic_value()
			.basic()
			.unwrap()
			.into_struct_value();
		let ecx1 = bld
			.build_extract_value(leaf1, 2, "ecx1")
			.unwrap()
			.into_int_value();
		let need_l1 = i32_ty.const_int((1 << 27) | (1 << 28) | (1 << 12), false);
		let masked_l1 = bld.build_and(ecx1, need_l1, "").unwrap();
		let has_osxsave_avx_fma = bld
			.build_int_compare(inkwell::IntPredicate::EQ, masked_l1, need_l1, "")
			.unwrap();
		bld
			.build_conditional_branch(has_osxsave_avx_fma, check_xgetbv_bb, call_sse2_bb)
			.unwrap();

		// 2. XGETBV(0) + CPUID leaf 7, subleaf 0
		bld.position_at_end(check_xgetbv_bb);
		let xcr = bld
			.build_indirect_call(
				xgetbv_fn_ty,
				xgetbv_asm,
				&[i32_ty.const_zero().into()],
				"xcr0",
			)
			.unwrap()
			.try_as_basic_value()
			.basic()
			.unwrap()
			.into_struct_value();
		let xcr0 = bld
			.build_extract_value(xcr, 0, "xcr0_lo")
			.unwrap()
			.into_int_value();

		let leaf7 = bld
			.build_indirect_call(
				cpuid_fn_ty,
				cpuid_asm,
				&[
					i32_ty.const_int(7, false).into(),
					i32_ty.const_zero().into(),
				],
				"leaf7",
			)
			.unwrap()
			.try_as_basic_value()
			.basic()
			.unwrap()
			.into_struct_value();
		let ebx7 = bld
			.build_extract_value(leaf7, 1, "ebx7")
			.unwrap()
			.into_int_value();

		// AVX-512: XCR0 & 0xe6 == 0xe6 && EBX7 has F(16), DQ(17), BW(30), VL(31)
		let zmm_mask = i32_ty.const_int(0xe6, false);
		let zmm_ok = bld
			.build_int_compare(
				inkwell::IntPredicate::EQ,
				bld.build_and(xcr0, zmm_mask, "").unwrap(),
				zmm_mask,
				"",
			)
			.unwrap();
		let avx512_bits = i32_ty.const_int((1 << 16) | (1 << 17) | (1 << 30) | (1 << 31), false);
		let avx512_hw = bld
			.build_int_compare(
				inkwell::IntPredicate::EQ,
				bld.build_and(ebx7, avx512_bits, "").unwrap(),
				avx512_bits,
				"",
			)
			.unwrap();
		let has_avx512 = bld.build_and(zmm_ok, avx512_hw, "").unwrap();
		bld
			.build_conditional_branch(has_avx512, call_avx512_bb, check_avx2_bb)
			.unwrap();

		// AVX2: XCR0 & 0x6 == 0x6 && EBX7 bit 5
		bld.position_at_end(check_avx2_bb);
		let ymm_mask = i32_ty.const_int(0x6, false);
		let ymm_ok = bld
			.build_int_compare(
				inkwell::IntPredicate::EQ,
				bld.build_and(xcr0, ymm_mask, "").unwrap(),
				ymm_mask,
				"",
			)
			.unwrap();
		let avx2_bit = i32_ty.const_int(1 << 5, false);
		let avx2_hw = bld
			.build_int_compare(
				inkwell::IntPredicate::EQ,
				bld.build_and(ebx7, avx2_bit, "").unwrap(),
				avx2_bit,
				"",
			)
			.unwrap();
		let has_avx2 = bld.build_and(ymm_ok, avx2_hw, "").unwrap();
		bld
			.build_conditional_branch(has_avx2, call_avx2_bb, call_sse2_bb)
			.unwrap();

		// Tail calls
		bld.position_at_end(call_avx512_bb);
		emit_tail_call(f_avx512);

		bld.position_at_end(call_avx2_bb);
		emit_tail_call(f_avx2);

		bld.position_at_end(call_sse2_bb);
		emit_tail_call(f_sse2);
	}
}
