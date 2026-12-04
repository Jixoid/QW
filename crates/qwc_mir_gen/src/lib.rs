/*
	This file is part of QAOS

	This file is licensed under the GNU General Public License version 3 (GPL3).

	You should have received a copy of the GNU General Public License
	along with QAOS. If not, see <https://www.gnu.org/licenses/>.

	Copyright (c) 2025-2026 by Kadir Aydın.
*/


#![feature(char_to_u32)]

mod blok_p;
mod builder;
mod expr_p;
mod layout;
mod mgen;
mod niche;
mod symb_p;
mod ty_interner;
mod type_p;

use mgen::Ctx;
use {symb_p::*, type_p::*, blok_p::*, expr_p::*};
use builder::*;
use layout::Layouter;

pub use mgen::{MGen, CacheMap};
pub use niche::{Niche, VariantEncoding};
