// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::fmt::Write;
use qwc_lir::{self as mir, ExplicitLayout, FloatKind, LayoutRule, StructRule, TypeId, TypeKind};
use qwc_target::GpuAddrSpace;
use rustc_hash::FxHashMap;

use crate::types::HlslTypes;


#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum BufKind {
	Bda,
	PushConst,
	ResRead,
	ResWrite,
}

#[derive(Default)]
pub struct BdaHelpers {
	load_cache: FxHashMap<(BufKind, TypeId, LayoutRule, bool), String>,
	store_cache: FxHashMap<(BufKind, TypeId, LayoutRule, bool), String>,
	pub decls: String,
	next_id: u32,
}

impl BdaHelpers {
	pub fn new() -> Self {
		Self::default()
	}

	pub fn load_fn(
		&mut self,
		cre: &mir::Krate,
		types: &mut HlslTypes,
		kind: BufKind,
		ty: TypeId,
		rule: LayoutRule,
		row_major: bool,
	) -> Result<String, String> {
		let key = (kind, ty, rule, row_major);
		if let Some(name) = self.load_cache.get(&key) {
			return Ok(name.clone());
		}

		// Ensure inner helpers are generated first
		let hlsl_ty = types.ty_name(cre, ty)?;
		let fn_name = format!("_qw_ld_{}", self.next_id);
		self.next_id += 1;
		self.load_cache.insert(key, fn_name.clone());

		let mut body = String::new();
		let layout = ExplicitLayout { cre, default: rule };

		let (sig_param, buf_arg, off_var) = match kind {
			BufKind::Bda => {
				let _ = writeln!(
					body,
					"\tuint _idx = uint(ptr >> 32);\n\
					 \tuint _off = uint(ptr & 0xFFFFFFFFu);\n\
					 \tByteAddressBuffer _b = ResourceDescriptorHeap[NonUniformResourceIndex(_idx)];"
				);
				("uint64_t ptr", "_b", "_off")
			}
			BufKind::PushConst => ("uint _off", "", "_off"),
			BufKind::ResRead => ("ByteAddressBuffer _b, uint _off", "_b", "_off"),
			BufKind::ResWrite => ("RWByteAddressBuffer _b, uint _off", "_b", "_off"),
		};

		let inner_kind = match kind {
			BufKind::Bda => BufKind::ResRead,
			other => other,
		};

		let call_inner = |f: &str, extra_off: &str| -> String {
			if buf_arg.is_empty() {
				format!("{f}({off_var} + {extra_off})")
			} else {
				format!("{f}({buf_arg}, {off_var} + {extra_off})")
			}
		};

		match cre.get(ty).kind {
			TypeKind::Unit => {
				let _ = writeln!(body, "\treturn 0u;");
			}
			TypeKind::Bool => {
				let expr = match kind {
					BufKind::PushConst => format!("(_qw_pc_u32({off_var}) != 0u)"),
					_ => format!("({buf_arg}.Load({off_var}) != 0u)"),
				};
				let _ = writeln!(body, "\treturn {expr};");
			}
			TypeKind::Int(bits, signed) => {
				let expr = match (kind, bits.get(), signed) {
					(BufKind::PushConst, 64, true) => format!(
						"int64_t(uint64_t(_qw_pc_u32({off_var})) | (uint64_t(_qw_pc_u32({off_var} + 4u)) << 32))"
					),
					(BufKind::PushConst, 64, false) => format!(
						"(uint64_t(_qw_pc_u32({off_var})) | (uint64_t(_qw_pc_u32({off_var} + 4u)) << 32))"
					),
					(BufKind::PushConst, _, true) => format!("asint(_qw_pc_u32({off_var}))"),
					(BufKind::PushConst, _, false) => format!("_qw_pc_u32({off_var})"),
					(_, 64, true) => format!("{buf_arg}.Load<int64_t>({off_var})"),
					(_, 64, false) => format!("{buf_arg}.Load<uint64_t>({off_var})"),
					(_, _, true) => format!("asint({buf_arg}.Load({off_var}))"),
					(_, _, false) => format!("{buf_arg}.Load({off_var})"),
				};
				let _ = writeln!(body, "\treturn {expr};");
			}
			TypeKind::Float(fk) => {
				let expr = match (kind, fk) {
					(BufKind::PushConst, FloatKind::F32) => format!("asfloat(_qw_pc_u32({off_var}))"),
					(BufKind::PushConst, FloatKind::F16) => {
						format!("min16float(asfloat(_qw_pc_u32({off_var})))")
					}
					(BufKind::PushConst, FloatKind::F64) => {
						format!("asdouble(_qw_pc_u32({off_var}), _qw_pc_u32({off_var} + 4u))")
					}
					(_, FloatKind::F32) => format!("asfloat({buf_arg}.Load({off_var}))"),
					(_, FloatKind::F16) => format!("{buf_arg}.Load<min16float>({off_var})"),
					(_, FloatKind::F64) => format!("{buf_arg}.Load<double>({off_var})"),
					_ => return Err(format!("HLSL: unsupported float kind {fk:?}")),
				};
				let _ = writeln!(body, "\treturn {expr};");
			}
			TypeKind::Ptr { space, .. } if space == GpuAddrSpace::PhysicalStorageBuffer.as_u16() => {
				let expr = match kind {
					BufKind::PushConst => format!(
						"(uint64_t(_qw_pc_u32({off_var})) | (uint64_t(_qw_pc_u32({off_var} + 4u)) << 32))"
					),
					_ => format!("{buf_arg}.Load<uint64_t>({off_var})"),
				};
				let _ = writeln!(body, "\treturn {expr};");
			}
			TypeKind::Vector(elem, n) => {
				let elem_size = cre.get(elem).layout.size().unwrap_or(4);
				let elem_fn = self.load_fn(cre, types, inner_kind, elem, rule, row_major)?;
				let mut args = Vec::with_capacity(n as usize);
				for i in 0..n {
					let o = format!("{}u", u64::from(i) * elem_size);
					args.push(call_inner(&elem_fn, &o));
				}
				let _ = writeln!(body, "\treturn {hlsl_ty}({});", args.join(", "));
			}
			TypeKind::Matrix { col, cols } => {
				let TypeKind::Vector(elem, rows) = cre.get(col).kind else {
					return Err("HLSL: matrix column must be a vector".to_string());
				};
				let stride = layout.matrix_stride(ty, rule, row_major);
				let elem_size = cre.get(elem).layout.size().unwrap_or(4);
				let elem_ty = types.ty_name(cre, elem)?;
				let elem_fn = self.load_fn(cre, types, inner_kind, elem, rule, row_major)?;
				if row_major {
					let mut row_exprs = Vec::with_capacity(rows as usize);
					for r in 0..rows {
						let mut comps = Vec::with_capacity(cols as usize);
						for c in 0..cols {
							let o = format!("{}u", u64::from(r) * stride + u64::from(c) * elem_size);
							comps.push(call_inner(&elem_fn, &o));
						}
						row_exprs.push(format!("{elem_ty}{cols}({})", comps.join(", ")));
					}
					let _ = writeln!(body, "\treturn {hlsl_ty}({});", row_exprs.join(", "));
				} else {
					let mut col_exprs = Vec::with_capacity(cols as usize);
					for c in 0..cols {
						let mut comps = Vec::with_capacity(rows as usize);
						for r in 0..rows {
							let o = format!("{}u", u64::from(c) * stride + u64::from(r) * elem_size);
							comps.push(call_inner(&elem_fn, &o));
						}
						col_exprs.push(format!("{elem_ty}{rows}({})", comps.join(", ")));
					}
					let trans_ty = format!("{elem_ty}{cols}x{rows}");
					let _ = writeln!(
						body,
						"\treturn transpose({trans_ty}({}));",
						col_exprs.join(", ")
					);
				}
			}
			TypeKind::Array(elem, len) => {
				let stride = layout.array_stride(elem, rule, row_major);
				let elem_fn = self.load_fn(cre, types, inner_kind, elem, rule, row_major)?;
				let _ = writeln!(body, "\t{hlsl_ty} _res = ({hlsl_ty})0;");
				let _ = writeln!(body, "\t[unroll] for (uint _i = 0u; _i < {len}u; ++_i) {{");
				let o = format!("(_i * {stride}u)");
				let call = call_inner(&elem_fn, &o);
				let _ = writeln!(body, "\t\t_res.d[_i] = {call};");
				let _ = writeln!(body, "\t}}");
				let _ = writeln!(body, "\treturn _res;");
			}
			TypeKind::Struct(fields, own) => {
				let eff_rule = if own.rule == LayoutRule::Natural {
					rule
				} else {
					own.rule
				};
				let eff_rm = row_major || own.row_major;
				let offsets = layout.offsets(
					fields,
					StructRule {
						rule: eff_rule,
						row_major: eff_rm,
					},
				);
				let _ = writeln!(body, "\t{hlsl_ty} _res = ({hlsl_ty})0;");
				for (i, (fid, foff)) in cre.extra_get(fields).zip(offsets).enumerate() {
					if matches!(cre.get(fid).kind, TypeKind::Unit) {
						continue;
					}
					let ffn = self.load_fn(cre, types, inner_kind, fid, eff_rule, eff_rm)?;
					let o = format!("{foff}u");
					let call = call_inner(&ffn, &o);
					let _ = writeln!(body, "\t_res.f{i} = {call};");
				}
				let _ = writeln!(body, "\treturn _res;");
			}
			_ => {
				return Err(format!(
					"HLSL: cannot load type {:?} from buffer",
					cre.get(ty).kind
				));
			}
		}

		let _ = writeln!(
			self.decls,
			"{hlsl_ty} {fn_name}({sig_param}) {{\n{body}}}\n"
		);
		Ok(fn_name)
	}

	pub fn store_fn(
		&mut self,
		cre: &mir::Krate,
		types: &mut HlslTypes,
		kind: BufKind,
		ty: TypeId,
		rule: LayoutRule,
		row_major: bool,
	) -> Result<String, String> {
		let key = (kind, ty, rule, row_major);
		if let Some(name) = self.store_cache.get(&key) {
			return Ok(name.clone());
		}

		let hlsl_ty = types.ty_name(cre, ty)?;
		let fn_name = format!("_qw_st_{}", self.next_id);
		self.next_id += 1;
		self.store_cache.insert(key, fn_name.clone());

		let mut body = String::new();
		let layout = ExplicitLayout { cre, default: rule };

		let (sig_param, off_var) = match kind {
			BufKind::Bda => {
				let _ = writeln!(
					body,
					"\tuint _idx = uint(ptr >> 32);\n\
					 \tuint _off = uint(ptr & 0xFFFFFFFFu);\n\
					 \tRWByteAddressBuffer _b = ResourceDescriptorHeap[NonUniformResourceIndex(_idx + 1u)];"
				);
				(format!("uint64_t ptr, {hlsl_ty} val"), "_off")
			}
			BufKind::ResWrite => (
				format!("RWByteAddressBuffer _b, uint _off, {hlsl_ty} val"),
				"_off",
			),
			_ => return Err("HLSL: cannot store to read-only buffer".to_string()),
		};

		let inner_kind = BufKind::ResWrite;

		match cre.get(ty).kind {
			TypeKind::Unit => {}
			TypeKind::Bool => {
				let _ = writeln!(body, "\t_b.Store({off_var}, val ? 1u : 0u);");
			}
			TypeKind::Int(bits, _) => {
				if bits.get() == 64 {
					let _ = writeln!(body, "\t_b.Store<uint64_t>({off_var}, uint64_t(val));");
				} else {
					let _ = writeln!(body, "\t_b.Store({off_var}, asuint(val));");
				}
			}
			TypeKind::Float(fk) => match fk {
				FloatKind::F32 => {
					let _ = writeln!(body, "\t_b.Store({off_var}, asuint(val));");
				}
				FloatKind::F16 => {
					let _ = writeln!(body, "\t_b.Store<min16float>({off_var}, val);");
				}
				FloatKind::F64 => {
					let _ = writeln!(body, "\t_b.Store<double>({off_var}, val);");
				}
				_ => return Err(format!("HLSL: unsupported float kind {fk:?}")),
			},
			TypeKind::Ptr { space, .. } if space == GpuAddrSpace::PhysicalStorageBuffer.as_u16() => {
				let _ = writeln!(body, "\t_b.Store<uint64_t>({off_var}, val);");
			}
			TypeKind::Vector(elem, n) => {
				let elem_size = cre.get(elem).layout.size().unwrap_or(4);
				let elem_fn = self.store_fn(cre, types, inner_kind, elem, rule, row_major)?;
				let swiz = ["x", "y", "z", "w"];
				for (i, comp) in swiz.iter().enumerate().take(n as usize) {
					let o = u64::from(i as u32) * elem_size;
					let _ = writeln!(body, "\t{elem_fn}(_b, {off_var} + {o}u, val.{comp});");
				}
			}
			TypeKind::Matrix { col, cols } => {
				let TypeKind::Vector(elem, rows) = cre.get(col).kind else {
					return Err("HLSL: matrix column must be a vector".to_string());
				};
				let stride = layout.matrix_stride(ty, rule, row_major);
				let elem_size = cre.get(elem).layout.size().unwrap_or(4);
				let elem_fn = self.store_fn(cre, types, inner_kind, elem, rule, row_major)?;
				for r in 0..rows {
					for c in 0..cols {
						let o = if row_major {
							u64::from(r) * stride + u64::from(c) * elem_size
						} else {
							u64::from(c) * stride + u64::from(r) * elem_size
						};
						let _ = writeln!(body, "\t{elem_fn}(_b, {off_var} + {o}u, val[{r}][{c}]);");
					}
				}
			}
			TypeKind::Array(elem, len) => {
				let stride = layout.array_stride(elem, rule, row_major);
				let elem_fn = self.store_fn(cre, types, inner_kind, elem, rule, row_major)?;
				let _ = writeln!(body, "\t[unroll] for (uint _i = 0u; _i < {len}u; ++_i) {{");
				let _ = writeln!(
					body,
					"\t\t{elem_fn}(_b, {off_var} + (_i * {stride}u), val.d[_i]);"
				);
				let _ = writeln!(body, "\t}}");
			}
			TypeKind::Struct(fields, own) => {
				let eff_rule = if own.rule == LayoutRule::Natural {
					rule
				} else {
					own.rule
				};
				let eff_rm = row_major || own.row_major;
				let offsets = layout.offsets(
					fields,
					StructRule {
						rule: eff_rule,
						row_major: eff_rm,
					},
				);
				for (i, (fid, foff)) in cre.extra_get(fields).zip(offsets).enumerate() {
					if matches!(cre.get(fid).kind, TypeKind::Unit) {
						continue;
					}
					let ffn = self.store_fn(cre, types, inner_kind, fid, eff_rule, eff_rm)?;
					let _ = writeln!(body, "\t{ffn}(_b, {off_var} + {foff}u, val.f{i});");
				}
			}
			_ => {
				return Err(format!(
					"HLSL: cannot store type {:?} to buffer",
					cre.get(ty).kind
				));
			}
		}

		let _ = writeln!(self.decls, "void {fn_name}({sig_param}) {{\n{body}}}\n");
		Ok(fn_name)
	}
}
