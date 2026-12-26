// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::num::NonZeroU32;

use qwc_diagnostic::{
	Message,
	Status::{self, Success},
	Summary,
	msg::THE_ADDRESS_SPACE_X_WAS_NOT_FOUND_IN_THIS_TARGET,
	ret_err,
};
use qwc_lir::{
	self as lir, FloatKind, Krate, Layout, LayoutInfo, Type, TypeId, TypeKind, id::PushOkApi,
};
use rustc_hash::FxHashMap;

use crate::layout::Layouter;


pub struct TypeInterner<'a> {
	pub layinfo: &'a LayoutInfo,

	ty_unit: TypeId,

	ty_bool: TypeId,

	// Ptr
	ty_ptr: FxHashMap<(u16, Option<TypeId>, lir::StructRule), TypeId>,
	ty_fatptr: FxHashMap<u16, TypeId>,
	ty_fatptrint: FxHashMap<u16, TypeId>,
	ty_runtime_array: FxHashMap<TypeId, TypeId>,

	/// Types known by their parts alone.
	ty_of: FxHashMap<TypeKind, TypeId>,
	ty_fun: FxHashMap<(Vec<TypeId>, TypeId), TypeId>,

	// Int (signed)
	ty_i8: TypeId,
	ty_i16: TypeId,
	ty_i32: TypeId,
	ty_i64: TypeId,
	ty_i128: TypeId,

	// Int (unsigned)
	ty_u8: TypeId,
	ty_u16: TypeId,
	ty_u32: TypeId,
	ty_u64: TypeId,
	ty_u128: TypeId,

	// Int (any other width)
	ty_int: FxHashMap<(u16, bool), TypeId>,

	// Float
	ty_f16: TypeId,
	ty_f32: TypeId,
	ty_f64: TypeId,
	ty_f128: TypeId,
}


impl<'a> TypeInterner<'a> {
	pub fn new(cre: &mut Krate, layinfo: &'a LayoutInfo) -> Self {
		Self {
			layinfo,

			ty_unit: Type {
				kind: TypeKind::Unit,
				layout: Layout::new_zst(),
			}
			.push(cre),

			ty_bool: Type {
				kind: TypeKind::Bool,
				layout: Layout::new_sst(1, 1),
			}
			.push(cre),

			ty_ptr: FxHashMap::default(),
			ty_fatptr: FxHashMap::default(),
			ty_fatptrint: FxHashMap::default(),
			ty_runtime_array: FxHashMap::default(),
			ty_of: FxHashMap::default(),
			ty_fun: FxHashMap::default(),

			// Int
			ty_i8: Type {
				kind: TypeKind::Int(const { NonZeroU32::new(8).unwrap() }, true),
				layout: *layinfo.int.get(&8).unwrap(),
			}
			.push(cre),
			ty_i16: Type {
				kind: TypeKind::Int(const { NonZeroU32::new(16).unwrap() }, true),
				layout: *layinfo.int.get(&16).unwrap(),
			}
			.push(cre),
			ty_i32: Type {
				kind: TypeKind::Int(const { NonZeroU32::new(32).unwrap() }, true),
				layout: *layinfo.int.get(&32).unwrap(),
			}
			.push(cre),
			ty_i64: Type {
				kind: TypeKind::Int(const { NonZeroU32::new(64).unwrap() }, true),
				layout: *layinfo.int.get(&64).unwrap(),
			}
			.push(cre),
			ty_i128: Type {
				kind: TypeKind::Int(const { NonZeroU32::new(128).unwrap() }, true),
				layout: *layinfo.int.get(&128).unwrap(),
			}
			.push(cre),

			// Int (unsigned)
			ty_u8: Type {
				kind: TypeKind::Int(const { NonZeroU32::new(8).unwrap() }, false),
				layout: *layinfo.int.get(&8).unwrap(),
			}
			.push(cre),
			ty_u16: Type {
				kind: TypeKind::Int(const { NonZeroU32::new(16).unwrap() }, false),
				layout: *layinfo.int.get(&16).unwrap(),
			}
			.push(cre),
			ty_u32: Type {
				kind: TypeKind::Int(const { NonZeroU32::new(32).unwrap() }, false),
				layout: *layinfo.int.get(&32).unwrap(),
			}
			.push(cre),
			ty_u64: Type {
				kind: TypeKind::Int(const { NonZeroU32::new(64).unwrap() }, false),
				layout: *layinfo.int.get(&64).unwrap(),
			}
			.push(cre),
			ty_u128: Type {
				kind: TypeKind::Int(const { NonZeroU32::new(128).unwrap() }, false),
				layout: *layinfo.int.get(&128).unwrap(),
			}
			.push(cre),

			ty_int: FxHashMap::default(),

			// Float
			ty_f16: Type {
				kind: TypeKind::Float(lir::FloatKind::F16),
				layout: *layinfo.float.get(&FloatKind::F16).unwrap(),
			}
			.push(cre),
			ty_f32: Type {
				kind: TypeKind::Float(lir::FloatKind::F32),
				layout: *layinfo.float.get(&FloatKind::F32).unwrap(),
			}
			.push(cre),
			ty_f64: Type {
				kind: TypeKind::Float(lir::FloatKind::F64),
				layout: *layinfo.float.get(&FloatKind::F64).unwrap(),
			}
			.push(cre),
			ty_f128: Type {
				kind: TypeKind::Float(lir::FloatKind::F128),
				layout: *layinfo.float.get(&FloatKind::F128).unwrap(),
			}
			.push(cre),
		}
	}


	// Primitive
	pub fn ty_unit(&self) -> TypeId {
		self.ty_unit
	}
	pub fn ty_bool(&self) -> TypeId {
		self.ty_bool
	}


	/// The array, vector, matrix, image or sampler `kind`.
	pub fn ty_of(&mut self, cre: &mut Krate, sum: &mut Summary, kind: TypeKind) -> Status<TypeId> {
		if let Some(&id) = self.ty_of.get(&kind) {
			return Success(id);
		}
		let layout = Layouter::layout(sum, &kind, self.layinfo, cre)?;
		let id = Type { kind, layout }.push(cre);
		self.ty_of.insert(kind, id);
		Success(id)
	}

	pub fn ty_fun(
		&mut self,
		cre: &mut Krate,
		sum: &mut Summary,
		args: &[TypeId],
		ret: TypeId,
	) -> Status<TypeId> {
		let key = (args.to_vec(), ret);
		if let Some(&id) = self.ty_fun.get(&key) {
			return Success(id);
		}
		let kind = TypeKind::Fun {
			args: cre.extra(args),
			ret,
		};
		let layout = Layouter::layout(sum, &kind, self.layinfo, cre)?;
		let id = Type { kind, layout }.push(cre);
		self.ty_fun.insert(key, id);
		Success(id)
	}


	// Ptr(s)
	pub fn ty_ptr(&mut self, cre: &mut Krate, sum: &mut Summary, addrspace: u16) -> Status<TypeId> {
		self.ty_ptr_to(cre, sum, addrspace, None)
	}

	pub fn ty_ptr_to(
		&mut self,
		cre: &mut Krate,
		sum: &mut Summary,
		addrspace: u16,
		pointee: Option<TypeId>,
	) -> Status<TypeId> {
		let rule = match pointee {
			Some(to) => lir::ExplicitLayout { cre }.root(addrspace, to),
			None => lir::StructRule::NATURAL,
		};
		self.ty_ptr_in(cre, sum, addrspace, pointee, rule)
	}

	/// A pointer to memory laid out by `rule`.
	pub fn ty_ptr_in(
		&mut self,
		cre: &mut Krate,
		sum: &mut Summary,
		addrspace: u16,
		pointee: Option<TypeId>,
		rule: lir::StructRule,
	) -> Status<TypeId> {
		use std::collections::hash_map::Entry::*;
		match self.ty_ptr.entry((addrspace, pointee, rule)) {
			Occupied(entry) => Success(*entry.get()),

			Vacant(entry) => {
				let layout = self.layinfo.ptr.get(&addrspace);

				let Some(&layout) = layout else {
					ret_err!(
						sum,
						Message::error_nopos(
							THE_ADDRESS_SPACE_X_WAS_NOT_FOUND_IN_THIS_TARGET.args(&[&addrspace.to_string()])
						)
					)
				};

				let id = Type {
					kind: TypeKind::Ptr {
						space: addrspace,
						pointee,
						rule,
					},
					layout,
				}
				.push(cre);

				entry.insert(id);
				Success(id)
			}
		}
	}

	pub fn ty_fatptr(
		&mut self,
		cre: &mut Krate,
		sum: &mut Summary,
		addrspace: u16,
	) -> Status<TypeId> {
		let ty_ptr = self.ty_ptr(cre, sum, addrspace)?;

		use std::collections::hash_map::Entry::*;
		match self.ty_fatptr.entry(addrspace) {
			Occupied(entry) => Success(*entry.get()),

			Vacant(entry) => {
				let id = {
					let kind = TypeKind::Struct(cre.extra(&[ty_ptr, ty_ptr]), qwc_lir::StructRule::NATURAL);
					let layout = Layouter::layout(sum, &kind, self.layinfo, cre)?;

					Type { kind, layout }.push(cre)
				};

				entry.insert(id);
				Success(id)
			}
		}
	}

	pub fn ty_runtime_array(&mut self, cre: &mut Krate, elem: TypeId) -> TypeId {
		*self.ty_runtime_array.entry(elem).or_insert_with(|| {
			Type {
				kind: TypeKind::RuntimeArray(elem),
				layout: qwc_lir::Layout::new_dsat(),
			}
			.push(cre)
		})
	}

	pub fn ty_fatptrint(
		&mut self,
		cre: &mut Krate,
		sum: &mut Summary,
		addrspace: u16,
	) -> Status<TypeId> {
		let ty_ptr = self.ty_ptr(cre, sum, addrspace)?;
		let ty_int = self.ty_arch_uint();

		use std::collections::hash_map::Entry::*;
		match self.ty_fatptrint.entry(addrspace) {
			Occupied(entry) => Success(*entry.get()),

			Vacant(entry) => {
				let id = {
					let kind = TypeKind::Struct(cre.extra(&[ty_ptr, ty_int]), qwc_lir::StructRule::NATURAL);
					let layout = Layouter::layout(sum, &kind, self.layinfo, cre)?;

					Type { kind, layout }.push(cre)
				};

				entry.insert(id);
				Success(id)
			}
		}
	}


	// Int
	/// The integer of `bits` bits. A width that is no power of two takes the size and alignment of
	/// the next one, as in LLVM.
	pub fn ty_int(&mut self, cre: &mut Krate, bits: u16, signed: bool) -> TypeId {
		match (bits, signed) {
			(8, true) => self.ty_i8,
			(16, true) => self.ty_i16,
			(32, true) => self.ty_i32,
			(64, true) => self.ty_i64,
			(128, true) => self.ty_i128,
			(8, false) => self.ty_u8,
			(16, false) => self.ty_u16,
			(32, false) => self.ty_u32,
			(64, false) => self.ty_u64,
			(128, false) => self.ty_u128,
			_ => {
				let layout = self.layinfo.int[&bits.max(8).next_power_of_two()];
				*self.ty_int.entry((bits, signed)).or_insert_with(|| {
					Type {
						kind: TypeKind::Int(NonZeroU32::new(bits as u32).unwrap(), signed),
						layout,
					}
					.push(cre)
				})
			}
		}
	}

	pub fn ty_arch_int(&self) -> TypeId {
		match self.layinfo.nint.unwrap() {
			8 => self.ty_i8,
			16 => self.ty_i16,
			32 => self.ty_i32,
			64 => self.ty_i64,
			_ => panic!(),
		}
	}

	pub fn ty_arch_uint(&self) -> TypeId {
		match self.layinfo.nint.unwrap() {
			8 => self.ty_u8,
			16 => self.ty_u16,
			32 => self.ty_u32,
			64 => self.ty_u64,
			_ => panic!(),
		}
	}

	pub fn ty_i32(&self) -> TypeId {
		self.ty_i32
	}

	pub fn ty_u8(&self) -> TypeId {
		self.ty_u8
	}
	pub fn ty_u16(&self) -> TypeId {
		self.ty_u16
	}
	pub fn ty_u32(&self) -> TypeId {
		self.ty_u32
	}
	pub fn ty_u64(&self) -> TypeId {
		self.ty_u64
	}
	pub fn ty_u128(&self) -> TypeId {
		self.ty_u128
	}

	// Float
	pub fn ty_f16(&self) -> TypeId {
		self.ty_f16
	}
	pub fn ty_f32(&self) -> TypeId {
		self.ty_f32
	}
	pub fn ty_f64(&self) -> TypeId {
		self.ty_f64
	}
	pub fn ty_f128(&self) -> TypeId {
		self.ty_f128
	}
}
