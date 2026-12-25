// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir::{self as mir, FloatKind, TypeId, TypeKind};
use rspirv::dr::Builder;
use rspirv::spirv::{Decoration, StorageClass, Word};
use qwc_target::GpuAddrSpace;
use rustc_hash::FxHashMap;


pub struct TypeLow {
	type_cache: FxHashMap<TypeId, Word>,
	ptr_cache: FxHashMap<(TypeId, StorageClass, mir::StructRule), Word>,
	/// The block around a runtime array, per element type and rule.
	block_cache: FxHashMap<(TypeId, mir::StructRule), Word>,
	int_words: FxHashMap<Word, (u32, bool)>,
	/// rspirv does not deduplicate constants; equal constants must share an id, or types built
	/// from them (array lengths) would differ.
	const_cache: FxHashMap<(Word, u64), Word>,
	bool_cache: FxHashMap<bool, Word>,
	explicit_cache: FxHashMap<(TypeId, mir::LayoutRule, bool), Word>,
	sampled_image_cache: FxHashMap<Word, Word>,
}

impl TypeLow {
	pub fn new() -> Self {
		Self {
			type_cache: FxHashMap::default(),
			ptr_cache: FxHashMap::default(),
			int_words: FxHashMap::default(),
			const_cache: FxHashMap::default(),
			bool_cache: FxHashMap::default(),
			explicit_cache: FxHashMap::default(),
			block_cache: FxHashMap::default(),
			sampled_image_cache: FxHashMap::default(),
		}
	}

	pub fn sampled_image_type(&mut self, b: &mut Builder, img_ty: Word) -> Word {
		*self
			.sampled_image_cache
			.entry(img_ty)
			.or_insert_with(|| b.type_sampled_image(img_ty))
	}

	/// A scalar constant of type `ty` with the given bits. `wide` selects a 64-bit literal
	pub fn constant(&mut self, b: &mut Builder, ty: Word, bits: u64, wide: bool) -> Word {
		*self.const_cache.entry((ty, bits)).or_insert_with(|| {
			if wide {
				b.constant_bit64(ty, bits)
			} else {
				b.constant_bit32(ty, bits as u32)
			}
		})
	}

	pub fn constant_bool(&mut self, b: &mut Builder, v: bool) -> Word {
		*self.bool_cache.entry(v).or_insert_with(|| {
			let bool_ty = b.type_bool();
			if v {
				b.constant_true(bool_ty)
			} else {
				b.constant_false(bool_ty)
			}
		})
	}

	pub fn array_type(
		&mut self,
		b: &mut Builder,
		cre: &mir::Krate,
		elem: TypeId,
		len: u64,
	) -> Result<Word, String> {
		let elem_w = self.low(b, cre, elem)?;
		let u32_ty = self.int_type(b, 32, false);
		let len_id = self.constant(b, u32_ty, len, false);
		Ok(b.type_array(elem_w, len_id))
	}

	pub fn int_type(&mut self, b: &mut Builder, width: u32, signed: bool) -> Word {
		let w = b.type_int(width, signed as u32);
		self.int_words.insert(w, (width, signed));
		w
	}

	/// Width and signedness of an integer type, if `ty` is one
	pub fn int_info(&self, ty: Word) -> Option<(u32, bool)> {
		self.int_words.get(&ty).copied()
	}

	pub fn low(&mut self, b: &mut Builder, cre: &mir::Krate, ty: TypeId) -> Result<Word, String> {
		if let Some(&w) = self.type_cache.get(&ty) {
			return Ok(w);
		}

		let it = cre.get(ty);
		let word = match it.kind {
			TypeKind::Unit => b.type_void(),
			TypeKind::Bool => b.type_bool(),
			TypeKind::Int(bits, signed) => self.int_type(b, bits.get(), signed),
			TypeKind::Float(fk) => match fk {
				FloatKind::F16 | FloatKind::BF16 => b.type_float(16, None),
				FloatKind::F32 => b.type_float(32, None),
				FloatKind::F64 => b.type_float(64, None),
				FloatKind::F128 => return Err("128-bit float is not supported in SPIR-V".to_string()),
			},
			TypeKind::Ptr { space, pointee } => {
				let sc = storage_class(space)?;
				let pointee = pointee.ok_or_else(|| {
					"SPIR-V: pointer without a pointee type (untyped pointers are not supported)".to_string()
				})?;
				self.pointer_type(b, cre, pointee, sc)?
			}
			TypeKind::Fun { args, ret } => {
				let ret_w = self.low(b, cre, ret)?;
				let mut arg_ws = Vec::new();
				for arg_id in cre.extra_get(args) {
					// `()` parameters have no value and are dropped.
					if !matches!(cre.get(arg_id).kind, TypeKind::Unit) {
						arg_ws.push(self.low(b, cre, arg_id)?);
					}
				}
				b.type_function(ret_w, arg_ws)
			}
			TypeKind::Struct(fields, _) => {
				let mut field_ws = Vec::new();
				for field_id in cre.extra_get(fields) {
					field_ws.push(self.low(b, cre, field_id)?);
				}
				b.type_struct(field_ws)
			}
			TypeKind::Array(elem, len) => self.array_type(b, cre, elem, len)?,
			TypeKind::Vector(elem, len) => {
				if !(2..=4).contains(&len) {
					return Err(format!(
						"SPIR-V: vectors must have 2 to 4 components, not {len}"
					));
				}
				let elem_w = self.low(b, cre, elem)?;
				b.type_vector(elem_w, len)
			}
			TypeKind::Matrix { col, cols } => {
				let float_col = matches!(
					cre.get(col).kind,
					TypeKind::Vector(e, _) if matches!(cre.get(e).kind, TypeKind::Float(_))
				);
				if !float_col || !(2..=4).contains(&cols) {
					return Err("SPIR-V: matrices need 2 to 4 float vector columns".to_string());
				}
				let col_w = self.low(b, cre, col)?;
				b.type_matrix(col_w, cols)
			}
			TypeKind::Slice(..) => {
				return Err("SPIR-V: slices are not supported yet".to_string());
			}
			// An array of descriptors has no layout
			TypeKind::RuntimeArray(elem) if Self::is_opaque(cre, elem) => {
				let elem = self.low(b, cre, elem)?;
				b.type_runtime_array(elem)
			}
			TypeKind::RuntimeArray(_) => self.explicit(b, cre, ty, mir::LayoutRule::Natural, false)?,
			TypeKind::Image(desc) => {
				use rspirv::spirv::{Dim, ImageFormat as F};
				let texel = self.low(b, cre, desc.texel)?;
				let dim = match desc.dim {
					mir::ImageDim::D2 => Dim::Dim2D,
					mir::ImageDim::D3 => Dim::Dim3D,
					mir::ImageDim::Cube => Dim::DimCube,
				};
				let (sampled, format) = match desc.format {
					None => (1, F::Unknown),
					Some(format) => (
						2,
						match format {
							mir::ImageFormat::Rgba8 => F::Rgba8,
							mir::ImageFormat::Rgba8Snorm => F::Rgba8Snorm,
							mir::ImageFormat::Rgba16f => F::Rgba16f,
							mir::ImageFormat::Rgba32f => F::Rgba32f,
							mir::ImageFormat::R32f => F::R32f,
							mir::ImageFormat::R32ui => F::R32ui,
							mir::ImageFormat::R32i => F::R32i,
						},
					),
				};
				b.type_image(texel, dim, 0, 0, 0, sampled, format, None)
			}
			TypeKind::Sampler => b.type_sampler(),
		};

		self.type_cache.insert(ty, word);
		Ok(word)
	}

	/// `ty` with explicit `Offset`, `ArrayStride` and `MatrixStride` decorations under `rule`, for
	/// memory the host shares. Structs and arrays get their own ids, apart from the plain ones.
	pub fn explicit(
		&mut self,
		b: &mut Builder,
		cre: &mir::Krate,
		ty: TypeId,
		rule: mir::LayoutRule,
		row_major: bool,
	) -> Result<Word, String> {
		if let Some(&w) = self.explicit_cache.get(&(ty, rule, row_major)) {
			return Ok(w);
		}
		let lay = mir::ExplicitLayout {
			cre,
			default: mir::LayoutRule::Std430,
		};
		// The plain type first: rspirv matches a later plain type to the first equal one, and
		// memory that is not shared must not have explicit layout
		if matches!(cre.get(ty).kind, TypeKind::Struct(..) | TypeKind::Array(..)) {
			self.low(b, cre, ty)?;
		}
		let word = match cre.get(ty).kind {
			TypeKind::Struct(rng, own) => {
				let rule = match own.rule {
					mir::LayoutRule::Natural => rule,
					own => own,
				};
				let row_major = row_major || own.row_major;
				let own = mir::StructRule { rule, row_major };
				let fields: Vec<TypeId> = cre.extra_get(rng).collect();
				let mut field_ws = Vec::with_capacity(fields.len());
				for &f in &fields {
					field_ws.push(self.explicit(b, cre, f, rule, row_major)?);
				}
				let id = b.id();
				let w = b.type_struct_id(Some(id), field_ws);
				for (idx, (&f, off)) in fields.iter().zip(lay.offsets(rng, own)).enumerate() {
					let idx = idx as u32;
					b.member_decorate(w, idx, Decoration::Offset, [(off as u32).into()]);
					Self::matrix_member(b, cre, w, idx, f, rule, row_major);
				}
				w
			}
			TypeKind::RuntimeArray(elem) => {
				let elem_w = self.explicit(b, cre, elem, rule, row_major)?;
				let id = b.id();
				let w = b.type_runtime_array_id(Some(id), elem_w);
				let stride = lay.array_stride(elem, rule, row_major) as u32;
				b.decorate(w, Decoration::ArrayStride, [stride.into()]);
				w
			}
			TypeKind::Array(elem, len) => {
				let elem_w = self.explicit(b, cre, elem, rule, row_major)?;
				let u32_ty = self.int_type(b, 32, false);
				let len_id = self.constant(b, u32_ty, len, false);
				let id = b.id();
				let w = b.type_array_id(Some(id), elem_w, len_id);
				let stride = lay.array_stride(elem, rule, row_major) as u32;
				b.decorate(w, Decoration::ArrayStride, [stride.into()]);
				w
			}
			_ => self.low(b, cre, ty)?,
		};
		self.explicit_cache.insert((ty, rule, row_major), word);
		Ok(word)
	}

	/// Whether memory in `sc` is laid out explicitly, shared with the host.
	/// A texture or sampler, which only descriptors hold.
	pub fn is_opaque(cre: &mir::Krate, ty: TypeId) -> bool {
		matches!(cre.get(ty).kind, TypeKind::Image(..) | TypeKind::Sampler)
	}

	pub fn is_explicit(sc: StorageClass) -> bool {
		matches!(
			sc,
			StorageClass::Uniform
				| StorageClass::StorageBuffer
				| StorageClass::PushConstant
				| StorageClass::PhysicalStorageBuffer
		)
	}

	/// The rule of a value that sits directly in `sc`: std140 for uniform buffers, std430 (or
	/// the struct's own) elsewhere.
	pub fn root_rule(sc: StorageClass) -> mir::StructRule {
		let rule = match sc {
			StorageClass::Uniform => mir::LayoutRule::Std140,
			_ => mir::LayoutRule::Natural,
		};
		mir::StructRule {
			rule,
			row_major: false,
		}
	}

	/// The rule of the members of `parent`, a value laid out by `rule`.
	pub fn inner_rule(cre: &mir::Krate, rule: mir::StructRule, parent: TypeId) -> mir::StructRule {
		match cre.get(parent).kind {
			TypeKind::Struct(_, own) => mir::StructRule {
				rule: match own.rule {
					mir::LayoutRule::Natural => rule.rule,
					own => own,
				},
				row_major: rule.row_major || own.row_major,
			},
			_ => rule,
		}
	}

	/// The explicitly laid out type `ty` has in the memory `mem`, where that differs from `ty`.
	pub fn explicit_of(
		&mut self,
		b: &mut Builder,
		cre: &mir::Krate,
		ty: TypeId,
		mem: crate::value_p::PtrInfo,
	) -> Result<Option<Word>, String> {
		if !Self::is_explicit(mem.sc)
			|| !matches!(cre.get(ty).kind, TypeKind::Struct(..) | TypeKind::Array(..))
		{
			return Ok(None);
		}
		let explicit = self.explicit(b, cre, ty, mem.rule.rule, mem.rule.row_major)?;
		// rspirv gives a plain type made after an equal explicit one the same id
		Ok((explicit != self.low(b, cre, ty)?).then_some(explicit))
	}

	pub fn pointer_type(
		&mut self,
		b: &mut Builder,
		cre: &mir::Krate,
		elem_ty: TypeId,
		sc: StorageClass,
	) -> Result<Word, String> {
		self.pointer_type_in(b, cre, elem_ty, sc, Self::root_rule(sc))
	}

	/// Whether `ty` is a matrix, or an array of them.
	pub fn holds_matrices(cre: &mir::Krate, ty: TypeId) -> bool {
		let mut inner = ty;
		while let TypeKind::Array(elem, _) | TypeKind::RuntimeArray(elem) = cre.get(inner).kind {
			inner = elem;
		}
		matches!(cre.get(inner).kind, TypeKind::Matrix { .. })
	}

	/// A pointer into `sc` to `elem_ty` laid out by `rule`.
	pub fn pointer_type_in(
		&mut self,
		b: &mut Builder,
		cre: &mir::Krate,
		elem_ty: TypeId,
		sc: StorageClass,
		rule: mir::StructRule,
	) -> Result<Word, String> {
		let rule = if Self::is_explicit(sc) {
			rule
		} else {
			mir::StructRule::NATURAL
		};
		if let Some(&w) = self.ptr_cache.get(&(elem_ty, sc, rule)) {
			return Ok(w);
		}
		let inner_w = match cre.get(elem_ty).kind {
			TypeKind::RuntimeArray(_) if Self::is_explicit(sc) => self.block(b, cre, elem_ty, rule)?,
			_ if Self::is_explicit(sc) => self.explicit(b, cre, elem_ty, rule.rule, rule.row_major)?,
			_ => self.low(b, cre, elem_ty)?,
		};
		let ptr_w = b.type_pointer(None, sc, inner_w);
		self.ptr_cache.insert((elem_ty, sc, rule), ptr_w);
		Ok(ptr_w)
	}

	/// The majorness and stride of the member `idx` of `w` when it holds matrices.
	fn matrix_member(
		b: &mut Builder,
		cre: &mir::Krate,
		w: Word,
		idx: u32,
		ty: TypeId,
		rule: mir::LayoutRule,
		row_major: bool,
	) {
		let mut inner = ty;
		while let TypeKind::Array(elem, _) | TypeKind::RuntimeArray(elem) = cre.get(inner).kind {
			inner = elem;
		}
		if matches!(cre.get(inner).kind, TypeKind::Matrix { .. }) {
			let lay = mir::ExplicitLayout {
				cre,
				default: mir::LayoutRule::Std430,
			};
			let major = if row_major {
				Decoration::RowMajor
			} else {
				Decoration::ColMajor
			};
			b.member_decorate(w, idx, major, []);
			let stride = lay.matrix_stride(inner, rule, row_major) as u32;
			b.member_decorate(w, idx, Decoration::MatrixStride, [stride.into()]);
		}
	}

	/// `struct { T }` for `ty`: what a buffer of a runtime array is.
	pub fn block(
		&mut self,
		b: &mut Builder,
		cre: &mir::Krate,
		ty: TypeId,
		rule: mir::StructRule,
	) -> Result<Word, String> {
		if let Some(&w) = self.block_cache.get(&(ty, rule)) {
			return Ok(w);
		}
		let ty_w = self.explicit(b, cre, ty, rule.rule, rule.row_major)?;
		let id = b.id();
		let w = b.type_struct_id(Some(id), [ty_w]);
		b.member_decorate(w, 0, Decoration::Offset, [0u32.into()]);
		Self::matrix_member(b, cre, w, 0, ty, rule.rule, rule.row_major);
		b.decorate(w, Decoration::Block, []);
		self.block_cache.insert((ty, rule), w);
		Ok(w)
	}
}


/// Maps a QW GPU address space to its SPIR-V storage class
pub fn storage_class(space: u16) -> Result<StorageClass, String> {
	let space = GpuAddrSpace::from_u16(space)
		.ok_or_else(|| format!("SPIR-V: unknown address space {space}"))?;

	Ok(match space {
		GpuAddrSpace::Function => StorageClass::Function,
		GpuAddrSpace::Private => StorageClass::Private,
		GpuAddrSpace::Uniform => StorageClass::Uniform,
		GpuAddrSpace::StorageBuffer => StorageClass::StorageBuffer,
		GpuAddrSpace::PushConstant => StorageClass::PushConstant,
		GpuAddrSpace::PhysicalStorageBuffer => StorageClass::PhysicalStorageBuffer,
		GpuAddrSpace::Input => StorageClass::Input,
		GpuAddrSpace::Output => StorageClass::Output,
		GpuAddrSpace::UniformConstant => StorageClass::UniformConstant,
		GpuAddrSpace::Workgroup => StorageClass::Workgroup,
	})
}
