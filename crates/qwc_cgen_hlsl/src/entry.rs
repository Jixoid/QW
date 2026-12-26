// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::fmt::Write;
use qwc_lir::{
	self as lir, AnyId, Builtin, ExplicitLayout, ImageDim, IoKind, LayoutRule, SymbId, SymbolKind,
	TypeId, TypeKind, id::NodeKind,
};
use qwc_target::GpuAddrSpace;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
	cfg::emit_cfg,
	inst::{DescriptorKind, FunCtx, HlslPtr, ModCtx, emit_const, struct_rule},
};


/// The words and functions of HLSL. An entry point with such a name would hide what the other code calls.
const HLSL_NAMES: &str = " abort abs acos all any asdouble asfloat asin asint asm asuint atan atan2 bool break buffer \
	case cbuffer ceil centroid clamp class clip compile const continue cos cosh countbits cross ddx ddy default \
	degrees determinant discard distance do dot double else enum exp exp2 export extern f16tof32 f32tof16 faceforward \
	false firstbithigh firstbitlow float floor fma fmod for frac frexp fwidth globallycoherent groupshared half if \
	in inline inout int interface isfinite isinf isnan ldexp length lerp line lineadj linear lit log log10 log2 mad \
	matrix max min modf msad4 mul namespace new noise nointerpolation noperspective normalize operator out packoffset \
	pass point pow precise printf private protected public radians rcp reflect refract register return reversebits \
	round row_major sample sampler saturate shared sign sin sincos sinh sizeof smoothstep snorm sqrt static step \
	string struct switch tan tanh tbuffer technique template texture this throw transpose triangle triangleadj true \
	trunc try typedef typename uint uniform union unorm unsigned using vector virtual void volatile while ";

fn entry_ident(name: &str) -> String {
	let taken = HLSL_NAMES.split_whitespace().any(|word| word == name);
	format!("{name}{}", if taken { "_" } else { "" })
}

fn sanitize_ident(s: &str) -> String {
	s.chars()
		.map(|c| {
			if c.is_ascii_alphanumeric() || c == '_' {
				c
			} else {
				'_'
			}
		})
		.collect()
}

pub fn emit_module(m: &mut ModCtx) -> Result<(), String> {
	let cre = m.cre;

	// 1. Collect symbol names & globals
	let mut fn_syms = Vec::new();
	for (idx, sym) in cre.symbols().enumerate() {
		let sym_id = SymbId::from_any(AnyId::new(idx as u32, NodeKind::Symb));
		let name = cre.sym_str(sym.name).to_string();
		if matches!(
			(sym.kind, sym.stat),
			(SymbolKind::Variable { .. }, lir::SymbolStat::Import)
		) {
			return Err(format!("HLSL: external variable `{name}` is not supported"));
		}
		match sym.kind {
			SymbolKind::Variable {
				value,
				ism: _,
				space,
			} => {
				let pointee = match cre.get(sym.ety).kind {
					TypeKind::Ptr {
						pointee: Some(p), ..
					} => p,
					_ => sym.ety,
				};
				let hlsl_ty = m.types.ty_name(cre, pointee)?;
				let gname = format!("_g{idx}_{}", sanitize_ident(&name));
				if space == GpuAddrSpace::Workgroup.as_u16() {
					let _ = writeln!(m.resource_decls, "groupshared {hlsl_ty} {gname};");
				} else if let Some(lir::Value::Const(c)) = value {
					let init = emit_const(m, c)?;
					let _ = writeln!(m.resource_decls, "static {hlsl_ty} {gname} = {init};");
				} else {
					let zero = m.types.zero_expr(cre, pointee)?;
					let _ = writeln!(m.resource_decls, "static {hlsl_ty} {gname} = {zero};");
				}
				m.globals.insert(sym_id, (gname, sym.ety, space));
			}
			SymbolKind::Function { .. } => {
				let is_entry = cre.entries().iter().any(|ep| ep.fun == sym_id);
				let hname = if is_entry {
					entry_ident(&name)
				} else {
					format!("_fn{idx}_{}", sanitize_ident(&name))
				};
				m.fn_names.insert(sym_id, hname);
				if !is_entry {
					fn_syms.push(sym_id);
				}
			}
			SymbolKind::Vmt { .. } => {}
		}
	}

	// 2. Emit non-entry helper functions
	for sym_id in fn_syms {
		emit_helper_fn(m, sym_id)?;
	}

	// 3. Emit entry points
	let mut declared_res: FxHashSet<(u32, u32, bool)> = FxHashSet::default();
	for ep in cre.entries() {
		emit_entry(m, ep, &mut declared_res)?;
	}

	Ok(())
}

/// The bindless array of descriptors that a parameter of type `ty` is. The heap it reads is global,
/// so a function does not take it as an argument.
pub fn descriptor_array(cre: &lir::Krate, ty: TypeId) -> Result<Option<HlslPtr>, String> {
	let TypeKind::Ptr {
		space,
		pointee: Some(pointee),
	} = cre.get(ty).kind
	else {
		return Ok(None);
	};
	let TypeKind::RuntimeArray(elem_ty) = cre.get(pointee).kind else {
		return Ok(None);
	};
	if space != GpuAddrSpace::UniformConstant.as_u16() {
		return Ok(None);
	}
	let kind = match cre.get(elem_ty).kind {
		TypeKind::Sampler => DescriptorKind::Sampler,
		TypeKind::Image(desc) => match (desc.dim, desc.format) {
			(ImageDim::D2, None) => DescriptorKind::Texture2D,
			(ImageDim::D3, None) => DescriptorKind::Texture3D,
			(ImageDim::Cube, None) => DescriptorKind::TextureCube,
			(ImageDim::D2, Some(_)) => DescriptorKind::RWTexture2D,
			(ImageDim::D3, Some(_)) => DescriptorKind::RWTexture3D,
			_ => return Err("HLSL: unsupported image descriptor array".to_string()),
		},
		_ => return Err("HLSL: unsupported UniformConstant array element".to_string()),
	};
	Ok(Some(HlslPtr::DescriptorArray {
		kind,
		elem_ty,
		index_expr: None,
	}))
}

fn emit_helper_fn(m: &mut ModCtx, sym_id: SymbId) -> Result<(), String> {
	let cre = m.cre;
	let sym = *cre.get(sym_id);
	let SymbolKind::Function { entry, blocks: _ } = sym.kind else {
		return Ok(());
	};
	if matches!(sym.stat, lir::SymbolStat::Import) {
		return Err(format!(
			"HLSL: external function `{}` is not supported (every function needs a body)",
			cre.sym_str(sym.name)
		));
	}
	let TypeKind::Fun { args, ret } = cre.get(sym.ety).kind else {
		return Err("HLSL: function symbol must have function type".to_string());
	};

	let fn_name = m.fn_names[&sym_id].clone();
	let ret_hlsl = if matches!(cre.get(ret).kind, TypeKind::Unit) {
		"void".to_string()
	} else {
		m.types.ty_name(cre, ret)?
	};

	let mut fctx = FunCtx::new(m.cre, sym_id, false);
	let mut param_decls = Vec::new();
	for (i, pty) in cre.extra_get(args).enumerate() {
		let pname = format!("_p{i}");
		if let Some(array) = descriptor_array(cre, pty)? {
			fctx.params.push((pname, pty));
			fctx.param_ptrs.insert(i as u32, array);
		} else if let TypeKind::Ptr {
			space,
			pointee: Some(pointee),
		} = cre.get(pty).kind
		{
			if space == GpuAddrSpace::PhysicalStorageBuffer.as_u16() {
				param_decls.push(format!("uint64_t {pname}"));
				fctx.params.push((pname.clone(), pty));
				let rule = struct_rule(cre, pointee);
				fctx.param_ptrs.insert(
					i as u32,
					HlslPtr::Bda {
						addr_expr: pname,
						pointee,
						rule: rule.rule,
						row_major: rule.row_major,
					},
				);
			} else {
				let p_hlsl = m.types.ty_name(cre, pointee)?;
				param_decls.push(format!("inout {p_hlsl} {pname}"));
				fctx.params.push((pname.clone(), pointee));
				fctx.param_ptrs.insert(
					i as u32,
					HlslPtr::Local {
						expr: pname,
						pointee,
					},
				);
			}
		} else {
			let p_hlsl = m.types.ty_name(cre, pty)?;
			param_decls.push(format!("{p_hlsl} {pname}"));
			fctx.params.push((pname, pty));
		}
	}

	let params_str = param_decls.join(", ");
	let _ = writeln!(m.helper_protos, "{ret_hlsl} {fn_name}({params_str});");

	let mut body = String::new();
	emit_cfg(m, &mut fctx, entry, None, None, false, &mut body, "\t")?;

	let _ = writeln!(
		m.helper_decls,
		"{ret_hlsl} {fn_name}({params_str}) {{\n{}{body}}}\n",
		fctx.locals_decl
	);
	Ok(())
}

fn emit_entry(
	m: &mut ModCtx,
	ep: &lir::EntryPoint,
	declared_res: &mut FxHashSet<(u32, u32, bool)>,
) -> Result<(), String> {
	let cre = m.cre;
	let sym = *cre.get(ep.fun);
	let SymbolKind::Function { entry, blocks } = sym.kind else {
		return Err("HLSL: entry point is not a function".to_string());
	};
	let TypeKind::Fun { args, .. } = cre.get(sym.ety).kind else {
		return Err("HLSL: entry point has no function type".to_string());
	};
	let ep_name = m.fn_names[&ep.fun].clone();
	let arg_tys: Vec<TypeId> = cre.extra_get(args).collect();

	let mut fctx = FunCtx::new(m.cre, ep.fun, true);
	fctx.entry_outputs = ep.outputs.clone();

	// Collect builtins used via ReadBuiltin anywhere in the entry point
	let mut used_builtins: Vec<(Builtin, TypeId)> = Vec::new();
	for b_id in cre.extra_get(blocks) {
		let b = cre.get(b_id);
		for i_id in cre.extra_get(b.insts) {
			if let lir::Expr::ReadBuiltin { builtin, kind } = cre.get(i_id).kind
				&& !matches!(
					builtin,
					Builtin::SubgroupSize | Builtin::SubgroupInvocationId
				)
				&& !used_builtins.iter().any(|(x, _)| *x == builtin)
			{
				used_builtins.push((builtin, kind));
			}
		}
	}

	// Build input struct / compute parameters
	let mut in_loc_fields: Vec<(u32, String)> = Vec::new();
	let mut in_builtin_fields: Vec<String> = Vec::new();
	let mut extra_params: Vec<String> = Vec::new();
	let mut builtin_in_field: FxHashMap<Builtin, String> = FxHashMap::default();

	for io in &ep.inputs {
		match io.kind {
			IoKind::PushConstant => {
				m.uses_push_const = true;
				let layout = ExplicitLayout {
					cre,
					default: LayoutRule::Scalar,
				};
				let (_, size) = layout.align_size(io.ty, LayoutRule::Scalar, false);
				m.push_const_size = m.push_const_size.max(size);

				let lir::IoSlot::Param(idx) = io.slot else {
					continue;
				};
				let rule = struct_rule(cre, io.ty);
				let load_fn = m.bda.load_fn(
					cre,
					&mut m.types,
					crate::bda::BufKind::PushConst,
					io.ty,
					rule.rule,
					rule.row_major,
				)?;
				let pc_ty = m.types.ty_name(cre, io.ty)?;
				let pc_var = format!("_pc{idx}");
				let _ = writeln!(fctx.locals_decl, "\t{pc_ty} {pc_var} = {load_fn}(0u);");
				ensure_param_slot(&mut fctx.params, idx, pc_var, io.ty);
				fctx.param_ptrs.insert(
					idx,
					HlslPtr::PushConst {
						off_expr: "0u".to_string(),
						pointee: io.ty,
						rule: rule.rule,
						row_major: rule.row_major,
					},
				);
			}
			IoKind::Resource {
				group,
				binding,
				writable,
			} => {
				let lir::IoSlot::Param(idx) = io.slot else {
					continue;
				};
				let pty = arg_tys.get(idx as usize).copied().unwrap_or(io.ty);
				if let TypeKind::Ptr {
					pointee: Some(pointee),
					..
				} = cre.get(pty).kind
				{
					if let Some(array) = descriptor_array(cre, pty)? {
						fctx.param_ptrs.insert(idx, array);
					} else {
						let var_name = format!(
							"_res_g{group}_b{binding}_{}",
							if writable { "u" } else { "t" }
						);
						if declared_res.insert((group, binding, writable)) {
							let (ty_kw, reg) = if writable {
								("RWByteAddressBuffer", "u")
							} else {
								("ByteAddressBuffer", "t")
							};
							let _ = writeln!(
								m.resource_decls,
								"{ty_kw} {var_name} : register({reg}{binding}, space{group});"
							);
						}
						let rule = struct_rule(cre, pointee);
						fctx.param_ptrs.insert(
							idx,
							HlslPtr::ResourceBuf {
								var_name,
								writable,
								off_expr: "0u".to_string(),
								pointee,
								rule: rule.rule,
								row_major: rule.row_major,
							},
						);
					}
				} else {
					let (reg, is_uav) = match cre.get(pty).kind {
						TypeKind::Sampler => ("s", false),
						TypeKind::Image(desc) if desc.format.is_some() => ("u", true),
						_ => ("t", false),
					};
					let var_name = format!("_res_g{group}_b{binding}_{reg}");
					if declared_res.insert((group, binding, is_uav)) {
						let hlsl_ty = m.types.ty_name(cre, pty)?;
						let _ = writeln!(
							m.resource_decls,
							"{hlsl_ty} {var_name} : register({reg}{binding}, space{group});"
						);
					}
					ensure_param_slot(&mut fctx.params, idx, var_name, pty);
				}
			}
			IoKind::Location(loc) => {
				let lir::IoSlot::Param(idx) = io.slot else {
					continue;
				};
				let pty = arg_tys.get(idx as usize).copied().unwrap_or(io.ty);
				let hlsl_ty = m.types.ty_name(cre, pty)?;
				let interp = match io.interp {
					lir::Interpolation::Flat => "nointerpolation ",
					lir::Interpolation::NoPerspective => "noperspective ",
					lir::Interpolation::Smooth => "",
				};
				let fname = format!("l{loc}");
				in_loc_fields.push((
					loc,
					format!("\t{interp}{hlsl_ty} {fname} : TEXCOORD{loc};\n"),
				));
				ensure_param_slot(&mut fctx.params, idx, format!("_in.{fname}"), pty);
			}
			IoKind::Builtin(b) => {
				let (hlsl_ty, sem) = builtin_semantic(b)?;
				let fname = format!("b_{b:?}");
				if ep.stage == lir::ShaderStage::Compute {
					extra_params.push(format!("{hlsl_ty} {fname} : {sem}"));
					fctx.builtins.insert(b, fname.clone());
					if let lir::IoSlot::Param(idx) = io.slot {
						ensure_param_slot(&mut fctx.params, idx, fname, io.ty);
					}
				} else {
					let expr = builtin_in_field
						.entry(b)
						.or_insert_with(|| {
							builtin_input_field(
								&mut m.needs_sm_6_8,
								&mut in_builtin_fields,
								ep.stage,
								b,
								hlsl_ty,
								sem,
							)
						})
						.clone();
					fctx.builtins.insert(b, expr.clone());
					if let lir::IoSlot::Param(idx) = io.slot {
						ensure_param_slot(&mut fctx.params, idx, expr, io.ty);
					}
				}
			}
		}
	}

	for (b, _ty) in used_builtins {
		if fctx.builtins.contains_key(&b) {
			continue;
		}
		let (hlsl_ty, sem) = builtin_semantic(b)?;
		let fname = format!("b_{b:?}");
		if ep.stage == lir::ShaderStage::Compute {
			extra_params.push(format!("{hlsl_ty} {fname} : {sem}"));
			fctx.builtins.insert(b, fname);
		} else {
			let expr = builtin_input_field(
				&mut m.needs_sm_6_8,
				&mut in_builtin_fields,
				ep.stage,
				b,
				hlsl_ty,
				sem,
			);
			fctx.builtins.insert(b, expr);
		}
	}

	// Build output struct (Vertex / Fragment)
	let out_struct_name = if ep.outputs.is_empty() {
		"void".to_string()
	} else {
		let mut out_loc_fields: Vec<(u32, String)> = Vec::new();
		let mut out_builtin_fields: Vec<String> = Vec::new();
		for io in &ep.outputs {
			let hlsl_ty = m.types.ty_name(cre, io.ty)?;
			let out_name = match io.slot {
				lir::IoSlot::RetField(idx) => format!("o{idx}"),
				_ => "o0".to_string(),
			};
			let precise = if io.invariant { "precise " } else { "" };
			let interp = match io.interp {
				lir::Interpolation::Flat => "nointerpolation ",
				lir::Interpolation::NoPerspective => "noperspective ",
				lir::Interpolation::Smooth => "",
			};
			match io.kind {
				IoKind::Location(loc) => {
					let sem = match ep.stage {
						lir::ShaderStage::Vertex => format!("TEXCOORD{loc}"),
						lir::ShaderStage::Fragment => format!("SV_Target{loc}"),
						lir::ShaderStage::Compute => {
							return Err("HLSL: compute cannot have location outputs".to_string());
						}
					};
					out_loc_fields.push((
						loc,
						format!("\t{precise}{interp}{hlsl_ty} {out_name} : {sem};\n"),
					));
				}
				IoKind::Builtin(b) => {
					let sem = builtin_semantic(b)?.1;
					out_builtin_fields.push(format!(
						"\t{precise}{interp}{hlsl_ty} {out_name} : {sem};\n"
					));
				}
				_ => return Err("HLSL: invalid output kind".to_string()),
			}
		}
		out_loc_fields.sort_by_key(|(loc, _)| *loc);
		let mut out_fields = String::new();
		for (_, line) in out_loc_fields {
			out_fields.push_str(&line);
		}
		for line in out_builtin_fields {
			out_fields.push_str(&line);
		}
		let sname = format!("_qw_Out_{ep_name}");
		let _ = writeln!(m.entry_decls, "struct {sname} {{\n{out_fields}}};\n");
		sname
	};

	let mut body = String::new();
	emit_cfg(m, &mut fctx, entry, None, None, false, &mut body, "\t")?;

	// Replace generic `_qw_Out` placeholder used in cfg::emit_return with entry-specific struct
	if !ep.outputs.is_empty() {
		body = body.replace("_qw_Out", &out_struct_name);
	}

	in_loc_fields.sort_by_key(|(loc, _)| *loc);
	let mut in_fields = String::new();
	for (_, line) in in_loc_fields {
		in_fields.push_str(&line);
	}
	for line in in_builtin_fields {
		in_fields.push_str(&line);
	}

	let sig_params = if ep.stage == lir::ShaderStage::Compute {
		extra_params.join(", ")
	} else if in_fields.is_empty() {
		String::new()
	} else {
		let in_struct = format!("_qw_In_{ep_name}");
		let _ = writeln!(m.entry_decls, "struct {in_struct} {{\n{in_fields}}};\n");
		format!("{in_struct} _in")
	};

	if ep.stage == lir::ShaderStage::Compute {
		let [x, y, z] = ep.workgroup;
		let _ = writeln!(m.entry_decls, "[numthreads({x}, {y}, {z})]");
	}
	let _ = writeln!(
		m.entry_decls,
		"{out_struct_name} {ep_name}({sig_params}) {{\n{}{body}}}\n",
		fctx.locals_decl
	);

	Ok(())
}

fn ensure_param_slot(params: &mut Vec<(String, TypeId)>, idx: u32, expr: String, ty: TypeId) {
	let i = idx as usize;
	if params.len() <= i {
		params.resize(i + 1, (String::new(), ty));
	}
	params[i] = (expr, ty);
}

/// Declares a builtin input field of a vertex/fragment entry and returns the expression that reads it.
///
/// D3D's `SV_VertexID` / `SV_InstanceID` exclude the draw's start vertex/instance, unlike SPIR-V's `VertexIndex` /
/// `InstanceIndex`, so vertex shaders add the SM 6.8 `SV_Start*Location` values to keep both targets equivalent.
fn builtin_input_field(
	needs_sm_6_8: &mut bool,
	fields: &mut Vec<String>,
	stage: lir::ShaderStage,
	b: Builtin,
	hlsl_ty: &str,
	sem: &str,
) -> String {
	let fname = format!("b_{b:?}");
	fields.push(format!("\t{hlsl_ty} {fname} : {sem};\n"));
	let start = match b {
		Builtin::VertexIndex => Some(("int", "SV_StartVertexLocation")),
		Builtin::InstanceIndex => Some(("uint", "SV_StartInstanceLocation")),
		_ => None,
	};
	match start {
		Some((start_ty, start_sem)) if stage == lir::ShaderStage::Vertex => {
			*needs_sm_6_8 = true;
			fields.push(format!("\t{start_ty} {fname}_start : {start_sem};\n"));
			format!("(_in.{fname} + uint(_in.{fname}_start))")
		}
		_ => format!("_in.{fname}"),
	}
}

fn builtin_semantic(b: Builtin) -> Result<(&'static str, &'static str), String> {
	Ok(match b {
		Builtin::Position => ("float4", "SV_Position"),
		Builtin::FragCoord => ("float4", "SV_Position"),
		Builtin::FrontFacing => ("bool", "SV_IsFrontFace"),
		Builtin::FragDepth => ("float", "SV_Depth"),
		Builtin::VertexIndex => ("uint", "SV_VertexID"),
		Builtin::InstanceIndex => ("uint", "SV_InstanceID"),
		Builtin::SampleIndex => ("uint", "SV_SampleIndex"),
		Builtin::PointSize => ("float", "PSIZE"),
		Builtin::GlobalInvocationId => ("uint3", "SV_DispatchThreadID"),
		Builtin::LocalInvocationId => ("uint3", "SV_GroupThreadID"),
		Builtin::LocalInvocationIndex => ("uint", "SV_GroupIndex"),
		Builtin::WorkgroupId => ("uint3", "SV_GroupID"),
		Builtin::NumWorkgroups => {
			return Err("HLSL: num_workgroups builtin is not directly supported in SM 6.6".to_string());
		}
		Builtin::SubgroupSize | Builtin::SubgroupInvocationId => {
			return Err(
				"HLSL: subgroup builtin must be read via WaveGetLaneCount/WaveGetLaneIndex".to_string(),
			);
		}
	})
}
