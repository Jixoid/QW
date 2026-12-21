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
		for idx in 0..ictx.cre.symbols_len() {
			let symb_id = SymbId::from_any(AnyId::new(idx as u32, NodeKind::Symb));
			let it = ictx.cre.get(symb_id);
			let name = ictx.cre.sym_str(it.name);

			match it.kind {
				SymbolKind::Variable { ism, .. } => {
					let ty = TypeLow::low_basic_cached(uctx, ictx, it.ety);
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
						SymbolStat::Import => {
							gv.set_linkage(Linkage::External);
						}
					}

					uctx.symbols.insert(symb_id, SymbolVal::Global(gv));
				}

				SymbolKind::Function { .. } => {
					let fn_any_ty = TypeLow::low(ictx, ictx.cre.get(it.ety));
					let fn_ty = fn_any_ty.into_function_type();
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
						SymbolStat::Import => {
							fv.set_linkage(Linkage::External);
						}
					}

					uctx.symbols.insert(symb_id, SymbolVal::Function(fv));
				}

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
							Some(Value::Const(cons)) => ValueLow::low_const(ictx, &cons),
							Some(Value::GlobalRef(symb)) => ValueLow::low_global_ref(uctx, symb),
							None => continue,
							_ => unreachable!(),
						});
					}
				}

				SymbolKind::Function { entry, blocks } => {
					if it.stat != SymbolStat::Import
						&& let Some(SymbolVal::Function(fv)) = uctx.symbols.get(&symb_id).copied()
					{
						let ty: &Type = ictx.cre.get(it.ety);
						BlokLow::low_fn(uctx, ictx, fv, ty, entry, blocks);
					}
				}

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
}
