// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::num::NonZeroU32;

use lasso::{Key, Rodeo, Spur};
use qwc_serial_macro::{Decode, Encode};


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
#[serial(map)]
pub struct Sid(NonZeroU32);


impl Sid {
	pub fn as_u32(self) -> u32 {
		self.0.get()
	}
}

impl From<NonZeroU32> for Sid {
	fn from(value: NonZeroU32) -> Self {
		Self(value)
	}
}


#[derive(Clone)]
pub struct StrInterner {
	rodeo: Rodeo,

	sid_core: Sid,
	sid_types: Sid,

	sid_bool: Sid,

	sid_usize: Sid,
	sid_isize: Sid,

	sid_import: Sid,
	sid_export: Sid,
	sid_entry: Sid,
	sid_c: Sid,
	sid_mangling: Sid,
	sid_bare: Sid,
	sid_qw: Sid,
	sid_shader: Sid,
	sid_vertex: Sid,
	sid_fragment: Sid,
	sid_compute: Sid,
	sid_lang: Sid,

	sid_self: Sid,
	sid_self_type: Sid,

	sid_add: Sid,
	sid_sub: Sid,
	sid_mul: Sid,
	sid_div: Sid,
	sid_rem: Sid,

	sid_saturating_add: Sid,
	sid_saturating_sub: Sid,
	sid_saturating_mul: Sid,

	sid_add_assign: Sid,
	sid_sub_assign: Sid,
	sid_mul_assign: Sid,
	sid_div_assign: Sid,
	sid_rem_assign: Sid,

	sid_neg: Sid,
	sid_not: Sid,
	sid_deref: Sid,
	sid_next: Sid,
	sid_into_iter: Sid,
	sid_index: Sid,
	sid_call: Sid,

	sid_eq: Sid,
	sid_ne: Sid,
	sid_ordering: Sid,
	sid_less: Sid,
	sid_equal: Sid,
	sid_greater: Sid,

	sid_partial_ord: Sid,
	sid_ord: Sid,
	sid_partial_cmp: Sid,
	sid_cmp: Sid,
	sid_lt: Sid,
	sid_le: Sid,
	sid_gt: Sid,
	sid_ge: Sid,

	sid_space: Sid,
	sid_derive: Sid,

	sid_bitand: Sid,
	sid_bitor: Sid,
	sid_bitxor: Sid,
	sid_shl: Sid,
	sid_shr: Sid,
	sid_bitand_assign: Sid,
	sid_bitor_assign: Sid,
	sid_bitxor_assign: Sid,
	sid_shl_assign: Sid,
	sid_shr_assign: Sid,
}

impl StrInterner {
	#[inline]
	pub fn sid(&mut self, s: &str) -> Sid {
		let spur = self.rodeo.get_or_intern(s);
		Sid::from(spur.into_inner())
	}

	#[inline]
	pub fn get(&self, s: &str) -> Option<Sid> {
		self.rodeo.get(s).map(|s| Sid::from(s.into_inner()))
	}

	#[inline]
	pub fn str(&self, sid: Sid) -> &str {
		let spur = Spur::try_from_usize(sid.0.get() as usize - 1).unwrap();
		self.rodeo.resolve(&spur)
	}


	pub fn sid_core(&self) -> Sid {
		self.sid_core
	}
	pub fn sid_types(&self) -> Sid {
		self.sid_types
	}

	pub fn sid_bool(&self) -> Sid {
		self.sid_bool
	}

	pub fn sid_usize(&self) -> Sid {
		self.sid_usize
	}
	pub fn sid_isize(&self) -> Sid {
		self.sid_isize
	}

	pub fn sid_import(&self) -> Sid {
		self.sid_import
	}
	pub fn sid_export(&self) -> Sid {
		self.sid_export
	}
	pub fn sid_entry(&self) -> Sid {
		self.sid_entry
	}
	pub fn sid_c(&self) -> Sid {
		self.sid_c
	}
	pub fn sid_mangling(&self) -> Sid {
		self.sid_mangling
	}
	pub fn sid_bare(&self) -> Sid {
		self.sid_bare
	}
	pub fn sid_qw(&self) -> Sid {
		self.sid_qw
	}
	pub fn sid_shader(&self) -> Sid {
		self.sid_shader
	}
	pub fn sid_vertex(&self) -> Sid {
		self.sid_vertex
	}
	pub fn sid_fragment(&self) -> Sid {
		self.sid_fragment
	}
	pub fn sid_compute(&self) -> Sid {
		self.sid_compute
	}

	pub fn sid_lang(&self) -> Sid {
		self.sid_lang
	}
	pub fn sid_self(&self) -> Sid {
		self.sid_self
	}
	/// `Self`
	pub fn sid_self_type(&self) -> Sid {
		self.sid_self_type
	}

	pub fn sid_add(&self) -> Sid {
		self.sid_add
	}
	pub fn sid_sub(&self) -> Sid {
		self.sid_sub
	}
	pub fn sid_mul(&self) -> Sid {
		self.sid_mul
	}
	pub fn sid_div(&self) -> Sid {
		self.sid_div
	}
	pub fn sid_rem(&self) -> Sid {
		self.sid_rem
	}

	pub fn sid_saturating_add(&self) -> Sid {
		self.sid_saturating_add
	}
	pub fn sid_saturating_sub(&self) -> Sid {
		self.sid_saturating_sub
	}
	pub fn sid_saturating_mul(&self) -> Sid {
		self.sid_saturating_mul
	}

	pub fn sid_add_assign(&self) -> Sid {
		self.sid_add_assign
	}
	pub fn sid_sub_assign(&self) -> Sid {
		self.sid_sub_assign
	}
	pub fn sid_mul_assign(&self) -> Sid {
		self.sid_mul_assign
	}
	pub fn sid_div_assign(&self) -> Sid {
		self.sid_div_assign
	}
	pub fn sid_rem_assign(&self) -> Sid {
		self.sid_rem_assign
	}

	pub fn sid_neg(&self) -> Sid {
		self.sid_neg
	}
	pub fn sid_not(&self) -> Sid {
		self.sid_not
	}
	pub fn sid_deref(&self) -> Sid {
		self.sid_deref
	}
	pub fn sid_next(&self) -> Sid {
		self.sid_next
	}
	pub fn sid_into_iter(&self) -> Sid {
		self.sid_into_iter
	}
	pub fn sid_index(&self) -> Sid {
		self.sid_index
	}
	pub fn sid_call(&self) -> Sid {
		self.sid_call
	}

	pub fn sid_eq(&self) -> Sid {
		self.sid_eq
	}
	pub fn sid_ne(&self) -> Sid {
		self.sid_ne
	}
	pub fn sid_ordering(&self) -> Sid {
		self.sid_ordering
	}
	pub fn sid_less(&self) -> Sid {
		self.sid_less
	}
	pub fn sid_equal(&self) -> Sid {
		self.sid_equal
	}
	pub fn sid_greater(&self) -> Sid {
		self.sid_greater
	}

	pub fn sid_partial_ord(&self) -> Sid {
		self.sid_partial_ord
	}
	pub fn sid_ord(&self) -> Sid {
		self.sid_ord
	}
	pub fn sid_partial_cmp(&self) -> Sid {
		self.sid_partial_cmp
	}
	pub fn sid_cmp(&self) -> Sid {
		self.sid_cmp
	}
	pub fn sid_lt(&self) -> Sid {
		self.sid_lt
	}
	pub fn sid_le(&self) -> Sid {
		self.sid_le
	}
	pub fn sid_gt(&self) -> Sid {
		self.sid_gt
	}
	pub fn sid_ge(&self) -> Sid {
		self.sid_ge
	}
	/// The name of a hidden address-space parameter.
	pub fn sid_space(&self) -> Sid {
		self.sid_space
	}
	pub fn sid_derive(&self) -> Sid {
		self.sid_derive
	}
	pub fn sid_bitand(&self) -> Sid {
		self.sid_bitand
	}
	pub fn sid_bitor(&self) -> Sid {
		self.sid_bitor
	}
	pub fn sid_bitxor(&self) -> Sid {
		self.sid_bitxor
	}
	pub fn sid_shl(&self) -> Sid {
		self.sid_shl
	}
	pub fn sid_shr(&self) -> Sid {
		self.sid_shr
	}
	pub fn sid_bitand_assign(&self) -> Sid {
		self.sid_bitand_assign
	}
	pub fn sid_bitor_assign(&self) -> Sid {
		self.sid_bitor_assign
	}
	pub fn sid_bitxor_assign(&self) -> Sid {
		self.sid_bitxor_assign
	}
	pub fn sid_shl_assign(&self) -> Sid {
		self.sid_shl_assign
	}
	pub fn sid_shr_assign(&self) -> Sid {
		self.sid_shr_assign
	}
}

impl Default for StrInterner {
	fn default() -> Self {
		let mut rodeo = Rodeo::default();

		Self {
			sid_core: Sid::from(rodeo.get_or_intern_static("core").into_inner()),
			sid_types: Sid::from(rodeo.get_or_intern_static("types").into_inner()),

			sid_bool: Sid::from(rodeo.get_or_intern_static("bool").into_inner()),

			sid_usize: Sid::from(rodeo.get_or_intern_static("usize").into_inner()),
			sid_isize: Sid::from(rodeo.get_or_intern_static("isize").into_inner()),

			sid_import: Sid::from(rodeo.get_or_intern_static("import").into_inner()),
			sid_export: Sid::from(rodeo.get_or_intern_static("export").into_inner()),
			sid_entry: Sid::from(rodeo.get_or_intern_static("entry").into_inner()),
			sid_c: Sid::from(rodeo.get_or_intern_static("C").into_inner()),
			sid_mangling: Sid::from(rodeo.get_or_intern_static("mangling").into_inner()),
			sid_bare: Sid::from(rodeo.get_or_intern_static("bare").into_inner()),
			sid_qw: Sid::from(rodeo.get_or_intern_static("qw").into_inner()),
			sid_shader: Sid::from(rodeo.get_or_intern_static("shader").into_inner()),
			sid_vertex: Sid::from(rodeo.get_or_intern_static("vertex").into_inner()),
			sid_fragment: Sid::from(rodeo.get_or_intern_static("fragment").into_inner()),
			sid_compute: Sid::from(rodeo.get_or_intern_static("compute").into_inner()),
			sid_lang: Sid::from(rodeo.get_or_intern_static("lang").into_inner()),

			sid_self: Sid::from(rodeo.get_or_intern_static("self").into_inner()),
			sid_self_type: Sid::from(rodeo.get_or_intern_static("Self").into_inner()),

			sid_add: Sid::from(rodeo.get_or_intern_static("add").into_inner()),
			sid_sub: Sid::from(rodeo.get_or_intern_static("sub").into_inner()),
			sid_mul: Sid::from(rodeo.get_or_intern_static("mul").into_inner()),
			sid_div: Sid::from(rodeo.get_or_intern_static("div").into_inner()),
			sid_rem: Sid::from(rodeo.get_or_intern_static("rem").into_inner()),

			sid_saturating_add: Sid::from(rodeo.get_or_intern_static("saturating_add").into_inner()),
			sid_saturating_sub: Sid::from(rodeo.get_or_intern_static("saturating_sub").into_inner()),
			sid_saturating_mul: Sid::from(rodeo.get_or_intern_static("saturating_mul").into_inner()),

			sid_add_assign: Sid::from(rodeo.get_or_intern_static("add_assign").into_inner()),
			sid_sub_assign: Sid::from(rodeo.get_or_intern_static("sub_assign").into_inner()),
			sid_mul_assign: Sid::from(rodeo.get_or_intern_static("mul_assign").into_inner()),
			sid_div_assign: Sid::from(rodeo.get_or_intern_static("div_assign").into_inner()),
			sid_rem_assign: Sid::from(rodeo.get_or_intern_static("rem_assign").into_inner()),

			sid_neg: Sid::from(rodeo.get_or_intern_static("neg").into_inner()),
			sid_not: Sid::from(rodeo.get_or_intern_static("not").into_inner()),
			sid_deref: Sid::from(rodeo.get_or_intern_static("deref").into_inner()),
			sid_next: Sid::from(rodeo.get_or_intern_static("next").into_inner()),
			sid_into_iter: Sid::from(rodeo.get_or_intern_static("into_iter").into_inner()),
			sid_index: Sid::from(rodeo.get_or_intern_static("index").into_inner()),
			sid_call: Sid::from(rodeo.get_or_intern_static("call").into_inner()),

			sid_eq: Sid::from(rodeo.get_or_intern_static("eq").into_inner()),
			sid_ne: Sid::from(rodeo.get_or_intern_static("ne").into_inner()),
			sid_ordering: Sid::from(rodeo.get_or_intern_static("Ordering").into_inner()),
			sid_less: Sid::from(rodeo.get_or_intern_static("Less").into_inner()),
			sid_equal: Sid::from(rodeo.get_or_intern_static("Equal").into_inner()),
			sid_greater: Sid::from(rodeo.get_or_intern_static("Greater").into_inner()),

			sid_partial_ord: Sid::from(rodeo.get_or_intern_static("PartialOrd").into_inner()),
			sid_ord: Sid::from(rodeo.get_or_intern_static("Ord").into_inner()),
			sid_partial_cmp: Sid::from(rodeo.get_or_intern_static("partial_cmp").into_inner()),
			sid_cmp: Sid::from(rodeo.get_or_intern_static("cmp").into_inner()),
			sid_lt: Sid::from(rodeo.get_or_intern_static("lt").into_inner()),
			sid_le: Sid::from(rodeo.get_or_intern_static("le").into_inner()),
			sid_gt: Sid::from(rodeo.get_or_intern_static("gt").into_inner()),
			sid_ge: Sid::from(rodeo.get_or_intern_static("ge").into_inner()),

			sid_space: Sid::from(rodeo.get_or_intern_static("'space").into_inner()),
			sid_derive: Sid::from(rodeo.get_or_intern_static("derive").into_inner()),

			sid_bitand: Sid::from(rodeo.get_or_intern_static("bitand").into_inner()),
			sid_bitor: Sid::from(rodeo.get_or_intern_static("bitor").into_inner()),
			sid_bitxor: Sid::from(rodeo.get_or_intern_static("bitxor").into_inner()),
			sid_shl: Sid::from(rodeo.get_or_intern_static("shl").into_inner()),
			sid_shr: Sid::from(rodeo.get_or_intern_static("shr").into_inner()),
			sid_bitand_assign: Sid::from(rodeo.get_or_intern_static("bitand_assign").into_inner()),
			sid_bitor_assign: Sid::from(rodeo.get_or_intern_static("bitor_assign").into_inner()),
			sid_bitxor_assign: Sid::from(rodeo.get_or_intern_static("bitxor_assign").into_inner()),
			sid_shl_assign: Sid::from(rodeo.get_or_intern_static("shl_assign").into_inner()),
			sid_shr_assign: Sid::from(rodeo.get_or_intern_static("shr_assign").into_inner()),

			rodeo,
		}
	}
}
