// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::{collections::hash_map::Entry, fmt::Write};
use qwc_lir::{
	self as lir, ExplicitLayout, FloatKind, LayoutRule, MathOp, StructRule, SymbId, TypeId, TypeKind,
	Value,
};
use rustc_apfloat::Float;
use qwc_target::GpuAddrSpace;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
	bda::{BdaHelpers, BufKind},
	entry::descriptor_array,
	types::HlslTypes,
};


#[derive(Clone, Debug)]
pub enum HlslPtr {
	/// Function-local, workgroup, or private lvalue (e.g. `v0`, `v0.f1`, `v0.d[i]`).
	Local { expr: String, pointee: TypeId },
	/// 64-bit packed `(descriptor_index << 32) | byte_offset` pointer.
	Bda {
		addr_expr: String,
		pointee: TypeId,
		rule: LayoutRule,
		row_major: bool,
	},
	/// Push constant byte offset.
	PushConst {
		off_expr: String,
		pointee: TypeId,
		rule: LayoutRule,
		row_major: bool,
	},
	/// Explicit resource buffer (`register(t/u)`).
	ResourceBuf {
		var_name: String,
		writable: bool,
		off_expr: String,
		pointee: TypeId,
		rule: LayoutRule,
		row_major: bool,
	},
	/// Bindless descriptor array (`&[Texture2D]`, `&[Sampler]`, `&[RWTexture2D<F>]` and the like).
	DescriptorArray {
		kind: DescriptorKind,
		elem_ty: TypeId,
		index_expr: Option<String>,
	},
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DescriptorKind {
	Texture2D,
	Texture3D,
	TextureCube,
	Sampler,
	RWTexture2D,
	RWTexture3D,
}


pub struct ModCtx<'a> {
	pub cre: &'a lir::Krate,
	pub nonuniform: lir::NonUniform,
	pub types: HlslTypes,
	pub bda: BdaHelpers,
	pub globals: FxHashMap<SymbId, (String, TypeId, u16)>,
	pub fn_names: FxHashMap<SymbId, String>,
	pub uses_push_const: bool,
	pub push_const_size: u64,
	pub resource_decls: String,
	/// The names of the constants in braces, by type and value.
	pub consts: FxHashMap<(String, String), String>,
	pub helper_protos: String,
	pub helper_decls: String,
	pub entry_decls: String,
	/// Set when the module reads an SM 6.8-only system value (`SV_Start*Location`).
	pub needs_sm_6_8: bool,
}

impl<'a> ModCtx<'a> {
	pub fn new(cre: &'a lir::Krate) -> Self {
		Self {
			cre,
			nonuniform: lir::NonUniform::find(cre),
			types: HlslTypes::new(),
			bda: BdaHelpers::new(),
			globals: FxHashMap::default(),
			fn_names: FxHashMap::default(),
			uses_push_const: false,
			push_const_size: 0,
			resource_decls: String::new(),
			consts: FxHashMap::default(),
			helper_protos: String::new(),
			helper_decls: String::new(),
			entry_decls: String::new(),
			needs_sm_6_8: false,
		}
	}

	/// A constant where any expression may stand; HLSL has braces only in initializers.
	fn const_expr(&mut self, c: lir::Const) -> Result<String, String> {
		let init = emit_const(self, c)?;
		if !init.starts_with('{') {
			return Ok(init);
		}
		let ty = match c {
			lir::Const::Array { kind, rng } => {
				self.types.array_name(self.cre, kind, rng.count() as u64)?
			}
			lir::Const::Struct { kind, .. } => self.types.ty_name(self.cre, kind)?,
			_ => unreachable!(),
		};
		let next = format!("_c{}", self.consts.len());
		Ok(match self.consts.entry((ty, init)) {
			Entry::Occupied(at) => at.get().clone(),
			Entry::Vacant(at) => {
				let (ty, init) = at.key();
				let _ = writeln!(self.resource_decls, "static const {ty} {next} = {init};");
				at.insert(next).clone()
			}
		})
	}
}


pub struct FunCtx {
	pub sym: SymbId,
	pub ssa: FxHashMap<u32, String>,
	pub ssa_ty: FxHashMap<u32, TypeId>,
	pub ptrs: FxHashMap<u32, HlslPtr>,
	pub params: Vec<(String, TypeId)>,
	pub param_ptrs: FxHashMap<u32, HlslPtr>,
	pub builtins: FxHashMap<lir::Builtin, String>,
	pub is_entry: bool,
	pub entry_outputs: Vec<lir::IoValue<lir::TypeId>>,
	pub next_tmp: u32,
	pub locals_decl: String,
	/// Values read outside the braces they are made in, which are declared with the locals.
	far: FxHashSet<u32>,
}

impl FunCtx {
	pub fn new(cre: &lir::Krate, sym: SymbId, is_entry: bool) -> Self {
		Self {
			sym,
			far: far_values(cre, sym),
			ssa: FxHashMap::default(),
			ssa_ty: FxHashMap::default(),
			ptrs: FxHashMap::default(),
			params: Vec::new(),
			param_ptrs: FxHashMap::default(),
			builtins: FxHashMap::default(),
			is_entry,
			entry_outputs: Vec::new(),
			next_tmp: 0,
			locals_decl: String::new(),
		}
	}

	pub fn fresh(&mut self, prefix: &str) -> String {
		let id = self.next_tmp;
		self.next_tmp += 1;
		format!("_{prefix}{id}")
	}

	/// Names the value `dest`, of the type `ty_name`; `zero` is that type if it has a zero.
	#[allow(clippy::too_many_arguments)]
	fn declare(
		&mut self,
		m: &mut ModCtx,
		dest: lir::SSA,
		ty_name: &str,
		zero: Option<TypeId>,
		expr: String,
		out: &mut String,
		indent: &str,
	) -> Result<String, String> {
		let var = format!("_s{}", dest.get());
		if !self.far.contains(&dest.get()) {
			let _ = writeln!(out, "{indent}{ty_name} {var} = {expr};");
			return Ok(var);
		}
		let zero = match zero.map(|ty| (ty, m.cre.get(ty).kind)) {
			None | Some((_, TypeKind::Image(..) | TypeKind::Sampler)) => String::new(),
			Some((ty, _)) => format!(" = {}", m.types.zero_expr(m.cre, ty)?),
		};
		let _ = writeln!(self.locals_decl, "\t{ty_name} {var}{zero};");
		// HLSL has braces only in initializers.
		if expr.starts_with('{') {
			let parts = self.fresh("parts");
			let _ = writeln!(out, "{indent}{ty_name} {parts} = {expr};");
			let _ = writeln!(out, "{indent}{var} = {parts};");
		} else {
			let _ = writeln!(out, "{indent}{var} = {expr};");
		}
		Ok(var)
	}

	pub fn value_expr(&mut self, m: &mut ModCtx, v: Value) -> Result<String, String> {
		match v {
			Value::SSA(ssa) => self
				.ssa
				.get(&ssa.get())
				.cloned()
				.ok_or_else(|| format!("HLSL: undefined SSA %{}", ssa.get())),
			Value::Param(i) => self
				.params
				.get(i as usize)
				.map(|(n, _)| n.clone())
				.ok_or_else(|| format!("HLSL: undefined param {i}")),
			Value::GlobalRef(sym) => m
				.globals
				.get(&sym)
				.map(|(n, ..)| n.clone())
				.ok_or_else(|| format!("HLSL: undefined global {sym:?}")),
			Value::Const(c) => m.const_expr(c),
		}
	}

	pub fn value_ty(&self, m: &ModCtx, v: Value) -> Option<TypeId> {
		match v {
			Value::SSA(ssa) => self.ssa_ty.get(&ssa.get()).copied(),
			Value::Param(i) => self.params.get(i as usize).map(|(_, ty)| *ty),
			Value::GlobalRef(sym) => m.globals.get(&sym).map(|(_, ty, _)| *ty),
			Value::Const(_) => None,
		}
	}

	pub fn ptr_of(&mut self, m: &mut ModCtx, v: Value) -> Result<HlslPtr, String> {
		match v {
			Value::SSA(ssa) => {
				if let Some(p) = self.ptrs.get(&ssa.get()) {
					return Ok(p.clone());
				}
				if let Some(&ty) = self.ssa_ty.get(&ssa.get())
					&& let TypeKind::Ptr {
						space,
						pointee: Some(pointee),
					} = m.cre.get(ty).kind
					&& space == GpuAddrSpace::PhysicalStorageBuffer.as_u16()
				{
					let expr = self.ssa[&ssa.get()].clone();
					let rule = struct_rule(m.cre, pointee);
					return Ok(HlslPtr::Bda {
						addr_expr: expr,
						pointee,
						rule: rule.rule,
						row_major: rule.row_major,
					});
				}
				Err(format!("HLSL: SSA %{} is not a pointer", ssa.get()))
			}
			Value::Param(i) => {
				if let Some(p) = self.param_ptrs.get(&i) {
					return Ok(p.clone());
				}
				if let Some((name, ty)) = self.params.get(i as usize)
					&& let TypeKind::Ptr {
						space,
						pointee: Some(pointee),
					} = m.cre.get(*ty).kind
					&& space == GpuAddrSpace::PhysicalStorageBuffer.as_u16()
				{
					let rule = struct_rule(m.cre, pointee);
					return Ok(HlslPtr::Bda {
						addr_expr: name.clone(),
						pointee,
						rule: rule.rule,
						row_major: rule.row_major,
					});
				}
				Err(format!("HLSL: param {i} is not a pointer"))
			}
			Value::GlobalRef(sym) => {
				let (name, ty, space) = m
					.globals
					.get(&sym)
					.cloned()
					.ok_or_else(|| format!("HLSL: undefined global {sym:?}"))?;
				let pointee = match m.cre.get(ty).kind {
					TypeKind::Ptr {
						pointee: Some(p), ..
					} => p,
					_ => ty,
				};
				if space == GpuAddrSpace::PhysicalStorageBuffer.as_u16() {
					let rule = struct_rule(m.cre, pointee);
					Ok(HlslPtr::Bda {
						addr_expr: name,
						pointee,
						rule: rule.rule,
						row_major: rule.row_major,
					})
				} else {
					Ok(HlslPtr::Local {
						expr: name,
						pointee,
					})
				}
			}
			Value::Const(c) => Err(format!("HLSL: constant {c:?} cannot be dereferenced")),
		}
	}
}


pub fn struct_rule(cre: &lir::Krate, ty: TypeId) -> StructRule {
	match cre.get(ty).kind {
		TypeKind::Struct(_, rule) => StructRule {
			rule: if rule.rule == LayoutRule::Natural {
				LayoutRule::Scalar
			} else {
				rule.rule
			},
			row_major: rule.row_major,
		},
		_ => StructRule {
			rule: LayoutRule::Scalar,
			row_major: false,
		},
	}
}


pub fn emit_const(m: &mut ModCtx, c: lir::Const) -> Result<String, String> {
	use lir::Const as C;
	Ok(match c {
		C::Unit => "0u".to_string(),
		C::Bool(b) => if b { "true" } else { "false" }.to_string(),
		C::Int { bits: 8, val } => format!("int({})", val as i8),
		C::Int { bits: 16, val } => format!("int({})", val as i16),
		C::Int { bits: 32, val } => format!("int({})", val as i32),
		C::Int { bits: 64, val } => format!("int64_t({})", val as i64),
		C::Int { bits, .. } => return Err(format!("HLSL: {bits}-bit integer is not supported")),
		C::F16(v) => format!("min16float({v})"),
		C::F32(v) => {
			let f = f32::from_bits(v.to_bits() as u32);
			if f.is_nan() {
				"asfloat(0x7FC00000u)".to_string()
			} else if f == f32::INFINITY {
				"asfloat(0x7F800000u)".to_string()
			} else if f == f32::NEG_INFINITY {
				"asfloat(0xFF800000u)".to_string()
			} else {
				let mut s = format!("{f}");
				if !s.contains('.') && !s.contains('e') && !s.contains('E') {
					s.push_str(".0");
				}
				s
			}
		}
		C::F64(v) => {
			let f = f64::from_bits(v.to_bits() as u64);
			let mut s = format!("{f}");
			if !s.contains('.') && !s.contains('e') && !s.contains('E') {
				s.push_str(".0");
			}
			format!("double({s})")
		}
		C::F128(_) => return Err("HLSL: 128-bit float is not supported".to_string()),
		C::Zero(kind) => format!("({})0", m.types.ty_name(m.cre, kind)?),
		C::Array { kind: _, rng } => {
			let mut elems = Vec::new();
			for id in m.cre.extra_get(rng) {
				let val = *m.cre.get(id);
				let lir::Value::Const(c) = val else {
					return Err("HLSL: array constant with non-constant element".to_string());
				};
				elems.push(emit_const(m, c)?);
			}
			format!("{{ {{ {} }} }}", elems.join(", "))
		}
		C::Struct { kind, rng } => {
			let ty = m.types.ty_name(m.cre, kind)?;
			let mut elems = Vec::new();
			for id in m.cre.extra_get(rng) {
				let val = *m.cre.get(id);
				let lir::Value::Const(c) = val else {
					return Err("HLSL: struct constant with non-constant element".to_string());
				};
				if !matches!(c, C::Unit) {
					elems.push(emit_const(m, c)?);
				}
			}
			if elems.is_empty() {
				format!("({ty})0")
			} else if matches!(m.cre.get(kind).kind, TypeKind::Vector(..)) {
				format!("{ty}({})", elems.join(", "))
			} else {
				format!("{{ {} }}", elems.join(", "))
			}
		}
		C::Str(_) => return Err("HLSL: string constants are not supported".to_string()),
	})
}

fn bind_val(
	m: &mut ModCtx,
	fctx: &mut FunCtx,
	dest: Option<lir::SSA>,
	expr: String,
	ty: TypeId,
	out: &mut String,
	indent: &str,
) -> Result<(), String> {
	let Some(dest) = dest else {
		return Ok(());
	};
	let ty_name = m.types.ty_name(m.cre, ty)?;
	let var = fctx.declare(m, dest, &ty_name, Some(ty), expr, out, indent)?;
	fctx.ssa.insert(dest.get(), var);
	fctx.ssa_ty.insert(dest.get(), ty);
	Ok(())
}

pub fn emit_inst(
	m: &mut ModCtx,
	fctx: &mut FunCtx,
	inst: &lir::Inst,
	out: &mut String,
	indent: &str,
) -> Result<(), String> {
	use lir::Expr as E;
	let cre = m.cre;
	let bind = |m: &mut ModCtx, fctx: &mut FunCtx, expr: String, ty: TypeId, out: &mut String| {
		bind_val(m, fctx, inst.dest, expr, ty, out, indent)
	};

	match inst.kind {
		E::StackAlloca { kind } => {
			let Some(dest) = inst.dest else {
				return Ok(());
			};
			if matches!(cre.get(kind).kind, TypeKind::Unit) {
				return Ok(());
			}
			let var = format!("_l{}", dest.get());
			let ty_name = m.types.ty_name(cre, kind)?;
			let is_opaque = matches!(cre.get(kind).kind, TypeKind::Image(..) | TypeKind::Sampler);
			if is_opaque {
				let _ = writeln!(fctx.locals_decl, "\t{ty_name} {var};");
			} else {
				let zero = m.types.zero_expr(cre, kind)?;
				let _ = writeln!(fctx.locals_decl, "\t{ty_name} {var} = {zero};");
			}
			fctx.ptrs.insert(
				dest.get(),
				HlslPtr::Local {
					expr: var.clone(),
					pointee: kind,
				},
			);
			fctx.ssa.insert(dest.get(), var);
			fctx.ssa_ty.insert(dest.get(), kind);
		}

		E::HeapLoad { target, kind, .. } => {
			let ptr = fctx.ptr_of(m, target)?;
			match ptr {
				HlslPtr::Local { expr, .. } => {
					if matches!(cre.get(kind).kind, TypeKind::Unit) {
						return Ok(());
					}
					bind(m, fctx, expr, kind, out)?;
				}
				HlslPtr::Bda {
					addr_expr,
					pointee,
					rule,
					row_major,
				} => {
					let load_fn = m
						.bda
						.load_fn(cre, &mut m.types, BufKind::Bda, pointee, rule, row_major)?;
					bind(m, fctx, format!("{load_fn}({addr_expr})"), kind, out)?;
				}
				HlslPtr::PushConst {
					off_expr,
					pointee,
					rule,
					row_major,
				} => {
					let load_fn = m.bda.load_fn(
						cre,
						&mut m.types,
						BufKind::PushConst,
						pointee,
						rule,
						row_major,
					)?;
					bind(m, fctx, format!("{load_fn}({off_expr})"), kind, out)?;
				}
				HlslPtr::ResourceBuf {
					var_name,
					writable,
					off_expr,
					pointee,
					rule,
					row_major,
				} => {
					let bk = if writable {
						BufKind::ResWrite
					} else {
						BufKind::ResRead
					};
					let load_fn = m
						.bda
						.load_fn(cre, &mut m.types, bk, pointee, rule, row_major)?;
					bind(
						m,
						fctx,
						format!("{load_fn}({var_name}, {off_expr})"),
						kind,
						out,
					)?;
				}
				HlslPtr::DescriptorArray {
					kind: dkind,
					elem_ty,
					index_expr,
				} => {
					let idx = index_expr.ok_or("HLSL: descriptor array loaded without index")?;
					let expr = match dkind {
						DescriptorKind::Sampler => format!("SamplerDescriptorHeap[{idx}]"),
						DescriptorKind::Texture2D
						| DescriptorKind::Texture3D
						| DescriptorKind::TextureCube
						| DescriptorKind::RWTexture2D
						| DescriptorKind::RWTexture3D => {
							format!("ResourceDescriptorHeap[{idx}]")
						}
					};
					let Some(dest) = inst.dest else {
						return Ok(());
					};
					let ty_name = m.types.ty_name(cre, elem_ty)?;
					let var = fctx.declare(m, dest, &ty_name, None, expr, out, indent)?;
					fctx.ssa.insert(dest.get(), var);
					fctx.ssa_ty.insert(dest.get(), elem_ty);
				}
			}
		}

		E::HeapStore { target, value, .. } => {
			let ptr = fctx.ptr_of(m, target)?;
			let val_expr = fctx.value_expr(m, value)?;
			match ptr {
				HlslPtr::Local { expr, pointee } => {
					if matches!(cre.get(pointee).kind, TypeKind::Unit) {
						return Ok(());
					}
					let _ = writeln!(out, "{indent}{expr} = {val_expr};");
				}
				HlslPtr::Bda {
					addr_expr,
					pointee,
					rule,
					row_major,
				} => {
					let st_fn = m
						.bda
						.store_fn(cre, &mut m.types, BufKind::Bda, pointee, rule, row_major)?;
					let _ = writeln!(out, "{indent}{st_fn}({addr_expr}, {val_expr});");
				}
				HlslPtr::ResourceBuf {
					var_name,
					writable: true,
					off_expr,
					pointee,
					rule,
					row_major,
				} => {
					let st_fn = m.bda.store_fn(
						cre,
						&mut m.types,
						BufKind::ResWrite,
						pointee,
						rule,
						row_major,
					)?;
					let _ = writeln!(out, "{indent}{st_fn}({var_name}, {off_expr}, {val_expr});");
				}
				_ => return Err("HLSL: cannot store to read-only resource".to_string()),
			}
		}

		E::Gep { target, kind, idx } => {
			let Some(dest) = inst.dest else {
				return Ok(());
			};
			let base = fctx.ptr_of(m, target)?;
			let (field_ty, elem_offset, inner_rule, inner_rm) = gep_field_info(cre, kind, idx)?;
			match base {
				HlslPtr::Local { expr, .. } => {
					let access = match cre.get(kind).kind {
						TypeKind::Struct(..) => format!("{expr}.f{idx}"),
						TypeKind::Array(..) => format!("{expr}.d[{idx}]"),
						TypeKind::Vector(..) => {
							let swiz = ["x", "y", "z", "w"][idx as usize];
							format!("{expr}.{swiz}")
						}
						TypeKind::Matrix { col, .. } => matrix_column(cre, &expr, col, idx)?,
						_ => return Err("HLSL: invalid GEP base".to_string()),
					};
					fctx.ptrs.insert(
						dest.get(),
						HlslPtr::Local {
							expr: access.clone(),
							pointee: field_ty,
						},
					);
					fctx.ssa.insert(dest.get(), access);
				}
				HlslPtr::Bda {
					addr_expr,
					rule,
					row_major,
					..
				} => {
					let eff_rule = if inner_rule == LayoutRule::Natural {
						rule
					} else {
						inner_rule
					};
					let eff_rm = row_major || inner_rm;
					let layout = ExplicitLayout {
						cre,
						default: eff_rule,
					};
					let off = elem_offset(&layout, eff_rule, eff_rm);
					let new_addr = if off == 0 {
						addr_expr
					} else {
						format!("({addr_expr} + {off}ULL)")
					};
					fctx.ptrs.insert(
						dest.get(),
						HlslPtr::Bda {
							addr_expr: new_addr.clone(),
							pointee: field_ty,
							rule: eff_rule,
							row_major: eff_rm,
						},
					);
					fctx.ssa.insert(dest.get(), new_addr);
				}
				HlslPtr::PushConst {
					off_expr,
					rule,
					row_major,
					..
				} => {
					let eff_rule = if inner_rule == LayoutRule::Natural {
						rule
					} else {
						inner_rule
					};
					let eff_rm = row_major || inner_rm;
					let layout = ExplicitLayout {
						cre,
						default: eff_rule,
					};
					let off = elem_offset(&layout, eff_rule, eff_rm);
					let new_off = if off == 0 {
						off_expr
					} else {
						format!("({off_expr} + {off}u)")
					};
					fctx.ptrs.insert(
						dest.get(),
						HlslPtr::PushConst {
							off_expr: new_off,
							pointee: field_ty,
							rule: eff_rule,
							row_major: eff_rm,
						},
					);
				}
				HlslPtr::ResourceBuf {
					var_name,
					writable,
					off_expr,
					rule,
					row_major,
					..
				} => {
					let eff_rule = if inner_rule == LayoutRule::Natural {
						rule
					} else {
						inner_rule
					};
					let eff_rm = row_major || inner_rm;
					let layout = ExplicitLayout {
						cre,
						default: eff_rule,
					};
					let off = elem_offset(&layout, eff_rule, eff_rm);
					let new_off = if off == 0 {
						off_expr
					} else {
						format!("({off_expr} + {off}u)")
					};
					fctx.ptrs.insert(
						dest.get(),
						HlslPtr::ResourceBuf {
							var_name,
							writable,
							off_expr: new_off,
							pointee: field_ty,
							rule: eff_rule,
							row_major: eff_rm,
						},
					);
				}
				HlslPtr::DescriptorArray { .. } => {
					return Err("HLSL: GEP on descriptor array is not supported".to_string());
				}
			}
			fctx.ssa_ty.insert(dest.get(), field_ty);
		}

		E::GepDyn { target, kind, idx } => {
			let Some(dest) = inst.dest else {
				return Ok(());
			};
			let base = fctx.ptr_of(m, target)?;
			let mut idx_expr = fctx.value_expr(m, idx)?;
			let is_nu = m.nonuniform.has(fctx.sym, idx) || m.nonuniform.has(fctx.sym, target);
			match base {
				HlslPtr::Local { expr, pointee } => {
					let access = match cre.get(pointee).kind {
						TypeKind::Array(..) => format!("{expr}.d[uint({idx_expr})]"),
						TypeKind::Vector(..) => format!("{expr}[uint({idx_expr})]"),
						// Swizzles cannot be indexed at runtime, so a dynamic column is read-only (dxc rejects stores).
						TypeKind::Matrix { .. } => format!("transpose({expr})[uint({idx_expr})]"),
						_ => return Err("HLSL: invalid local dynamic index".to_string()),
					};
					fctx.ptrs.insert(
						dest.get(),
						HlslPtr::Local {
							expr: access.clone(),
							pointee: kind,
						},
					);
					fctx.ssa.insert(dest.get(), access);
				}
				HlslPtr::Bda {
					addr_expr,
					rule,
					row_major,
					..
				} => {
					let layout = ExplicitLayout { cre, default: rule };
					let stride = layout.array_stride(kind, rule, row_major);
					let new_addr = format!("({addr_expr} + uint64_t({idx_expr}) * {stride}ULL)");
					fctx.ptrs.insert(
						dest.get(),
						HlslPtr::Bda {
							addr_expr: new_addr.clone(),
							pointee: kind,
							rule,
							row_major,
						},
					);
					fctx.ssa.insert(dest.get(), new_addr);
				}
				HlslPtr::PushConst {
					off_expr,
					rule,
					row_major,
					..
				} => {
					let layout = ExplicitLayout { cre, default: rule };
					let stride = layout.array_stride(kind, rule, row_major);
					let new_off = format!("({off_expr} + uint({idx_expr}) * {stride}u)");
					fctx.ptrs.insert(
						dest.get(),
						HlslPtr::PushConst {
							off_expr: new_off,
							pointee: kind,
							rule,
							row_major,
						},
					);
				}
				HlslPtr::ResourceBuf {
					var_name,
					writable,
					off_expr,
					rule,
					row_major,
					..
				} => {
					let layout = ExplicitLayout { cre, default: rule };
					let stride = layout.array_stride(kind, rule, row_major);
					let new_off = format!("({off_expr} + uint({idx_expr}) * {stride}u)");
					fctx.ptrs.insert(
						dest.get(),
						HlslPtr::ResourceBuf {
							var_name,
							writable,
							off_expr: new_off,
							pointee: kind,
							rule,
							row_major,
						},
					);
				}
				HlslPtr::DescriptorArray {
					kind: dkind,
					elem_ty,
					..
				} => {
					if is_nu {
						idx_expr = format!("NonUniformResourceIndex(uint({idx_expr}))");
					} else {
						idx_expr = format!("uint({idx_expr})");
					}
					fctx.ptrs.insert(
						dest.get(),
						HlslPtr::DescriptorArray {
							kind: dkind,
							elem_ty,
							index_expr: Some(idx_expr),
						},
					);
				}
			}
			fctx.ssa_ty.insert(dest.get(), kind);
		}

		E::NonUniform { kind, val } => {
			if let Some(dest) = inst.dest {
				let e = fctx.value_expr(m, val)?;
				fctx.ssa.insert(dest.get(), e);
				fctx.ssa_ty.insert(dest.get(), kind);
			}
		}

		E::IntToPtr { kind, val } => {
			let e = fctx.value_expr(m, val)?;
			bind(m, fctx, format!("uint64_t({e})"), kind, out)?;
		}

		E::Select {
			cond,
			then_val,
			else_val,
			kind,
		} => {
			let c = fctx.value_expr(m, cond)?;
			let t = fctx.value_expr(m, then_val)?;
			let f = fctx.value_expr(m, else_val)?;
			bind(m, fctx, format!("({c} ? {t} : {f})"), kind, out)?;
		}

		E::ReadBuiltin { builtin, kind } => {
			let expr = match fctx.builtins.get(&builtin) {
				Some(v) => v.clone(),
				None => match builtin {
					lir::Builtin::SubgroupSize => "WaveGetLaneCount()".to_string(),
					lir::Builtin::SubgroupInvocationId => "WaveGetLaneIndex()".to_string(),
					other => {
						return Err(format!(
							"HLSL: builtin {other:?} is not available in this stage"
						));
					}
				},
			};
			bind(m, fctx, expr, kind, out)?;
		}

		E::Demote => {
			let _ = writeln!(out, "{indent}discard;");
		}

		E::Barrier(b) => match b {
			lir::Barrier::Workgroup => {
				let _ = writeln!(out, "{indent}GroupMemoryBarrierWithGroupSync();");
			}
			lir::Barrier::Storage => {
				let _ = writeln!(out, "{indent}AllMemoryBarrierWithGroupSync();");
			}
		},

		E::IntArithmetic {
			op,
			flg: _,
			flg2: _,
			kind,
			lhs,
			rhs,
		} => {
			let l = fctx.value_expr(m, lhs)?;
			let r = fctx.value_expr(m, rhs)?;
			let sym = match op {
				lir::IntArithmeticOp::Add => "+",
				lir::IntArithmeticOp::Sub => "-",
				lir::IntArithmeticOp::Mul => "*",
				lir::IntArithmeticOp::Div => "/",
				lir::IntArithmeticOp::Rem => "%",
			};
			bind(m, fctx, format!("({l} {sym} {r})"), kind, out)?;
		}

		E::IntCondition {
			op,
			flg2: _,
			kind,
			lhs,
			rhs,
		} => {
			let l = fctx.value_expr(m, lhs)?;
			let r = fctx.value_expr(m, rhs)?;
			let sym = match op {
				lir::IntConditionOp::GtEq => ">=",
				lir::IntConditionOp::LtEq => "<=",
				lir::IntConditionOp::Gt => ">",
				lir::IntConditionOp::Lt => "<",
				lir::IntConditionOp::Eq => "==",
				lir::IntConditionOp::Ne => "!=",
			};
			if let Some(dest) = inst.dest {
				let bool_ty = match cre.get(kind).kind {
					TypeKind::Vector(_, n) => format!("bool{n}"),
					_ => "bool".to_string(),
				};
				let expr = format!("({l} {sym} {r})");
				let var = fctx.declare(m, dest, &bool_ty, None, expr, out, indent)?;
				fctx.ssa.insert(dest.get(), var);
			}
		}

		E::IntLogic { op, kind, lhs, rhs } => {
			let l = fctx.value_expr(m, lhs)?;
			let r = fctx.value_expr(m, rhs)?;
			let sym = match op {
				lir::IntLogicOp::And => "&",
				lir::IntLogicOp::Or => "|",
				lir::IntLogicOp::Xor => "^",
				lir::IntLogicOp::Shl => "<<",
				lir::IntLogicOp::Shr => ">>",
			};
			bind(m, fctx, format!("({l} {sym} {r})"), kind, out)?;
		}

		E::IntUnary { op, kind, val } => {
			let v = fctx.value_expr(m, val)?;
			let expr = match op {
				lir::IntUnaryOp::Neg => format!("(-{v})"),
				lir::IntUnaryOp::SwapBytes => return Err("HLSL has no byte swap".to_string()),
				lir::IntUnaryOp::Not => {
					if matches!(cre.get(kind).kind, TypeKind::Bool) {
						format!("(!{v})")
					} else {
						format!("(~{v})")
					}
				}
			};
			bind(m, fctx, expr, kind, out)?;
		}

		E::IntCast {
			kind,
			val,
			signed: _,
		}
		| E::FloatCast { kind, val }
		| E::IntToFloatCast {
			kind,
			val,
			signed: _,
		}
		| E::FloatToIntCast {
			kind,
			val,
			signed: _,
		} => {
			let v = fctx.value_expr(m, val)?;
			let ty = m.types.ty_name(cre, kind)?;
			bind(m, fctx, format!("{ty}({v})"), kind, out)?;
		}

		E::FloatArithmetic { op, kind, lhs, rhs } => {
			let l = fctx.value_expr(m, lhs)?;
			let r = fctx.value_expr(m, rhs)?;
			let expr = match op {
				lir::FloatArithmeticOp::Add => format!("({l} + {r})"),
				lir::FloatArithmeticOp::Sub => format!("({l} - {r})"),
				lir::FloatArithmeticOp::Mul => format!("({l} * {r})"),
				lir::FloatArithmeticOp::Div => format!("({l} / {r})"),
				lir::FloatArithmeticOp::Rem => format!("fmod({l}, {r})"),
				lir::FloatArithmeticOp::Min => format!("min({l}, {r})"),
				lir::FloatArithmeticOp::Max => format!("max({l}, {r})"),
			};
			bind(m, fctx, expr, kind, out)?;
		}

		E::FloatCondition {
			op,
			flg: _,
			kind,
			lhs,
			rhs,
		} => {
			let l = fctx.value_expr(m, lhs)?;
			let r = fctx.value_expr(m, rhs)?;
			let sym = match op {
				lir::FloatConditionOp::GtEq => ">=",
				lir::FloatConditionOp::LtEq => "<=",
				lir::FloatConditionOp::Gt => ">",
				lir::FloatConditionOp::Lt => "<",
				lir::FloatConditionOp::Eq => "==",
				lir::FloatConditionOp::Ne => "!=",
			};
			if let Some(dest) = inst.dest {
				let bool_ty = match cre.get(kind).kind {
					TypeKind::Vector(_, n) => format!("bool{n}"),
					_ => "bool".to_string(),
				};
				let expr = format!("({l} {sym} {r})");
				let var = fctx.declare(m, dest, &bool_ty, None, expr, out, indent)?;
				fctx.ssa.insert(dest.get(), var);
			}
		}

		E::FloatUnary { op, kind, val } => {
			let v = fctx.value_expr(m, val)?;
			let expr = match op {
				lir::FloatUnaryOp::Neg => format!("(-{v})"),
				lir::FloatUnaryOp::Abs => format!("abs({v})"),
				lir::FloatUnaryOp::Sqrt => format!("sqrt({v})"),
				lir::FloatUnaryOp::Floor => format!("floor({v})"),
				lir::FloatUnaryOp::Ceil => format!("ceil({v})"),
				lir::FloatUnaryOp::Sin => format!("sin({v})"),
				lir::FloatUnaryOp::Cos => format!("cos({v})"),
				lir::FloatUnaryOp::Exp => format!("exp({v})"),
				lir::FloatUnaryOp::Exp2 => format!("exp2({v})"),
				lir::FloatUnaryOp::Log => format!("log({v})"),
				lir::FloatUnaryOp::Log2 => format!("log2({v})"),
				lir::FloatUnaryOp::Fwidth => format!("fwidth({v})"),
				lir::FloatUnaryOp::Dpdx => format!("ddx({v})"),
				lir::FloatUnaryOp::Dpdy => format!("ddy({v})"),
			};
			bind(m, fctx, expr, kind, out)?;
		}

		E::Construct { kind, args } => {
			let vals: Vec<String> = cre
				.extra_get(args)
				.map(|id| fctx.value_expr(m, *cre.get(id)))
				.collect::<Result<_, _>>()?;
			let expr = match cre.get(kind).kind {
				TypeKind::Matrix { col, cols } => {
					let TypeKind::Vector(elem, rows) = cre.get(col).kind else {
						return Err("HLSL: matrix column must be a vector".to_string());
					};
					let s = m.types.ty_name(cre, elem)?;
					format!("transpose({s}{cols}x{rows}({}))", vals.join(", "))
				}
				TypeKind::Struct(..) => format!("{{ {} }}", vals.join(", ")),
				TypeKind::Array(..) => format!("{{ {{ {} }} }}", vals.join(", ")),
				_ => {
					let ty = m.types.ty_name(cre, kind)?;
					format!("{ty}({})", vals.join(", "))
				}
			};
			bind(m, fctx, expr, kind, out)?;
		}

		E::Extract { kind, val, idx } => {
			let v = fctx.value_expr(m, val)?;
			let Some(vty) = fctx.value_ty(m, val) else {
				let ty = m.types.ty_name(cre, kind)?;
				bind(m, fctx, format!("({ty})0"), kind, out)?;
				return Ok(());
			};
			let expr = match cre.get(vty).kind {
				TypeKind::Vector(..) => {
					let swiz = ["x", "y", "z", "w"][idx as usize];
					format!("{v}.{swiz}")
				}
				TypeKind::Matrix { col, .. } => matrix_column(cre, &v, col, idx)?,
				TypeKind::Struct(..) => format!("{v}.f{idx}"),
				TypeKind::Array(..) => format!("{v}.d[{idx}]"),
				_ => return Err("HLSL: invalid Extract target".to_string()),
			};
			bind(m, fctx, expr, kind, out)?;
		}

		E::Shuffle {
			kind,
			lhs,
			rhs,
			mask,
			len,
		} => {
			let l = fctx.value_expr(m, lhs)?;
			let l_ty = fctx
				.value_ty(m, lhs)
				.ok_or("HLSL: shuffle lhs needs type")?;
			let l_len = match cre.get(l_ty).kind {
				TypeKind::Vector(_, n) => n,
				_ => 1,
			};
			let swiz = ["x", "y", "z", "w"];
			if mask[..len as usize].iter().all(|&i| (i as u32) < l_len) {
				let chars: String = mask[..len as usize]
					.iter()
					.map(|&i| swiz[i as usize])
					.collect();
				bind(m, fctx, format!("{l}.{chars}"), kind, out)?;
			} else {
				let r = fctx.value_expr(m, rhs)?;
				let ty = m.types.ty_name(cre, kind)?;
				let parts: Vec<String> = mask[..len as usize]
					.iter()
					.map(|&i| {
						if (i as u32) < l_len {
							format!("{l}.{}", swiz[i as usize])
						} else {
							format!("{r}.{}", swiz[i as usize - l_len as usize])
						}
					})
					.collect();
				bind(m, fctx, format!("{ty}({})", parts.join(", ")), kind, out)?;
			}
		}

		E::Math { op, kind, args } => {
			let vals: Vec<String> = cre
				.extra_get(args)
				.map(|id| fctx.value_expr(m, *cre.get(id)))
				.collect::<Result<_, _>>()?;
			let a = |i: usize| vals.get(i).cloned().unwrap_or_default();
			let first = cre.extra_get(args).next().map(|id| *cre.get(id));
			let is_ptr = first
				.and_then(|v| fctx.value_ty(m, v))
				.is_some_and(|ty| matches!(cre.get(ty).kind, TypeKind::Ptr { .. }));
			let expr = match op {
				MathOp::Abs => format!("abs({})", a(0)),
				MathOp::Sqrt => format!("sqrt({})", a(0)),
				MathOp::Floor => format!("floor({})", a(0)),
				MathOp::Ceil => format!("ceil({})", a(0)),
				MathOp::Round => format!("round({})", a(0)),
				MathOp::Fract => format!("frac({})", a(0)),
				MathOp::Sign => format!("sign({})", a(0)),
				MathOp::Exp => format!("exp({})", a(0)),
				MathOp::Exp2 => format!("exp2({})", a(0)),
				MathOp::Log => format!("log({})", a(0)),
				MathOp::Log2 => format!("log2({})", a(0)),
				MathOp::Sin => format!("sin({})", a(0)),
				MathOp::Cos => format!("cos({})", a(0)),
				MathOp::Atan => format!("atan({})", a(0)),
				MathOp::Acos => format!("acos({})", a(0)),
				MathOp::Min => format!("min({}, {})", a(0), a(1)),
				MathOp::Max => format!("max({}, {})", a(0), a(1)),
				MathOp::Pow => format!("pow({}, {})", a(0), a(1)),
				MathOp::Atan2 => format!("atan2({}, {})", a(0), a(1)),
				MathOp::Step => format!("step({}, {})", a(0), a(1)),
				MathOp::Clamp => format!("clamp({}, {}, {})", a(0), a(1), a(2)),
				MathOp::Mix => format!("lerp({}, {}, {})", a(0), a(1), a(2)),
				MathOp::Smoothstep => format!("smoothstep({}, {}, {})", a(0), a(1), a(2)),
				MathOp::Fma => format!("mad({}, {}, {})", a(0), a(1), a(2)),
				MathOp::Length => format!("length({})", a(0)),
				MathOp::Normalize => format!("normalize({})", a(0)),
				MathOp::Dot => format!("dot({}, {})", a(0), a(1)),
				MathOp::Cross => format!("cross({}, {})", a(0), a(1)),
				MathOp::Reflect => format!("reflect({}, {})", a(0), a(1)),
				MathOp::Distance => format!("distance({}, {})", a(0), a(1)),
				MathOp::MatTimesVec | MathOp::VecTimesMat | MathOp::MatTimesMat => {
					format!("mul({}, {})", a(0), a(1))
				}
				MathOp::Transpose => format!("transpose({})", a(0)),
				MathOp::Bitcast => match cre.get(kind).kind {
					TypeKind::Float(FloatKind::F32) => format!("asfloat({})", a(0)),
					TypeKind::Int(_, true) => format!("asint({})", a(0)),
					TypeKind::Int(_, false) => format!("asuint({})", a(0)),
					TypeKind::Ptr { .. } => format!("(uint64_t({0}.x) | (uint64_t({0}.y) << 32))", a(0)),
					TypeKind::Vector(..) if is_ptr => format!("uint2(uint({0}), uint({0} >> 32))", a(0)),
					_ => {
						let ty = m.types.ty_name(cre, kind)?;
						format!("{ty}({})", a(0))
					}
				},
			};
			bind(m, fctx, expr, kind, out)?;
		}

		E::Texture { op, kind, args } => {
			let arg_vals: Vec<Value> = cre.extra_get(args).map(|id| *cre.get(id)).collect();
			let mut es = Vec::with_capacity(arg_vals.len());
			for &v in &arg_vals {
				es.push(fctx.value_expr(m, v)?);
			}
			let tex = &es[0];
			let volume = fctx.value_ty(m, arg_vals[0]).is_some_and(
				|ty| matches!(cre.get(ty).kind, TypeKind::Image(desc) if desc.dim == lir::ImageDim::D3),
			);
			match op {
				lir::TexOp::Sample => {
					bind(
						m,
						fctx,
						format!("{tex}.Sample({}, {})", es[1], es[2]),
						kind,
						out,
					)?;
				}
				lir::TexOp::SampleLod => {
					bind(
						m,
						fctx,
						format!("{tex}.SampleLevel({}, {}, {})", es[1], es[2], es[3]),
						kind,
						out,
					)?;
				}
				lir::TexOp::SampleLodOffset => {
					bind(
						m,
						fctx,
						format!(
							"{tex}.SampleLevel({}, {}, {}, {})",
							es[1], es[2], es[3], es[4]
						),
						kind,
						out,
					)?;
				}
				lir::TexOp::SampleGrad => {
					bind(
						m,
						fctx,
						format!(
							"{tex}.SampleGrad({}, {}, {}, {})",
							es[1], es[2], es[3], es[4]
						),
						kind,
						out,
					)?;
				}
				lir::TexOp::SampleCmp => {
					bind(
						m,
						fctx,
						format!("{tex}.SampleCmp({}, {}, {})", es[1], es[2], es[3]),
						kind,
						out,
					)?;
				}
				lir::TexOp::Gather => {
					let gather_fn = match arg_vals.get(3) {
						Some(Value::Const(lir::Const::Int {
							bits: 8 | 16 | 32,
							val: 1,
						})) => "GatherGreen",
						Some(Value::Const(lir::Const::Int {
							bits: 8 | 16 | 32,
							val: 2,
						})) => "GatherBlue",
						Some(Value::Const(lir::Const::Int {
							bits: 8 | 16 | 32,
							val: 3,
						})) => "GatherAlpha",
						_ => "GatherRed",
					};
					bind(
						m,
						fctx,
						format!("{tex}.{gather_fn}({}, {})", es[1], es[2]),
						kind,
						out,
					)?;
				}
				lir::TexOp::Fetch => {
					bind(
						m,
						fctx,
						format!(
							"{tex}.Load(int{}({}, {}))",
							if volume { 4 } else { 3 },
							es[1],
							es[2]
						),
						kind,
						out,
					)?;
				}
				lir::TexOp::Size => {
					let w = fctx.fresh("w");
					let h = fctx.fresh("h");
					let mut dims = format!("{w}, {h}");
					let _ = writeln!(out, "{indent}uint {w} = 0u, {h} = 0u;");
					if volume {
						let d = fctx.fresh("d");
						let _ = writeln!(out, "{indent}uint {d} = 0u;");
						let _ = write!(dims, ", {d}");
					}
					if let Some(lod) = es.get(1) {
						let lv = fctx.fresh("lv");
						let _ = writeln!(out, "{indent}uint {lv} = 0u;");
						let _ = writeln!(
							out,
							"{indent}{tex}.GetDimensions(uint({lod}), {dims}, {lv});"
						);
					} else {
						let _ = writeln!(out, "{indent}{tex}.GetDimensions({dims});");
					}
					bind(
						m,
						fctx,
						format!("uint{}({dims})", if volume { 3 } else { 2 }),
						kind,
						out,
					)?;
				}
				lir::TexOp::Load => {
					bind(m, fctx, format!("{tex}[{}]", es[1]), kind, out)?;
				}
				lir::TexOp::Store => {
					let _ = writeln!(out, "{indent}{tex}[{}] = {};", es[1], es[2]);
				}
			}
		}

		E::AtomicFence(_) => return Err("HLSL has no atomic fences".to_string()),
		E::Atomic {
			op,
			kind,
			ptr,
			args,
			..
		} => {
			let arg_exprs: Vec<String> = cre
				.extra_get(args)
				.map(|id| fctx.value_expr(m, *cre.get(id)))
				.collect::<Result<_, _>>()?;
			let p = fctx.ptr_of(m, ptr)?;
			match p {
				HlslPtr::Bda { addr_expr, .. } => {
					let b = fctx.fresh("ab");
					let off = fctx.fresh("ao");
					let _ = writeln!(
						out,
						"{indent}RWByteAddressBuffer {b} = ResourceDescriptorHeap[NonUniformResourceIndex(uint({addr_expr} >> 32) + 1u)];"
					);
					let _ = writeln!(out, "{indent}uint {off} = uint({addr_expr} & 0xFFFFFFFFu);");
					emit_byte_atomic(
						op, &b, &off, &arg_exprs, kind, inst.dest, fctx, m, out, indent,
					)?;
				}
				HlslPtr::ResourceBuf {
					var_name,
					writable: true,
					off_expr,
					..
				} => {
					emit_byte_atomic(
						op, &var_name, &off_expr, &arg_exprs, kind, inst.dest, fctx, m, out, indent,
					)?;
				}
				HlslPtr::Local { expr, .. } => {
					let old = fctx.fresh("old");
					let ty = m.types.ty_name(cre, kind)?;
					match op {
						lir::AtomicOp::Load => bind(m, fctx, expr, kind, out)?,
						lir::AtomicOp::Store => {
							let _ = writeln!(out, "{indent}{expr} = {};", arg_exprs[0]);
						}
						lir::AtomicOp::Add => {
							let _ = writeln!(
								out,
								"{indent}{ty} {old}; InterlockedAdd({expr}, {}, {old});",
								arg_exprs[0]
							);
							bind(m, fctx, old, kind, out)?;
						}
						lir::AtomicOp::Sub => {
							let _ = writeln!(
								out,
								"{indent}{ty} {old}; InterlockedAdd({expr}, -({}), {old});",
								arg_exprs[0]
							);
							bind(m, fctx, old, kind, out)?;
						}
						lir::AtomicOp::Min => {
							let _ = writeln!(
								out,
								"{indent}{ty} {old}; InterlockedMin({expr}, {}, {old});",
								arg_exprs[0]
							);
							bind(m, fctx, old, kind, out)?;
						}
						lir::AtomicOp::Max => {
							let _ = writeln!(
								out,
								"{indent}{ty} {old}; InterlockedMax({expr}, {}, {old});",
								arg_exprs[0]
							);
							bind(m, fctx, old, kind, out)?;
						}
						lir::AtomicOp::And => {
							let _ = writeln!(
								out,
								"{indent}{ty} {old}; InterlockedAnd({expr}, {}, {old});",
								arg_exprs[0]
							);
							bind(m, fctx, old, kind, out)?;
						}
						lir::AtomicOp::Or => {
							let _ = writeln!(
								out,
								"{indent}{ty} {old}; InterlockedOr({expr}, {}, {old});",
								arg_exprs[0]
							);
							bind(m, fctx, old, kind, out)?;
						}
						lir::AtomicOp::Xor => {
							let _ = writeln!(
								out,
								"{indent}{ty} {old}; InterlockedXor({expr}, {}, {old});",
								arg_exprs[0]
							);
							bind(m, fctx, old, kind, out)?;
						}
						lir::AtomicOp::Exchange => {
							let _ = writeln!(
								out,
								"{indent}{ty} {old}; InterlockedExchange({expr}, {}, {old});",
								arg_exprs[0]
							);
							bind(m, fctx, old, kind, out)?;
						}
						lir::AtomicOp::CompareExchange => {
							let _ = writeln!(
								out,
								"{indent}{ty} {old}; InterlockedCompareExchange({expr}, {}, {}, {old});",
								arg_exprs[0], arg_exprs[1]
							);
							bind(m, fctx, old, kind, out)?;
						}
					}
				}
				_ => return Err("HLSL: atomic on read-only or unsupported pointer".to_string()),
			}
		}

		E::Subgroup { op, kind, args } => {
			let arg_exprs: Vec<String> = cre
				.extra_get(args)
				.map(|id| fctx.value_expr(m, *cre.get(id)))
				.collect::<Result<_, _>>()?;
			let expr = match op {
				lir::SubgroupOp::Add => format!("WaveActiveSum({})", arg_exprs[0]),
				lir::SubgroupOp::Min => format!("WaveActiveMin({})", arg_exprs[0]),
				lir::SubgroupOp::Max => format!("WaveActiveMax({})", arg_exprs[0]),
				lir::SubgroupOp::All => format!("WaveActiveAllTrue({})", arg_exprs[0]),
				lir::SubgroupOp::Any => format!("WaveActiveAnyTrue({})", arg_exprs[0]),
				lir::SubgroupOp::BroadcastFirst => format!("WaveReadLaneFirst({})", arg_exprs[0]),
				lir::SubgroupOp::Shuffle => format!("WaveReadLaneAt({}, {})", arg_exprs[0], arg_exprs[1]),
				lir::SubgroupOp::Elect => "WaveIsFirstLane()".to_string(),
			};
			bind(m, fctx, expr, kind, out)?;
		}

		E::Call { callee, args } => {
			let Value::GlobalRef(sym) = callee else {
				return Err("HLSL: indirect call is not supported".to_string());
			};
			let fn_name = m
				.fn_names
				.get(&sym)
				.cloned()
				.ok_or_else(|| format!("HLSL: unknown function {sym:?}"))?;
			let TypeKind::Fun { ret, args: tys } = cre.get(cre.get(sym).ety).kind else {
				return Err("HLSL: callee is not a function".to_string());
			};
			let mut arg_exprs = vec![];
			for (id, ty) in cre.extra_get(args).zip(cre.extra_get(tys)) {
				if descriptor_array(cre, ty)?.is_none() {
					arg_exprs.push(fctx.value_expr(m, *cre.get(id))?);
				}
			}
			let call = format!("{fn_name}({})", arg_exprs.join(", "));
			if matches!(cre.get(ret).kind, TypeKind::Unit) || inst.dest.is_none() {
				let _ = writeln!(out, "{indent}{call};");
			} else {
				bind(m, fctx, call, ret, out)?;
			}
		}

		E::ArrayLength { .. } => return Err("HLSL: runtime array length is not supported".to_string()),
		E::CallIndirect { .. } | E::Syscall { .. } | E::Simd { .. } => {
			return Err("HLSL: indirect calls, syscalls, and CPU SIMD are not supported".to_string());
		}
	}

	Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_byte_atomic(
	op: lir::AtomicOp,
	buf: &str,
	off: &str,
	args: &[String],
	kind: TypeId,
	dest: Option<lir::SSA>,
	fctx: &mut FunCtx,
	m: &mut ModCtx,
	out: &mut String,
	indent: &str,
) -> Result<(), String> {
	let ty_name = m.types.ty_name(m.cre, kind)?;
	let is_signed = matches!(m.cre.get(kind).kind, TypeKind::Int(_, true));
	let cast_in = |e: &str| {
		if is_signed {
			format!("uint({e})")
		} else {
			e.to_string()
		}
	};
	let cast_out = |e: &str| {
		if is_signed {
			format!("int({e})")
		} else {
			e.to_string()
		}
	};

	let mut bind_res = |fctx: &mut FunCtx, expr: String, out: &mut String| -> Result<(), String> {
		if let Some(d) = dest {
			let var = fctx.declare(m, d, &ty_name, Some(kind), expr, out, indent)?;
			fctx.ssa.insert(d.get(), var);
			fctx.ssa_ty.insert(d.get(), kind);
		}
		Ok(())
	};

	if op == lir::AtomicOp::Load {
		let expr = if is_signed {
			format!("asint({buf}.Load({off}))")
		} else {
			format!("{buf}.Load({off})")
		};
		return bind_res(fctx, expr, out);
	}
	if op == lir::AtomicOp::Store {
		let _ = writeln!(out, "{indent}{buf}.Store({off}, {});", cast_in(&args[0]));
		return Ok(());
	}

	let old = fctx.fresh("old");
	let _ = writeln!(out, "{indent}uint {old} = 0u;");
	match op {
		lir::AtomicOp::Add => {
			let _ = writeln!(
				out,
				"{indent}{buf}.InterlockedAdd({off}, {}, {old});",
				cast_in(&args[0])
			);
		}
		lir::AtomicOp::Sub => {
			let _ = writeln!(
				out,
				"{indent}{buf}.InterlockedAdd({off}, uint(-int({})), {old});",
				args[0]
			);
		}
		lir::AtomicOp::Min => {
			let _ = writeln!(
				out,
				"{indent}{buf}.InterlockedMin({off}, {}, {old});",
				cast_in(&args[0])
			);
		}
		lir::AtomicOp::Max => {
			let _ = writeln!(
				out,
				"{indent}{buf}.InterlockedMax({off}, {}, {old});",
				cast_in(&args[0])
			);
		}
		lir::AtomicOp::And => {
			let _ = writeln!(
				out,
				"{indent}{buf}.InterlockedAnd({off}, {}, {old});",
				cast_in(&args[0])
			);
		}
		lir::AtomicOp::Or => {
			let _ = writeln!(
				out,
				"{indent}{buf}.InterlockedOr({off}, {}, {old});",
				cast_in(&args[0])
			);
		}
		lir::AtomicOp::Xor => {
			let _ = writeln!(
				out,
				"{indent}{buf}.InterlockedXor({off}, {}, {old});",
				cast_in(&args[0])
			);
		}
		lir::AtomicOp::Exchange => {
			let _ = writeln!(
				out,
				"{indent}{buf}.InterlockedExchange({off}, {}, {old});",
				cast_in(&args[0])
			);
		}
		lir::AtomicOp::CompareExchange => {
			let _ = writeln!(
				out,
				"{indent}{buf}.InterlockedCompareExchange({off}, {}, {}, {old});",
				cast_in(&args[0]),
				cast_in(&args[1])
			);
		}
		lir::AtomicOp::Load | lir::AtomicOp::Store => unreachable!(),
	}
	bind_res(fctx, cast_out(&old), out)
}

/// The values of the function `sym` that a block other than their own reads. What is written where
/// it is used, as an address is, counts as read there, and so does all it is made of.
fn far_values(cre: &lir::Krate, sym: SymbId) -> FxHashSet<u32> {
	use lir::Expr as E;

	let lir::SymbolKind::Function { blocks, .. } = cre.get(sym).kind else {
		return FxHashSet::default();
	};
	let mut made: FxHashMap<u32, (usize, lir::Expr)> = FxHashMap::default();
	for (at, id) in cre.extra_get(blocks).enumerate() {
		for inst in cre.extra_get(cre.get(id).insts) {
			let inst = cre.get(inst);
			if let Some(dest) = inst.dest {
				made.insert(dest.get(), (at, inst.kind));
			}
		}
	}

	let mut far = FxHashSet::default();
	let mut work = vec![];
	let mut read = |val: Value, at: usize, work: &mut Vec<u32>| {
		if let Value::SSA(ssa) = val
			&& made.get(&ssa.get()).is_some_and(|it| it.0 != at)
			&& far.insert(ssa.get())
		{
			work.push(ssa.get());
		}
	};
	for (at, id) in cre.extra_get(blocks).enumerate() {
		let block = cre.get(id);
		for inst in cre.extra_get(block.insts) {
			(cre.get(inst).kind).for_each_value(cre, |val| read(val, at, &mut work));
		}
		match block.term {
			lir::Terminator::Branch { cond, .. } => read(cond, at, &mut work),
			lir::Terminator::Return(Some(val)) => read(val, at, &mut work),
			_ => {}
		}
	}
	while let Some(ssa) = work.pop() {
		let expr = made[&ssa].1;
		if matches!(expr, E::Gep { .. } | E::GepDyn { .. } | E::NonUniform { .. }) {
			expr.for_each_value(cre, |val| read(val, usize::MAX, &mut work));
		}
	}
	far
}

type FieldInfoFn = Box<dyn Fn(&ExplicitLayout<'_>, LayoutRule, bool) -> u64>;

fn gep_field_info(
	cre: &lir::Krate,
	kind: TypeId,
	idx: u32,
) -> Result<(TypeId, FieldInfoFn, LayoutRule, bool), String> {
	match cre.get(kind).kind {
		TypeKind::Struct(fields, own) => {
			let field_ty = cre
				.extra_get(fields)
				.nth(idx as usize)
				.ok_or_else(|| format!("HLSL: field index {idx} out of bounds"))?;
			Ok((
				field_ty,
				Box::new(move |layout, rule, rm| {
					layout.offsets(
						fields,
						StructRule {
							rule,
							row_major: rm,
						},
					)[idx as usize]
				}),
				own.rule,
				own.row_major,
			))
		}
		TypeKind::Array(elem, _) => Ok((
			elem,
			Box::new(move |layout, rule, rm| u64::from(idx) * layout.array_stride(elem, rule, rm)),
			LayoutRule::Natural,
			false,
		)),
		TypeKind::Vector(elem, _) => {
			let sz = cre.get(elem).layout.size().unwrap_or(4);
			Ok((
				elem,
				Box::new(move |_, _, _| u64::from(idx) * sz),
				LayoutRule::Natural,
				false,
			))
		}
		TypeKind::Matrix { col, .. } => Ok((
			col,
			Box::new(move |layout, rule, rm| u64::from(idx) * layout.matrix_stride(kind, rule, rm)),
			LayoutRule::Natural,
			false,
		)),
		other => Err(format!("HLSL: GEP target is not an aggregate: {other:?}")),
	}
}


/// Column `idx` of a matrix, an lvalue if the matrix is one.
///
/// HLSL matrices hold `M[row][col]` (loads/stores and `Construct` transpose QW's column-major data),
/// so `m[idx]` would be a row; a zero-based component swizzle selects the column and stays assignable.
fn matrix_column(cre: &lir::Krate, expr: &str, col: TypeId, idx: u32) -> Result<String, String> {
	let TypeKind::Vector(_, rows) = cre.get(col).kind else {
		return Err("HLSL: matrix column must be a vector".to_string());
	};
	let swiz: String = (0..rows).map(|r| format!("_m{r}{idx}")).collect();
	Ok(format!("{expr}.{swiz}"))
}
