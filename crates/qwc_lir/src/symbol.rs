// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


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
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum ParamAlias {
	None,
	/// `&T` where `T` contains no `UnsafeCell` -> LLVM `readonly`.
	ReadOnly,
	/// `&uniq T` -> LLVM `noalias`.
	NoAlias,
}

#[derive(Debug, Copy, Clone, PartialEq)]
pub enum SymbolStat {
	Private,  // Private, only in module
	Internal, // Inter-Modules
	Export,
	/// An exported instance of a generic. Other crates may have the same one.
	Shared,
	Import,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum ShaderStage {
	Vertex,
	Fragment,
	Compute,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum Builtin {
	Position,
	PointSize,
	VertexIndex,
	InstanceIndex,
	FragCoord,
	FrontFacing,
	FragDepth,
	SampleIndex,
	GlobalInvocationId,
	LocalInvocationId,
	LocalInvocationIndex,
	WorkgroupId,
	NumWorkgroups,
	SubgroupSize,
	SubgroupInvocationId,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum IoKind {
	Location(u32),
	Builtin(Builtin),
	PushConstant,
	/// A buffer bound to a descriptor; `writable` unless taken by a shared reference.
	Resource {
		group: u32,
		binding: u32,
		writable: bool,
	},
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum Interpolation {
	Smooth,
	Flat,
	NoPerspective,
}

/// Where an entry point takes or puts a pipeline value.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum IoSlot {
	Param(u32),
	Ret,
	/// A field of the struct the entry point returns.
	RetField(u32),
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct IoValue {
	pub slot: IoSlot,
	pub ty: TypeId,
	pub kind: IoKind,
	pub interp: Interpolation,
	pub invariant: bool,
}

/// A shader entry point: an ordinary function whose parameters and result are pipeline values.
#[derive(Debug, Clone, PartialEq)]
pub struct EntryPoint {
	pub fun: SymbId,
	pub stage: ShaderStage,
	pub inputs: Vec<IoValue>,
	pub outputs: Vec<IoValue>,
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
