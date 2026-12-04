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
}

#[derive(Copy, Clone)]
pub enum Vendor {
	Unknown,
	Apple,
}

#[derive(Copy, Clone)]
pub enum Sys {
	Vulkan,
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

		Triple(SpirV32 | SpirV64, ..) => {
			DialectOption::SPECIFIED_ADDRESS_SPACES
				| DialectOption::DENY_RECURSIVE_TYPES
				| DialectOption::DENY_RECURSIVE_CALLS
				| DialectOption::DENY_DYNAMIC_DISPATCH
				| DialectOption::DENY_FN_POINTERS
		}

		Triple(CIRCT, ..) => {
			DialectOption::DENY_RECURSIVE_TYPES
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
	pub fn is_classic(&self) -> bool {
		!self.is_circt() && !self.is_spirv()
	}

	pub fn parse_name(s: &str) -> Option<Self> {
		match s.to_ascii_lowercase().as_str() {
			"circt" => Some(Self::CIRCT),
			"spirv" | "spirv64" => Some(Self::SpirV64),
			"spirv32" => Some(Self::SpirV32),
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
			Self::X86_64 | Self::AArch64 | Self::RiscV64 | Self::SpirV64 | Self::CIRCT => 64,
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
			Self::SpirV32 => s.eq_ignore_ascii_case("spirv32") || s.eq_ignore_ascii_case("spirv"),
			Self::SpirV64 => s.eq_ignore_ascii_case("spirv64") || s.eq_ignore_ascii_case("spirv"),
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
			(Arch::AArch64, Sys::Android) => Some("/system/bin/linker64"),
			_ => None,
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
	}
}
