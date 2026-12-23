// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


mod atomic_p;
mod blok_p;
mod cgen;
mod fun_ctx;
mod inst_p;
mod math_p;
mod overflow_p;
mod simd_p;
mod symb_p;
mod type_p;
mod value_p;

use cgen::{CtxI, CtxM};
use fun_ctx::FunCtx;
use symb_p::SymbLow;
use blok_p::BlokLow;
use inst_p::InstLow;
use type_p::TypeLow;
use value_p::ValueLow;

pub use cgen::GenLLVM as Gen;
