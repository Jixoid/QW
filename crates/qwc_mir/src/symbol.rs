// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ops::{IoValue, ShaderStage, SymbolStat};
use rustc_hash::FxHashMap;

use crate::{Body, Constant, TypeId, Types};


/// Index of a [`Symbol`] in a [`Krate`].
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SymId(pub u32);

/// Something with an address: a function, a module variable or a method table.
#[derive(Debug, Clone)]
pub struct Symbol {
	/// As the linker knows it.
	pub name: String,
	pub stat: SymbolStat,
	pub kind: SymbolKind,
}

#[derive(Debug, Clone)]
pub enum SymbolKind {
	Fun(Fun),
	Var {
		ty: TypeId,
		/// `None` for memory that nothing sets, or that another crate holds.
		value: Option<Constant>,
		ism: bool,
		/// Shared by the invocations of a compute workgroup.
		workgroup: bool,
	},
	/// The methods of `of` behind a `&dyn` of `iface`.
	Vmt {
		of: TypeId,
		iface: TypeId,
		methods: Vec<SymId>,
	},
}

#[derive(Debug, Clone)]
pub struct Fun {
	pub sig: TypeId,
	/// Index in [`Krate::bodies`]; `None` if another crate holds it.
	pub body: Option<usize>,
	/// What `![entry]` marks.
	pub main: bool,
	/// Called as C does.
	pub c: bool,
	/// Made once for each level of SIMD the processor may have.
	pub simd_dispatch: bool,
	pub shader: Option<Shader>,
}

/// What makes a function a shader entry point.
#[derive(Debug, Clone)]
pub struct Shader {
	pub stage: ShaderStage,
	pub inputs: Vec<IoValue<TypeId>>,
	pub outputs: Vec<IoValue<TypeId>>,
	pub workgroup: [u32; 3],
}


/// Everything a crate gives to the code generators, without its source.
#[derive(Debug, Default)]
pub struct Krate {
	pub types: Types,
	pub symbols: Vec<Symbol>,
	pub bodies: Vec<Body>,
	/// What has to be in the output even if nothing in this crate uses it.
	pub roots: Vec<SymId>,
	/// The `Drop::drop` of the types that have one.
	pub drop_fns: FxHashMap<TypeId, SymId>,
}

impl Krate {
	pub fn symbol(&self, id: SymId) -> &Symbol {
		&self.symbols[id.0 as usize]
	}
}
