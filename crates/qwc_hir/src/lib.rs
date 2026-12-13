// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


mod defpath;
pub mod dump;
mod exprs;
pub mod id;
mod items;
mod krate;
mod lang;
mod layout;
mod locals;
mod poit;
mod shader;
mod things;
mod types;

pub use defpath::{DefPath, SpecOrigin};
pub use krate::{Krate, Deps, CID, PushApi, GetApi, IterApi, PathApi, LazyLoader};
pub use id::{
	HirId, HirKind, AnyId, TypeId, ExprId, ItemId, ThingId, PushOkApi, NodeKind, Rng, AnyRng,
	TypeRng, ExprRng, ItemRng, ThingRng, DefPathId, DefPathRng, SpecAny,
};
pub use {items::*, types::*, exprs::*, things::*};
pub use layout::*;
pub use locals::{LocalVar, LocalBlock, LocalTable};
pub use shader::*;
pub use lang::{LangKey, LangNs};
pub use poit::HPoit;
pub use dump::{Dump, DumpHandler, DumpCtx};
pub use qwc_diagnostic::Span;
