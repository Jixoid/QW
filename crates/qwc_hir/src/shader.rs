// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_serial_macro::{Decode, Encode};

use crate::{ItemId, TypeId};


/// A value a shader stage reads from or writes to the pipeline.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum IoKind {
	/// `![loc = N]`
	Location(u32),
	/// `![builtin: name]`
	Builtin(Builtin),
	/// `![push_constant]`
	PushConstant,
	/// `![group = G, binding = B]`
	Resource { group: u32, binding: u32 },
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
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

impl Builtin {
	pub const ALL: [(&str, Builtin); 15] = [
		("position", Builtin::Position),
		("point_size", Builtin::PointSize),
		("vertex_index", Builtin::VertexIndex),
		("instance_index", Builtin::InstanceIndex),
		("frag_coord", Builtin::FragCoord),
		("front_facing", Builtin::FrontFacing),
		("frag_depth", Builtin::FragDepth),
		("sample_index", Builtin::SampleIndex),
		("global_invocation_id", Builtin::GlobalInvocationId),
		("local_invocation_id", Builtin::LocalInvocationId),
		("local_invocation_index", Builtin::LocalInvocationIndex),
		("workgroup_id", Builtin::WorkgroupId),
		("num_workgroups", Builtin::NumWorkgroups),
		("subgroup_size", Builtin::SubgroupSize),
		("subgroup_invocation_id", Builtin::SubgroupInvocationId),
	];

	pub fn parse(name: &str) -> Option<Self> {
		Self::ALL.iter().find(|(n, _)| *n == name).map(|&(_, b)| b)
	}

	pub fn name(self) -> &'static str {
		Self::ALL.iter().find(|&&(_, b)| b == self).unwrap().0
	}

	/// The stage that reads it as an input.
	pub fn input_stage(self) -> Option<ShaderStage> {
		use Builtin::*;
		match self {
			VertexIndex | InstanceIndex => Some(ShaderStage::Vertex),
			FragCoord | FrontFacing | SampleIndex => Some(ShaderStage::Fragment),
			GlobalInvocationId | LocalInvocationId | LocalInvocationIndex | WorkgroupId
			| NumWorkgroups | SubgroupSize | SubgroupInvocationId => Some(ShaderStage::Compute),
			Position | PointSize | FragDepth => None,
		}
	}

	/// The stage that writes it as an output.
	pub fn output_stage(self) -> Option<ShaderStage> {
		match self {
			Builtin::Position | Builtin::PointSize => Some(ShaderStage::Vertex),
			Builtin::FragDepth => Some(ShaderStage::Fragment),
			_ => None,
		}
	}

	/// The type it has, as QW writes it.
	pub fn type_name(self) -> &'static str {
		use Builtin::*;
		match self {
			VertexIndex | InstanceIndex | SampleIndex | LocalInvocationIndex | SubgroupSize
			| SubgroupInvocationId => "u32",
			Position | FragCoord => "vec4",
			FrontFacing => "bool",
			PointSize | FragDepth => "f32",
			GlobalInvocationId | LocalInvocationId | WorkgroupId | NumWorkgroups => "uvec3",
		}
	}
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum ShaderStage {
	Vertex,
	Fragment,
	Compute,
}

impl ShaderStage {
	pub fn of(attr: crate::ItemAttr) -> Option<Self> {
		if attr.contains(crate::ItemAttr::ShaderVertex) {
			Some(Self::Vertex)
		} else if attr.contains(crate::ItemAttr::ShaderFragment) {
			Some(Self::Fragment)
		} else if attr.contains(crate::ItemAttr::ShaderCompute) {
			Some(Self::Compute)
		} else {
			None
		}
	}

	pub fn name(self) -> &'static str {
		match self {
			Self::Vertex => "vertex",
			Self::Fragment => "fragment",
			Self::Compute => "compute",
		}
	}
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum Interpolation {
	Smooth,
	Flat,
	NoPerspective,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub struct IoAttr {
	pub kind: IoKind,
	pub interp: Interpolation,
	pub invariant: bool,
}

/// What an `IoAttr` is written on.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum IoOwner {
	/// A parameter of an entry point.
	Param(ItemId, u32),
	/// The value an entry point returns.
	Ret(ItemId),
	/// A field of a struct.
	Field(TypeId, u32),
}

/// Shader metadata a crate keeps beside its items.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
pub enum ShaderMeta {
	Io {
		owner: IoOwner,
		attr: IoAttr,
	},
	/// `![compute(x, y, z)]`
	Workgroup {
		item: ItemId,
		x: u32,
		y: u32,
		z: u32,
	},
}
