// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{
	Message,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_mir::{Krate, Layout, LayoutInfo, Type, TypeId, TypeKind, TypeRng};


pub struct Layouter;


impl Layouter {
	pub fn layout(
		sum: &mut Summary,
		it: &TypeKind,
		layinfo: &LayoutInfo,
		cre: &Krate,
	) -> Status<Layout> {
		Self::layout_opt(sum, it, layinfo, cre, false)
	}

	pub fn layout_opt(
		sum: &mut Summary,
		it: &TypeKind,
		layinfo: &LayoutInfo,
		cre: &Krate,
		is_c: bool,
	) -> Status<Layout> {
		match *it {
			// Combinated
			TypeKind::Struct(rng, _) => lay_struct(cre, rng, is_c),

			// Sequential
			TypeKind::Array(ty, count) => lay_array(cre, ty, count),

			// Vector
			TypeKind::Vector(ty, count) => {
				let elem = (cre.get(ty) as &Type).layout.aligned_size().unwrap_or(0);
				let size = (elem * count as u64).next_power_of_two();
				Success(Layout::new_sst(size, size as u32))
			}
			TypeKind::Matrix { col, cols } => lay_array(cre, col, cols as u64),

			// Reference
			TypeKind::Ptr {
				space: addrspace, ..
			} => {
				if let Some(&addr) = layinfo.ptr.get(&addrspace) {
					Success(addr)
				} else {
					ret_err!(
						sum,
						Message::error_nopos(
							THE_ADDRESS_SPACE_X_WAS_NOT_FOUND_IN_THIS_TARGET.args(&[&addrspace.to_string()])
						)
					)
				}
			}

			// An opaque handle
			TypeKind::Image(..) | TypeKind::Sampler | TypeKind::SampledImage(..) => {
				Success(Layout::new_sst(8, 8))
			}

			// Callable
			TypeKind::Fun { .. } => {
				if let Some(&addr) = layinfo.ptr.get(&layinfo.fun) {
					Success(addr)
				} else {
					panic!()
				}
			}

			_ => todo!("{it:#?}"),
		}
	}

	pub fn layout_struct(
		_sum: &mut Summary,
		rng: TypeRng,
		_layinfo: &LayoutInfo,
		cre: &Krate,
		is_c: bool,
	) -> Status<Layout> {
		lay_struct(cre, rng, is_c)
	}
}


fn lay_struct(cre: &Krate, rng: TypeRng, is_c: bool) -> Status<Layout> {
	let var = {
		let mut var = vec![];

		for id in cre.extra_get(rng) {
			let it: &Type = cre.get(id);
			let lay = it.layout;

			match lay {
				Layout::SST { .. } => var.push((it, lay)),
				Layout::ZST => {
					if is_c {
						var.push((it, lay));
					}
				}

				Layout::DST { .. } | Layout::DSAT => panic!(),
			}
		}

		var
	};

	let (align, size) = {
		let mut align: u32 = 1;
		let mut off: u64 = 0;

		for (_, lay) in var {
			if let Some(f_align) = lay.align() {
				align = align.max(f_align);
				off = lay.align_to(off).unwrap_or(off) + lay.aligned_size().unwrap_or(0);
			}
		}

		if align > 1 {
			off = off.div_ceil(align as u64) * align as u64;
		}

		(align, off)
	};

	let it = if size == 0 {
		Layout::new_zst()
	} else {
		Layout::new_sst(size, align)
	};

	Success(it)
}

fn lay_array(cre: &Krate, ty: TypeId, count: u64) -> Status<Layout> {
	let lay = (cre.get(ty) as &Type).layout;

	let it = if lay.is_zst() || count == 0 {
		Layout::new_zst()
	} else {
		Layout::new_sst(lay.aligned_size().unwrap() * count, lay.align().unwrap())
	};

	Success(it)
}
