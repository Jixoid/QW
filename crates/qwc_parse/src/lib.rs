// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


mod attr_p;
mod expr_p;
mod field_p;
mod item_p;
mod load;
mod meta_p;
mod parse;
mod patt_p;
mod type_p;

use parse::Ctx;
use {
	item_p::ItemParser,
	meta_p::{MetaParser, WordCheck},
	attr_p::AttrParser,
	expr_p::ExprParser,
	type_p::TypeParser,
	patt_p::PattParser,
	field_p::FieldParser,
};

pub use load::{DiskFiles, ModuleLoader, SourceFiles};
pub use parse::Parse;
