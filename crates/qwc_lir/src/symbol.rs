// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ops::{IoValue, ShaderStage, SymbolStat};

use crate::{BlokId, BlokRng, SymbId, SymbRng, TypeId, Value};


#[derive(Debug, Copy, Clone, PartialEq)]
pub enum SymbolKind {
	Variable {
		/// `Const` or `GlobalRef`; `None` for memory a backend cannot initialize.
		value: Option<Value>,
		ism: bool,
		/// The address space, as in `TypeKind::Ptr`.
		space: u16,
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
	/// Was not used, and is not emitted.
	Dropped,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum ParamAlias {
	None,
	/// `&T` where `T` contains no `UnsafeCell` -> LLVM `readonly`.
	ReadOnly,
	/// `&uniq T` -> LLVM `noalias`.
	NoAlias,
}

/// A shader entry point: an ordinary function whose parameters and result are pipeline values.
#[derive(Debug, Clone, PartialEq)]
pub struct EntryPoint {
	pub fun: SymbId,
	pub stage: ShaderStage,
	pub inputs: Vec<IoValue<TypeId>>,
	pub outputs: Vec<IoValue<TypeId>>,
	pub workgroup: [u32; 3],
}


#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Symbol {
	pub name: u32,
	pub kind: SymbolKind,
	pub stat: SymbolStat,
	pub ety: TypeId,
	pub shader: Option<ShaderStage>,
}
