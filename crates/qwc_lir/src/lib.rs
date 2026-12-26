// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


mod blocks;
pub mod dump;
mod doms;
mod exprs;
pub mod id;
mod krate;
mod layout;
mod nonuniform;
mod symbol;
mod types;
mod verify;

pub use doms::Doms;
pub use krate::{Krate, PushApi, GetApi};
pub use layout::*;
pub use qwc_ops::*;
pub use nonuniform::NonUniform;
pub use {types::*, symbol::*, exprs::*, blocks::*};
pub use id::{
	PushOkApi, AnyId, TypeId, SymbId, InstId, BlokId, ValueId, AnyRng, Rng, TypeRng, SymbRng,
	InstRng, BlokRng, ValueRng,
};
pub use dump::Dump;
pub use verify::{verify, verify_symbol};
