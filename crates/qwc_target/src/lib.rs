// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use bitflags::bitflags;


#[derive(Copy, Clone)]
pub enum Arch {
	CIRCT,
	X86_64,
	I686,
	ARM,
	AArch64,
	RiscV32,
	RiscV64,
	SpirV32,
	SpirV64,
	HLSL,
	DXIL,
}

#[derive(Copy, Clone)]
pub enum Vendor {
	Unknown,
	Apple,
}

#[derive(Copy, Clone)]
pub enum Sys {
	Vulkan,
	DirectX,
	OpenCL,
	Linux,
	Window,
	Android,
	Darwin,
	IOS,
}

#[derive(Copy, Clone)]
pub enum Abi {
	Unknown,
	GNU,
	Android,
}


#[derive(Copy, Clone)]
pub struct Triple(pub Arch, pub Vendor, pub Sys, pub Abi);


pub fn get_dialect(triple: Triple) -> DialectOption {
	use Arch::*;

	match triple {
		Triple(X86_64 | I686 | ARM | AArch64 | RiscV32 | RiscV64, ..) => DialectOption::empty(),

		Triple(SpirV32 | SpirV64 | HLSL | DXIL, ..) => {
			DialectOption::SPECIFIED_ADDRESS_SPACES
				| DialectOption::NO_LINKER
				| DialectOption::DENY_RECURSIVE_TYPES
				| DialectOption::DENY_RECURSIVE_CALLS
				| DialectOption::DENY_DYNAMIC_DISPATCH
				| DialectOption::DENY_FN_POINTERS
		}

		Triple(CIRCT, ..) => {
			DialectOption::NO_LINKER
				| DialectOption::DENY_RECURSIVE_TYPES
				| DialectOption::DENY_RECURSIVE_CALLS
				| DialectOption::DENY_DYNAMIC_DISPATCH
				| DialectOption::DENY_FN_POINTERS
				| DialectOption::DENY_POINTERS
				| DialectOption::DENY_STACK
				| DialectOption::DENY_HEAP
				| DialectOption::DENY_MUTABLE_VARS
				| DialectOption::DENY_FLOAT
		}
	}
}

impl Arch {
	pub fn is_circt(&self) -> bool {
		matches!(self, Arch::CIRCT)
	}
	pub fn is_spirv(&self) -> bool {
		matches!(self, Arch::SpirV32 | Arch::SpirV64)
	}
	pub fn is_hlsl(&self) -> bool {
		matches!(self, Arch::HLSL | Arch::DXIL)
	}
	pub fn is_gpu(&self) -> bool {
		self.is_spirv() || self.is_hlsl()
	}
	pub fn is_classic(&self) -> bool {
		!self.is_circt() && !self.is_gpu()
	}

	pub fn parse_name(s: &str) -> Option<Self> {
		match s.to_ascii_lowercase().as_str() {
			"circt" => Some(Self::CIRCT),
			"spirv" | "spirv64" => Some(Self::SpirV64),
			"spirv32" => Some(Self::SpirV32),
			"hlsl" => Some(Self::HLSL),
			"dxil" => Some(Self::DXIL),
			"x86_64" | "amd64" => Some(Self::X86_64),
			"i686" | "x86" => Some(Self::I686),
			"arm" => Some(Self::ARM),
			"aarch64" | "arm64" => Some(Self::AArch64),
			"riscv32" => Some(Self::RiscV32),
			"riscv64" => Some(Self::RiscV64),
			_ => None,
		}
	}

	pub fn pointer_bits(&self) -> u32 {
		match self {
			Self::I686 | Self::ARM | Self::RiscV32 | Self::SpirV32 => 32,
			Self::X86_64
			| Self::AArch64
			| Self::RiscV64
			| Self::SpirV64
			| Self::HLSL
			| Self::DXIL
			| Self::CIRCT => 64,
		}
	}

	/// The width of `usize` and `isize`. It is 32 on GPUs, where 64-bit integers are an optional feature.
	pub fn size_bits(&self) -> u16 {
		if self.is_gpu() { 32 } else { 64 }
	}

	/// The byte order as `cfg(endian = ...)` names it.
	pub fn endian(&self) -> &'static str {
		match self {
			Self::CIRCT
			| Self::X86_64
			| Self::I686
			| Self::ARM
			| Self::AArch64
			| Self::RiscV32
			| Self::RiscV64
			| Self::SpirV32
			| Self::SpirV64
			| Self::HLSL
			| Self::DXIL => "little",
		}
	}

	/// Default portable SIMD register width in bits for `[T *]` on this architecture.
	pub fn default_simd_bits(&self) -> u32 {
		match self {
			Self::X86_64 | Self::I686 | Self::ARM | Self::AArch64 | Self::RiscV32 | Self::RiscV64 => 128,
			_ => 128,
		}
	}

	pub fn as_cfg_str(&self) -> &'static str {
		match self {
			Self::CIRCT => "circt",
			Self::X86_64 => "x86_64",
			Self::I686 => "i686",
			Self::ARM => "arm",
			Self::AArch64 => "aarch64",
			Self::RiscV32 => "riscv32",
			Self::RiscV64 => "riscv64",
			Self::SpirV32 => "spirv32",
			Self::SpirV64 => "spirv64",
			Self::HLSL => "hlsl",
			Self::DXIL => "dxil",
		}
	}

	pub fn matches_cfg(&self, s: &str) -> bool {
		match self {
			Self::CIRCT => s.eq_ignore_ascii_case("circt"),
			Self::X86_64 => s.eq_ignore_ascii_case("x86_64") || s.eq_ignore_ascii_case("amd64"),
			Self::I686 => s.eq_ignore_ascii_case("i686") || s.eq_ignore_ascii_case("x86"),
			Self::ARM => s.eq_ignore_ascii_case("arm"),
			Self::AArch64 => s.eq_ignore_ascii_case("aarch64") || s.eq_ignore_ascii_case("arm64"),
			Self::RiscV32 => s.eq_ignore_ascii_case("riscv32"),
			Self::RiscV64 => s.eq_ignore_ascii_case("riscv64"),
			Self::SpirV32 => {
				s.eq_ignore_ascii_case("spirv32")
					|| s.eq_ignore_ascii_case("spirv")
					|| s.eq_ignore_ascii_case("gpu")
			}
			Self::SpirV64 => {
				s.eq_ignore_ascii_case("spirv64")
					|| s.eq_ignore_ascii_case("spirv")
					|| s.eq_ignore_ascii_case("gpu")
			}
			Self::HLSL | Self::DXIL => {
				s.eq_ignore_ascii_case("hlsl")
					|| s.eq_ignore_ascii_case("dxil")
					|| s.eq_ignore_ascii_case("gpu")
			}
		}
	}
}

impl Vendor {
	pub fn matches_cfg(&self, s: &str) -> bool {
		match self {
			Self::Unknown => s.eq_ignore_ascii_case("unknown"),
			Self::Apple => s.eq_ignore_ascii_case("apple"),
		}
	}
}

impl Sys {
	pub fn as_cfg_str(&self) -> &'static str {
		match self {
			Self::Vulkan => "vulkan",
			Self::DirectX => "directx",
			Self::OpenCL => "opencl",
			Self::Linux => "linux",
			Self::Window => "windows",
			Self::Android => "android",
			Self::Darwin => "macos",
			Self::IOS => "ios",
		}
	}

	pub fn matches_cfg(&self, s: &str) -> bool {
		match self {
			Self::Vulkan => s.eq_ignore_ascii_case("vulkan"),
			Self::DirectX => s.eq_ignore_ascii_case("directx"),
			Self::OpenCL => s.eq_ignore_ascii_case("opencl"),
			Self::Linux => s.eq_ignore_ascii_case("linux"),
			Self::Window => s.eq_ignore_ascii_case("windows"),
			Self::Android => s.eq_ignore_ascii_case("android"),
			Self::Darwin => s.eq_ignore_ascii_case("macos"),
			Self::IOS => s.eq_ignore_ascii_case("ios"),
		}
	}

	pub fn is_unix(&self) -> bool {
		matches!(self, Self::Linux | Self::Android | Self::Darwin | Self::IOS)
	}
}

impl Abi {
	pub fn matches_cfg(&self, s: &str) -> bool {
		match self {
			Self::Unknown => s.eq_ignore_ascii_case("unknown"),
			Self::GNU => s.eq_ignore_ascii_case("gnu"),
			Self::Android => s.eq_ignore_ascii_case("android"),
		}
	}
}

impl Triple {
	pub fn host() -> Self {
		let arch = if cfg!(target_arch = "x86_64") {
			Arch::X86_64
		} else if cfg!(target_arch = "x86") {
			Arch::I686
		} else if cfg!(target_arch = "aarch64") {
			Arch::AArch64
		} else if cfg!(target_arch = "arm") {
			Arch::ARM
		} else if cfg!(target_arch = "riscv64") {
			Arch::RiscV64
		} else if cfg!(target_arch = "riscv32") {
			Arch::RiscV32
		} else {
			Arch::X86_64
		};

		let (vendor, sys, abi) = if cfg!(target_os = "macos") {
			(Vendor::Apple, Sys::Darwin, Abi::Unknown)
		} else if cfg!(target_os = "windows") {
			(Vendor::Unknown, Sys::Window, Abi::GNU)
		} else if cfg!(target_os = "android") {
			(Vendor::Unknown, Sys::Android, Abi::Android)
		} else {
			(Vendor::Unknown, Sys::Linux, Abi::GNU)
		};

		Triple(arch, vendor, sys, abi)
	}

	pub fn dynamic_linker(&self) -> Option<&'static str> {
		match (self.0, self.2) {
			(Arch::X86_64, Sys::Linux) => Some("/lib64/ld-linux-x86-64.so.2"),
			(Arch::AArch64, Sys::Linux) => Some("/lib/ld-linux-aarch64.so.1"),
			(Arch::I686, Sys::Linux) => Some("/lib/ld-linux.so.2"),
			(Arch::ARM, Sys::Linux) => Some("/lib/ld-linux-armhf.so.3"),
			(Arch::RiscV64, Sys::Linux) => Some("/lib/ld-linux-riscv64-lp64d.so.1"),
			(Arch::AArch64 | Arch::X86_64, Sys::Android) => Some("/system/bin/linker64"),
			(Arch::ARM | Arch::I686, Sys::Android) => Some("/system/bin/linker"),
			_ => None,
		}
	}

	pub fn parse(s: &str) -> Option<Self> {
		let lower = s.to_ascii_lowercase();
		let parts: Vec<&str> = lower.split('-').collect();

		let arch = Arch::parse_name(parts.first()?)?;
		if parts.len() == 1 {
			let host = Self::host();
			return Some(Triple(arch, host.1, host.2, host.3));
		}

		let has_android = parts.iter().any(|&p| p == "android" || p == "androideabi");
		let has_windows = parts.contains(&"windows");
		let has_darwin = parts.contains(&"macos");
		let has_ios = parts.contains(&"ios");
		let has_apple = parts.contains(&"apple");
		let has_gnu = parts.contains(&"gnu");
		let has_linux = parts.contains(&"linux");
		let has_vulkan = parts.contains(&"vulkan");
		let has_directx = parts
			.iter()
			.any(|&p| p == "directx" || p == "dx12" || p == "d3d12");
		let has_opencl = parts.contains(&"opencl");

		let vendor = if has_apple || has_darwin || has_ios {
			Vendor::Apple
		} else {
			Vendor::Unknown
		};

		let (sys, abi) = if has_vulkan {
			(Sys::Vulkan, Abi::Unknown)
		} else if has_directx {
			(Sys::DirectX, Abi::Unknown)
		} else if has_opencl {
			(Sys::OpenCL, Abi::Unknown)
		} else if has_android {
			(Sys::Android, Abi::Android)
		} else if has_windows {
			(Sys::Window, Abi::GNU)
		} else if has_darwin {
			(Sys::Darwin, Abi::Unknown)
		} else if has_ios {
			(Sys::IOS, Abi::Unknown)
		} else if has_linux || has_gnu {
			(Sys::Linux, Abi::GNU)
		} else {
			return None;
		};

		Some(Triple(arch, vendor, sys, abi))
	}

	pub fn llvm_triple(&self) -> String {
		let arch = self.0.as_cfg_str();
		let vendor = match self.1 {
			Vendor::Apple => "apple",
			Vendor::Unknown => "unknown",
		};
		match (self.2, self.3) {
			(Sys::Android, _) | (_, Abi::Android) => format!("{arch}-{vendor}-linux-android"),
			(Sys::Linux, Abi::GNU) => format!("{arch}-{vendor}-linux-gnu"),
			(Sys::Linux, Abi::Unknown) => format!("{arch}-{vendor}-linux-gnu"),
			(Sys::Window, _) => format!("{arch}-pc-windows-gnu"),
			(Sys::Darwin, _) => format!("{arch}-{vendor}-darwin"),
			(Sys::IOS, _) => format!("{arch}-{vendor}-ios"),
			(Sys::Vulkan, _) => format!("{arch}-{vendor}-vulkan"),
			(Sys::DirectX, _) => format!("{arch}-{vendor}-directx"),
			(Sys::OpenCL, _) => format!("{arch}-{vendor}-opencl"),
		}
	}

	pub fn rtl_triple(&self) -> String {
		let arch = self.0.as_cfg_str();
		match (self.2, self.3) {
			(Sys::Android, _) | (_, Abi::Android) => format!("{arch}-linux-android"),
			(Sys::Linux, _) => format!("{arch}-linux-gnu"),
			(Sys::Window, _) => format!("{arch}-windows-gnu"),
			(Sys::Darwin, _) => format!("{arch}-apple-darwin"),
			(Sys::IOS, _) => format!("{arch}-apple-ios"),
			_ => format!("{arch}-unknown-unknown"),
		}
	}

	pub fn ndk_triple(&self) -> Option<&'static str> {
		match self.0 {
			Arch::AArch64 => Some("aarch64-linux-android"),
			Arch::ARM => Some("arm-linux-androideabi"),
			Arch::X86_64 => Some("x86_64-linux-android"),
			Arch::I686 => Some("i686-linux-android"),
			_ => None,
		}
	}

	pub fn is_android(&self) -> bool {
		matches!(self.2, Sys::Android) || matches!(self.3, Abi::Android)
	}

	pub fn is_windows(&self) -> bool {
		matches!(self.2, Sys::Window)
	}

	pub fn shared_lib_ext(&self) -> &'static str {
		match self.2 {
			Sys::Window => "dll",
			Sys::Darwin | Sys::IOS => "dylib",
			_ => "so",
		}
	}
}


bitflags! {
	#[derive(Clone, Copy)]
	pub struct DialectOption: u32 {
		/// Enforces the specification of Address Spaces.
		///
		/// e.g., ON = `&:0 i32` OFF = `&i32`
		const SPECIFIED_ADDRESS_SPACES = 1 << 0;

		/// It prevents recursive definitions of types.
		///
		/// ```qw
		/// struct Node {
		///   next: &Node;
		/// }
		/// ```
		const DENY_RECURSIVE_TYPES = 1 << 1;

		/// It prevents recursive calls to functions.
		///
		/// ```qw
		/// fun fib(i: i32) -> i32 {
		///   if i == 0 { ret 0; }
		///
		///   i + fib(i-1)
		/// }
		/// ```
		const DENY_RECURSIVE_CALLS = 1 << 2;

		/// It prevents dynamic types and structures.
		///
		/// e.g., `iface` `class`
		const DENY_DYNAMIC_DISPATCH = 1 << 3;

		/// Prevents function pointers.
		///
		/// e.g., `fun(...) -> T`
		///
		/// The 'Fun(...) -> T' trait is still usable.
		const DENY_FN_POINTERS = 1 << 4;

		/// Prevents all pointers.
		///
		/// e.g., `^T` `&T`
		const DENY_POINTERS = 1 << 5;


		/// Prevents stack.
		const DENY_STACK = 1 << 6;

		/// Prevents heap.
		const DENY_HEAP = 1 << 7;

		/// Prevents mutable variables (`var`, assignment).
		const DENY_MUTABLE_VARS = 1 << 8;

		/// Prevents floating-point types and operations (`f16`, `f32`, `f64`, `f128`).
		const DENY_FLOAT = 1 << 9;

		/// The output of a crate is complete by itself: it holds a copy of what it uses of other crates.
		const NO_LINKER = 1 << 10;
	}
}


/// Address spaces used by GPU dialects (`SPECIFIED_ADDRESS_SPACES`).
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum GpuAddrSpace {
	/// Function-local variables
	Function = 0,
	/// Module-level variables private to one invocation
	Private = 1,
	/// Read-only resource buffers
	Uniform = 2,
	/// Read-write resource buffers
	StorageBuffer = 3,
	/// Push constant
	PushConstant = 4,
	/// Buffer device addresses
	PhysicalStorageBuffer = 5,
	/// Stage inputs
	Input = 6,
	/// Stage outputs
	Output = 7,
	/// Textures and samplers
	UniformConstant = 8,
	/// Memory shared by a compute workgroup
	Workgroup = 9,
}

impl GpuAddrSpace {
	pub const ALL: [Self; 10] = [
		Self::Function,
		Self::Private,
		Self::Uniform,
		Self::StorageBuffer,
		Self::PushConstant,
		Self::PhysicalStorageBuffer,
		Self::Input,
		Self::Output,
		Self::UniformConstant,
		Self::Workgroup,
	];

	pub fn from_u16(space: u16) -> Option<Self> {
		Self::ALL.get(space as usize).copied()
	}

	pub fn as_u16(self) -> u16 {
		self as u16
	}

	pub fn is_physical(self) -> bool {
		matches!(self, Self::PhysicalStorageBuffer)
	}
}


#[cfg(test)]
mod tests {
	use super::*;


	#[test]
	fn parse_gpu_triples() {
		let t = Triple::parse("spirv64-unknown-vulkan").unwrap();
		assert!(t.0.is_spirv());
		assert!(matches!(t.2, Sys::Vulkan));
		assert_eq!(t.llvm_triple(), "spirv64-unknown-vulkan");

		let t = Triple::parse("spirv32-unknown-opencl").unwrap();
		assert!(matches!(t.0, Arch::SpirV32));
		assert!(matches!(t.2, Sys::OpenCL));
		assert_eq!(t.llvm_triple(), "spirv32-unknown-opencl");
	}

	#[test]
	fn gpu_addr_space_round_trip() {
		for space in GpuAddrSpace::ALL {
			assert_eq!(GpuAddrSpace::from_u16(space.as_u16()), Some(space));
		}
		assert_eq!(GpuAddrSpace::from_u16(GpuAddrSpace::ALL.len() as u16), None);
	}
}
