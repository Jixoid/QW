// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::fmt::Write;
use qwc_lir::{self as mir, FloatKind, ImageDim, ImageFormat, TypeId, TypeKind};
use rustc_hash::FxHashMap;


#[derive(Default)]
pub struct HlslTypes {
	names: FxHashMap<TypeId, String>,
	struct_by_fields: FxHashMap<Vec<(usize, String)>, String>,
	array_by_key: FxHashMap<(String, u64), String>,
	pub decls: String,
	next_struct: u32,
	next_array: u32,
}

impl HlslTypes {
	pub fn new() -> Self {
		Self::default()
	}

	pub fn ty_name(&mut self, cre: &mir::Krate, ty: TypeId) -> Result<String, String> {
		if let Some(name) = self.names.get(&ty) {
			return Ok(name.clone());
		}

		let name = match cre.get(ty).kind {
			TypeKind::Unit => "uint".to_string(),
			TypeKind::Bool => "bool".to_string(),
			TypeKind::Int(bits, signed) => match (bits.get(), signed) {
				(64, true) => "int64_t".to_string(),
				(64, false) => "uint64_t".to_string(),
				(_, true) => "int".to_string(),
				(_, false) => "uint".to_string(),
			},
			TypeKind::Float(kind) => match kind {
				FloatKind::F16 => "min16float".to_string(),
				FloatKind::F32 => "float".to_string(),
				FloatKind::F64 => "double".to_string(),
				_ => return Err(format!("HLSL: unsupported float kind {kind:?}")),
			},
			TypeKind::Vector(elem, n) => {
				let s = self.ty_name(cre, elem)?;
				format!("{s}{n}")
			}
			TypeKind::Matrix { col, cols } => {
				let TypeKind::Vector(elem, rows) = cre.get(col).kind else {
					return Err("HLSL: matrix column must be a vector".to_string());
				};
				let s = self.ty_name(cre, elem)?;
				format!("{s}{rows}x{cols}")
			}
			TypeKind::Ptr { .. } => "uint64_t".to_string(),
			TypeKind::Struct(fields, _) => {
				let mut field_types: Vec<(usize, String)> = Vec::new();
				for (i, fid) in cre.extra_get(fields).enumerate() {
					if matches!(cre.get(fid).kind, TypeKind::Unit) {
						continue;
					}
					let fty = self.ty_name(cre, fid)?;
					field_types.push((i, fty));
				}
				if let Some(existing) = self.struct_by_fields.get(&field_types) {
					existing.clone()
				} else {
					let id = self.next_struct;
					self.next_struct += 1;
					let sname = format!("_qw_s{id}");
					let mut body = String::new();
					if field_types.is_empty() {
						let _ = writeln!(body, "\tuint _empty;");
					} else {
						for (i, fty) in &field_types {
							let _ = writeln!(body, "\t{fty} f{i};");
						}
					}
					let _ = writeln!(self.decls, "struct {sname} {{\n{body}}};\n");
					self.struct_by_fields.insert(field_types, sname.clone());
					sname
				}
			}
			TypeKind::Array(elem, len) => self.array_name(cre, elem, len)?,
			TypeKind::Image(desc) => {
				let texel = self.ty_name(cre, desc.texel)?;
				match (desc.dim, desc.format) {
					(ImageDim::D2, None) => format!("Texture2D<{texel}4>"),
					(ImageDim::D3, None) => format!("Texture3D<{texel}4>"),
					(ImageDim::Cube, None) => format!("TextureCube<{texel}4>"),
					(dim @ (ImageDim::D2 | ImageDim::D3), Some(fmt)) => {
						let t = match fmt {
							ImageFormat::Rgba8
							| ImageFormat::Rgba8Snorm
							| ImageFormat::Rgba16f
							| ImageFormat::Rgba32f => "float4",
							ImageFormat::R32f => "float",
							ImageFormat::R32ui => "uint",
							ImageFormat::R32i => "int",
						};
						let dims = if dim == ImageDim::D3 { 3 } else { 2 };
						format!("RWTexture{dims}D<{t}>")
					}
					(ImageDim::Cube, Some(_)) => {
						return Err("HLSL: storage cubemap is not supported".to_string());
					}
				}
			}
			TypeKind::Sampler => "SamplerState".to_string(),
			TypeKind::RuntimeArray(_) => return Err("HLSL: runtime array has no value type".to_string()),
			TypeKind::Slice(_) | TypeKind::Fun { .. } => {
				return Err("HLSL: unsupported type in shader".to_string());
			}
		};

		self.names.insert(ty, name.clone());
		Ok(name)
	}

	/// The struct that holds `len` values of the type `elem`.
	pub fn array_name(&mut self, cre: &mir::Krate, elem: TypeId, len: u64) -> Result<String, String> {
		let ety = self.ty_name(cre, elem)?;
		let count = len.max(1);
		let key = (ety.clone(), count);
		if let Some(existing) = self.array_by_key.get(&key) {
			return Ok(existing.clone());
		}
		let name = format!("_qw_a{}", self.next_array);
		self.next_array += 1;
		let _ = writeln!(self.decls, "struct {name} {{\n\t{ety} d[{count}];\n}};\n");
		self.array_by_key.insert(key, name.clone());
		Ok(name)
	}

	pub fn zero_expr(&mut self, cre: &mir::Krate, ty: TypeId) -> Result<String, String> {
		let t = self.ty_name(cre, ty)?;
		Ok(format!("({t})0"))
	}
}
