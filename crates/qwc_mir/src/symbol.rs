// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use crate::{BlokId, BlokRng, SymbRng, TypeId, Value};


#[derive(Debug, Copy, Clone, PartialEq)]
pub enum SymbolKind {
	Variable {
		value: Value, /* Const | GlobalRef */
		ism: bool,
	},
	Function {
		entry: BlokId,
		blocks: BlokRng,
	},
	Vmt {
		size: u64,
		align: u64,
		table: SymbRng,
	},
}


#[derive(Debug, Copy, Clone, PartialEq)]
pub enum SymbolStat {
	Private,  // Private, only in module
	Internal, // Inter-Modules
	Export,
	Import,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum ShaderStage {
	Vertex,
	Fragment,
	Compute,
}


#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Symbol {
	pub name: u32,
	pub kind: SymbolKind,
	pub stat: SymbolStat,
	pub ety: TypeId,
	pub shader: Option<ShaderStage>,
}
