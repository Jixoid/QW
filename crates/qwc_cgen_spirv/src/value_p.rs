// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir::{self as mir, Const, TypeKind, Value};
use rspirv::dr::Builder;
use rspirv::spirv::{Capability, StorageClass, Word};
use rustc_apfloat::Float;
use rustc_hash::FxHashMap;

use crate::type_p::TypeLow;


#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct PtrInfo {
	pub pointee: mir::TypeId,
	pub sc: StorageClass,
	/// The layout rule of the memory it points into, where that is laid out explicitly.
	pub rule: mir::StructRule,
}

impl PtrInfo {
	pub fn new(pointee: mir::TypeId, sc: StorageClass) -> Self {
		Self {
			pointee,
			sc,
			rule: crate::type_p::TypeLow::root_rule(sc),
		}
	}
}


pub struct ModCtx {
	pub symbols: FxHashMap<mir::SymbId, Word>,
	pub globals: FxHashMap<mir::SymbId, PtrInfo>,
	pub interface: Vec<Word>,
	/// The `Input` variable of each built-in, shared by every function and entry point that reads it.
	pub builtins: FxHashMap<mir::Builtin, Word>,
	/// Capabilities the module needs besides the ones its types imply.
	pub capabilities: Vec<Capability>,
	/// Functions emitted in place of each call; see `InlineLow`.
	pub inline: rustc_hash::FxHashSet<mir::SymbId>,
	/// The pipeline variables of each entry point.
	pub entries: FxHashMap<mir::SymbId, crate::entry_p::EntryIo>,
	/// Struct types already decorated `Block`.
	pub blocks: rustc_hash::FxHashSet<Word>,
	glsl: Option<Word>,
}

impl ModCtx {
	pub fn new() -> Self {
		Self {
			symbols: FxHashMap::default(),
			globals: FxHashMap::default(),
			interface: Vec::new(),
			builtins: FxHashMap::default(),
			capabilities: Vec::new(),
			blocks: Default::default(),
			entries: FxHashMap::default(),
			inline: Default::default(),
			glsl: None,
		}
	}

	pub fn capability(&mut self, cap: Capability) {
		if !self.capabilities.contains(&cap) {
			self.capabilities.push(cap);
		}
	}

	/// The `GLSL.std.450` extended instruction set, imported on first use
	pub fn glsl(&mut self, b: &mut Builder) -> Word {
		*self
			.glsl
			.get_or_insert_with(|| b.ext_inst_import("GLSL.std.450"))
	}
}


pub struct FunCtx {
	pub ssa_map: FxHashMap<mir::SSA, Word>,
	pub ssa_ty: FxHashMap<mir::SSA, Word>,
	pub ssa_ptr: FxHashMap<mir::SSA, PtrInfo>,
	pub param_map: Vec<Word>,
	pub param_ty: Vec<Word>,
	pub param_ptr: Vec<Option<PtrInfo>>,
	pub ret_ty: Option<mir::TypeId>,
	/// Slots of textures and samplers, which cannot be in memory: the value stored in each.
	pub opaque: FxHashMap<mir::SSA, Option<Word>>,
	/// Values that may differ between invocations, and what they index or load.
	pub nonuniform: rustc_hash::FxHashSet<Word>,
	/// The variables of each function inlined here, while it is not being inlined.
	pub inlined: FxHashMap<mir::SymbId, FunCtx>,
	/// In an entry point: `return` writes its outputs and returns nothing.
	pub entry: Option<mir::SymbId>,
}

impl FunCtx {
	pub fn new(ret_ty: Option<mir::TypeId>) -> Self {
		Self {
			ssa_map: FxHashMap::default(),
			ssa_ty: FxHashMap::default(),
			ssa_ptr: FxHashMap::default(),
			param_map: Vec::new(),
			param_ty: Vec::new(),
			param_ptr: Vec::new(),
			ret_ty,
			opaque: FxHashMap::default(),
			nonuniform: Default::default(),
			inlined: FxHashMap::default(),
			entry: None,
		}
	}

	pub fn ptr_info(&self, m: &ModCtx, val: &Value) -> Option<PtrInfo> {
		match val {
			Value::SSA(ssa) => self.ssa_ptr.get(ssa).copied(),
			Value::Param(idx) => self.param_ptr.get(*idx as usize).copied().flatten(),
			Value::GlobalRef(sym) => m.globals.get(sym).copied(),
			Value::Const(..) => None,
		}
	}

	/// The SPIR-V type of a value, when it is known without a hint
	pub fn value_ty(&self, val: &Value) -> Option<Word> {
		match val {
			Value::SSA(ssa) => self.ssa_ty.get(ssa).copied(),
			Value::Param(idx) => self.param_ty.get(*idx as usize).copied(),
			Value::GlobalRef(..) | Value::Const(..) => None,
		}
	}
}


pub struct ValueLow;

impl ValueLow {
	pub fn low(
		b: &mut Builder,
		cre: &mir::Krate,
		ty_low: &mut TypeLow,
		m: &ModCtx,
		fctx: &FunCtx,
		val: &Value,
		hint_ty: Option<mir::TypeId>,
	) -> Result<Word, String> {
		match val {
			Value::SSA(ssa) => fctx
				.ssa_map
				.get(ssa)
				.copied()
				.ok_or_else(|| format!("SPIR-V: undefined SSA variable %{}", ssa.get())),
			Value::Param(idx) => fctx
				.param_map
				.get(*idx as usize)
				.copied()
				.ok_or_else(|| format!("SPIR-V: undefined parameter index {}", idx)),
			Value::GlobalRef(sym_id) => m.symbols.get(sym_id).copied().ok_or_else(|| {
				format!(
					"SPIR-V: undefined global reference for symbol ID {:?}",
					sym_id
				)
			}),
			Value::Const(c) => Self::low_const(b, cre, ty_low, c, hint_ty),
		}
	}

	pub fn low_const(
		b: &mut Builder,
		cre: &mir::Krate,
		ty_low: &mut TypeLow,
		c: &Const,
		hint_ty: Option<mir::TypeId>,
	) -> Result<Word, String> {
		// Integer constants take the width and signedness of the hinted type.
		let int_ty =
			|b: &mut Builder, ty_low: &mut TypeLow, bits: u32| -> Result<(Word, u32, bool), String> {
				match hint_ty.map(|t| cre.get(t).kind) {
					Some(TypeKind::Int(w, signed)) => {
						Ok((ty_low.low(b, cre, hint_ty.unwrap())?, w.get(), signed))
					}
					_ => Ok((ty_low.int_type(b, bits, true), bits, true)),
				}
			};

		match c {
			Const::Unit => Err("SPIR-V: a `()` value cannot be materialized".to_string()),

			Const::Bool(v) => Ok(ty_low.constant_bool(b, *v)),

			Const::I8(v) => {
				let (ty, w, s) = int_ty(b, ty_low, 8)?;
				Ok(int_constant(b, ty_low, ty, w, s, *v as u64))
			}
			Const::I16(v) => {
				let (ty, w, s) = int_ty(b, ty_low, 16)?;
				Ok(int_constant(b, ty_low, ty, w, s, *v as u64))
			}
			Const::I32(v) => {
				let (ty, w, s) = int_ty(b, ty_low, 32)?;
				Ok(int_constant(b, ty_low, ty, w, s, *v as u64))
			}
			Const::I64(v) => {
				let (ty, w, s) = int_ty(b, ty_low, 64)?;
				Ok(int_constant(b, ty_low, ty, w, s, *v))
			}
			Const::I128(_) => Err("SPIR-V does not support 128-bit integers".to_string()),

			Const::F16(v) => {
				let ty = float_ty(b, cre, ty_low, hint_ty, 16)?;
				Ok(ty_low.constant(b, ty, v.to_bits() as u64, false))
			}
			Const::F32(v) => {
				let ty = float_ty(b, cre, ty_low, hint_ty, 32)?;
				Ok(ty_low.constant(b, ty, v.to_bits() as u64, false))
			}
			Const::F64(v) => {
				let ty = float_ty(b, cre, ty_low, hint_ty, 64)?;
				Ok(ty_low.constant(b, ty, v.to_bits() as u64, true))
			}
			Const::F128(_) => Err("SPIR-V does not support 128-bit floats".to_string()),

			// `kind` is the element type.
			Const::Array { kind: elem, rng } => {
				let elem = *elem;
				let mut parts = Vec::new();
				for id in cre.extra_get(*rng) {
					let Value::Const(c) = cre.get(id) else {
						return Err("SPIR-V: array constant with a non-constant element".to_string());
					};
					parts.push(Self::low_const(b, cre, ty_low, c, Some(elem))?);
				}
				let ty = ty_low.array_type(b, cre, elem, parts.len() as u64)?;
				Ok(b.constant_composite(ty, parts))
			}

			Const::Struct { kind, rng } => {
				let fields: Vec<_> = match cre.get(*kind).kind {
					TypeKind::Struct(fields, _) => cre.extra_get(fields).collect(),
					TypeKind::Vector(elem, len) => vec![elem; len as usize],
					TypeKind::Matrix { col, cols } => vec![col; cols as usize],
					_ => return Err("SPIR-V: struct constant without a struct type".to_string()),
				};
				let mut parts = Vec::new();
				for (field, id) in fields.into_iter().zip(cre.extra_get(*rng)) {
					let Value::Const(c) = cre.get(id) else {
						return Err("SPIR-V: struct constant with a non-constant field".to_string());
					};
					parts.push(Self::low_const(b, cre, ty_low, c, Some(field))?);
				}
				let ty = ty_low.low(b, cre, *kind)?;
				Ok(b.constant_composite(ty, parts))
			}

			Const::Str(_) => Err("SPIR-V does not support string literals".to_string()),
		}
	}
}


fn float_ty(
	b: &mut Builder,
	cre: &mir::Krate,
	ty_low: &mut TypeLow,
	hint_ty: Option<mir::TypeId>,
	bits: u32,
) -> Result<Word, String> {
	match hint_ty {
		Some(t) if matches!(cre.get(t).kind, TypeKind::Float(..)) => ty_low.low(b, cre, t),
		_ => Ok(b.type_float(bits, None)),
	}
}

/// Emits an integer constant. Literals narrower than 32 bits are sign-extended for signed types
/// and zero-extended for unsigned types, as SPIR-V requires.
fn int_constant(
	b: &mut Builder,
	ty_low: &mut TypeLow,
	ty: Word,
	width: u32,
	signed: bool,
	raw: u64,
) -> Word {
	let value = if width >= 64 {
		raw
	} else {
		let mask = (1u64 << width) - 1;
		let v = raw & mask;
		if signed && (v >> (width - 1)) & 1 == 1 {
			v | !mask
		} else {
			v
		}
	};

	let bits = if width > 32 {
		value
	} else {
		value & 0xFFFF_FFFF
	};
	ty_low.constant(b, ty, bits, width > 32)
}
