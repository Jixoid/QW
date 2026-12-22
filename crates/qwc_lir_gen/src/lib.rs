// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


#![feature(char_to_u32)]

mod atomic;
mod blok_p;
mod builder;
mod expr_p;
mod layout;
mod lgen;
mod mir_body;
mod niche;
mod symb_p;
mod ty_interner;
mod type_p;
mod variant;

use lgen::Ctx;
use {symb_p::*, type_p::*, blok_p::*, expr_p::*};
use builder::*;
use layout::Layouter;
use variant::VariantShape;
use atomic::AtomicLow;

pub use lgen::{LGen, CacheMap};
pub use niche::{Niche, VariantEncoding};
