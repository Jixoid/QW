// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


mod body;
mod builder;
mod layout;
mod lgen;
mod niche;
mod symb_p;
mod ty_interner;
mod type_p;
mod variant;

use builder::*;
use layout::Layouter;
use lgen::Ctx;
use variant::VariantShape;
use {symb_p::*, type_p::*};

pub use lgen::LGen;
pub use niche::{Niche, VariantEncoding};
