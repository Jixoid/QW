/*
	This file is part of QAOS

	This file is licensed under the GNU General Public License version 3 (GPL3).

	You should have received a copy of the GNU General Public License
	along with QAOS. If not, see <https://www.gnu.org/licenses/>.

	Copyright (c) 2025-2026 by Kadir Aydın.
*/


mod attrs;
mod cfg;
mod defpath;
mod dump;
mod exprs;
mod fields;
pub mod id;
mod ident;
mod items;
mod krate;
mod patts;
mod things;
mod types;

pub use krate::{Krate, IdentSave, PushApi, GetApi, AttachNode};
pub use id::{
	AnyId, TypeId, ExprId, ItemId, FieldId, ThingId, PattId, PushOkApi, Rng, AnyRng, TypeRng,
	ExprRng, ItemRng, FieldRng, ThingRng, PattRng, DefPathId, DefPathRng,
};
pub use {ident::Ident, attrs::Attribute, attrs::AttrKind, dump::Dump};
pub use cfg::{CfgCtx, eval_cfg_attrs, filter_cfg_fields, filter_cfg_items};
pub use {items::*, fields::*, types::*, exprs::*, patts::*, things::*};
pub use defpath::DefPath;
