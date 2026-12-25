// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_serial_macro::{Decode, Encode};

use crate::{Krate, Layout, PrimTypes, Type, TypeAttr, TypeId, TypeKind};


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum LangNs {
	Type,
	Trait,
	Fn,
	/// A case of a variant bound to a `type::` key.
	Case,
	/// A primitive operation; bound to any number of methods, the compiler emits it inline.
	Op,
}

macro_rules! lang_keys {
	($($ns:ident $name:literal => $var:ident,)*) => {
		/// An item the compiler knows, bound in source with `![lang = "ns::name"]`.
		#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Encode, Decode)]
		pub enum LangKey {
			$($var,)*
		}

		impl LangKey {
			pub const ALL: &[LangKey] = &[$(LangKey::$var,)*];

			pub fn name(self) -> &'static str {
				match self {
					$(LangKey::$var => $name,)*
				}
			}

			pub fn ns(self) -> LangNs {
				match self {
					$(LangKey::$var => LangNs::$ns,)*
				}
			}
		}
	};
}

lang_keys! {
	Type "type::bool" => TypeBool,
	Type "type::char" => TypeChar,
	Type "type::str" => TypeStr,
	Type "type::isize" => TypeIsize,
	Type "type::usize" => TypeUsize,
	Type "type::i8" => TypeI8,
	Type "type::i16" => TypeI16,
	Type "type::i32" => TypeI32,
	Type "type::i64" => TypeI64,
	Type "type::i128" => TypeI128,
	Type "type::u8" => TypeU8,
	Type "type::u16" => TypeU16,
	Type "type::u32" => TypeU32,
	Type "type::u64" => TypeU64,
	Type "type::u128" => TypeU128,
	Type "type::f16" => TypeF16,
	Type "type::f32" => TypeF32,
	Type "type::f64" => TypeF64,
	Type "type::f128" => TypeF128,
	Type "type::Ordering" => TypeOrdering,
	Type "type::Option" => TypeOption,
	Type "type::Result" => TypeResult,
	Type "type::Range" => TypeRange,
	Type "type::RangeInclusive" => TypeRangeInclusive,
	Type "type::UnsafeCell" => TypeUnsafeCell,
	Type "type::NonZero" => TypeNonZero,
	Type "type::NonNull" => TypeNonNull,
	Type "type::Atomic" => TypeAtomic,
	Type "type::SimdMask" => TypeSimdMask,
	Type "type::AtomicOrdering" => TypeAtomicOrdering,
	Type "type::vec2" => TypeVec2,
	Type "type::vec3" => TypeVec3,
	Type "type::vec4" => TypeVec4,
	Type "type::mat2" => TypeMat2,
	Type "type::mat3" => TypeMat3,
	Type "type::mat4" => TypeMat4,
	Type "type::Texture2D" => TypeTexture2D,
	Type "type::Texture3D" => TypeTexture3D,
	Type "type::TextureCube" => TypeTextureCube,
	Type "type::Sampler" => TypeSampler,
	Type "type::RWTexture2D" => TypeRWTexture2D,
	Type "type::RWTexture3D" => TypeRWTexture3D,
	Type "type::format::rgba8" => TypeFormatRgba8,
	Type "type::format::rgba8_snorm" => TypeFormatRgba8Snorm,
	Type "type::format::rgba16f" => TypeFormatRgba16f,
	Type "type::format::rgba32f" => TypeFormatRgba32f,
	Type "type::format::r32f" => TypeFormatR32f,
	Type "type::format::r32ui" => TypeFormatR32ui,
	Type "type::format::r32i" => TypeFormatR32i,

	Trait "trait::Add" => TraitAdd,
	Trait "trait::Sub" => TraitSub,
	Trait "trait::Mul" => TraitMul,
	Trait "trait::Div" => TraitDiv,
	Trait "trait::Rem" => TraitRem,
	Trait "trait::AddSat" => TraitAddSat,
	Trait "trait::SubSat" => TraitSubSat,
	Trait "trait::MulSat" => TraitMulSat,
	Trait "trait::AddAssign" => TraitAddAssign,
	Trait "trait::SubAssign" => TraitSubAssign,
	Trait "trait::MulAssign" => TraitMulAssign,
	Trait "trait::DivAssign" => TraitDivAssign,
	Trait "trait::RemAssign" => TraitRemAssign,
	Trait "trait::BitAnd" => TraitBitAnd,
	Trait "trait::BitOr" => TraitBitOr,
	Trait "trait::BitXor" => TraitBitXor,
	Trait "trait::Shl" => TraitShl,
	Trait "trait::Shr" => TraitShr,
	Trait "trait::BitAndAssign" => TraitBitAndAssign,
	Trait "trait::BitOrAssign" => TraitBitOrAssign,
	Trait "trait::BitXorAssign" => TraitBitXorAssign,
	Trait "trait::ShlAssign" => TraitShlAssign,
	Trait "trait::ShrAssign" => TraitShrAssign,
	Trait "trait::Neg" => TraitNeg,
	Trait "trait::Not" => TraitNot,
	Trait "trait::Deref" => TraitDeref,
	Trait "trait::Index" => TraitIndex,
	Trait "trait::Call" => TraitCall,
	Trait "trait::PartialEq" => TraitPartialEq,
	Trait "trait::Eq" => TraitEq,
	Trait "trait::PartialOrd" => TraitPartialOrd,
	Trait "trait::Ord" => TraitOrd,
	Trait "trait::From" => TraitFrom,
	Trait "trait::TryFrom" => TraitTryFrom,
	Trait "trait::Iterator" => TraitIterator,
	Trait "trait::IntoIterator" => TraitIntoIterator,
	Trait "trait::Copy" => TraitCopy,
	Trait "trait::Drop" => TraitDrop,

	Case "case::none" => CaseNone,
	Case "case::some" => CaseSome,
	Case "case::ok" => CaseOk,
	Case "case::err" => CaseErr,

	Fn "fn::size_of" => FnSizeOf,
	Fn "fn::align_of" => FnAlignOf,
	Fn "fn::trap" => FnTrap,
	Fn "fn::syscall0" => FnSyscall0,
	Fn "fn::syscall1" => FnSyscall1,
	Fn "fn::syscall2" => FnSyscall2,
	Fn "fn::syscall3" => FnSyscall3,
	Fn "fn::syscall4" => FnSyscall4,
	Fn "fn::syscall5" => FnSyscall5,
	Fn "fn::syscall6" => FnSyscall6,
	Fn "fn::gpu::vertex_id" => FnGpuVertexId,
	Fn "fn::gpu::instance_id" => FnGpuInstanceId,
	Fn "fn::gpu::frag_coord" => FnGpuFragCoord,
	Fn "fn::gpu::front_facing" => FnGpuFrontFacing,
	Fn "fn::gpu::global_invocation_id" => FnGpuGlobalInvocationId,
	Fn "fn::gpu::local_invocation_id" => FnGpuLocalInvocationId,
	Fn "fn::gpu::local_invocation_index" => FnGpuLocalInvocationIndex,
	Fn "fn::gpu::workgroup_id" => FnGpuWorkgroupId,
	Fn "fn::gpu::num_workgroups" => FnGpuNumWorkgroups,
	Fn "fn::gpu::discard" => FnGpuDiscard,
	Fn "fn::gpu::subgroup_size" => FnGpuSubgroupSize,
	Fn "fn::gpu::subgroup_invocation_id" => FnGpuSubgroupInvocationId,
	Fn "fn::gpu::barrier" => FnGpuBarrier,
	Fn "fn::gpu::storage_barrier" => FnGpuStorageBarrier,
	Fn "fn::subgroup::elect" => FnSubgroupElect,

	Op "fn::int::add" => OpIntAdd,
	Op "fn::int::sub" => OpIntSub,
	Op "fn::int::mul" => OpIntMul,
	Op "fn::int::div" => OpIntDiv,
	Op "fn::int::rem" => OpIntRem,
	Op "fn::int::add_assign" => OpIntAddAssign,
	Op "fn::int::sub_assign" => OpIntSubAssign,
	Op "fn::int::mul_assign" => OpIntMulAssign,
	Op "fn::int::div_assign" => OpIntDivAssign,
	Op "fn::int::rem_assign" => OpIntRemAssign,
	Op "fn::int::eq" => OpIntEq,
	Op "fn::int::ne" => OpIntNe,
	Op "fn::int::lt" => OpIntLt,
	Op "fn::int::le" => OpIntLe,
	Op "fn::int::gt" => OpIntGt,
	Op "fn::int::ge" => OpIntGe,
	Op "fn::int::bitand" => OpIntBitand,
	Op "fn::int::bitor" => OpIntBitor,
	Op "fn::int::bitxor" => OpIntBitxor,
	Op "fn::int::shl" => OpIntShl,
	Op "fn::int::shr" => OpIntShr,
	Op "fn::int::bitand_assign" => OpIntBitandAssign,
	Op "fn::int::bitor_assign" => OpIntBitorAssign,
	Op "fn::int::bitxor_assign" => OpIntBitxorAssign,
	Op "fn::int::shl_assign" => OpIntShlAssign,
	Op "fn::int::shr_assign" => OpIntShrAssign,
	Op "fn::int::neg" => OpIntNeg,
	Op "fn::int::not" => OpIntNot,
	Op "fn::int::abs" => OpIntAbs,
	Op "fn::int::min" => OpIntMin,
	Op "fn::int::max" => OpIntMax,
	Op "fn::int::clamp" => OpIntClamp,
	Op "fn::int::wrapping_add" => OpIntWrappingAdd,
	Op "fn::int::wrapping_sub" => OpIntWrappingSub,
	Op "fn::int::wrapping_mul" => OpIntWrappingMul,
	Op "fn::int::saturating_add" => OpIntSaturatingAdd,
	Op "fn::int::saturating_sub" => OpIntSaturatingSub,
	Op "fn::int::saturating_mul" => OpIntSaturatingMul,
	Op "fn::int::checked_add" => OpIntCheckedAdd,
	Op "fn::int::checked_sub" => OpIntCheckedSub,
	Op "fn::int::checked_mul" => OpIntCheckedMul,
	Op "fn::int::swap_bytes" => OpIntSwapBytes,
	Op "fn::endian::pack" => OpEndianPack,
	Op "fn::endian::pack_swapped" => OpEndianPackSwapped,
	Op "fn::endian::unpack" => OpEndianUnpack,
	Op "fn::endian::unpack_swapped" => OpEndianUnpackSwapped,
	Op "fn::float::add" => OpFloatAdd,
	Op "fn::float::sub" => OpFloatSub,
	Op "fn::float::mul" => OpFloatMul,
	Op "fn::float::div" => OpFloatDiv,
	Op "fn::float::rem" => OpFloatRem,
	Op "fn::float::add_assign" => OpFloatAddAssign,
	Op "fn::float::sub_assign" => OpFloatSubAssign,
	Op "fn::float::mul_assign" => OpFloatMulAssign,
	Op "fn::float::div_assign" => OpFloatDivAssign,
	Op "fn::float::rem_assign" => OpFloatRemAssign,
	Op "fn::float::eq" => OpFloatEq,
	Op "fn::float::ne" => OpFloatNe,
	Op "fn::float::lt" => OpFloatLt,
	Op "fn::float::le" => OpFloatLe,
	Op "fn::float::gt" => OpFloatGt,
	Op "fn::float::ge" => OpFloatGe,
	Op "fn::float::neg" => OpFloatNeg,
	Op "fn::float::abs" => OpFloatAbs,
	Op "fn::float::sqrt" => OpFloatSqrt,
	Op "fn::float::floor" => OpFloatFloor,
	Op "fn::float::ceil" => OpFloatCeil,
	Op "fn::float::sin" => OpFloatSin,
	Op "fn::float::cos" => OpFloatCos,
	Op "fn::float::exp" => OpFloatExp,
	Op "fn::float::exp2" => OpFloatExp2,
	Op "fn::float::log" => OpFloatLog,
	Op "fn::float::log2" => OpFloatLog2,
	Op "fn::gpu::fwidth" => OpGpuFwidth,
	Op "fn::gpu::nonuniform" => OpGpuNonUniform,
	Op "fn::gpu::ptr_to_bits" => OpGpuPtrToBits,
	Op "fn::gpu::ptr_from_bits" => OpGpuPtrFromBits,
	Fn "fn::atomic::fence" => FnAtomicFence,
	Op "fn::atomic::load" => OpAtomicLoad,
	Op "fn::atomic::store" => OpAtomicStore,
	Op "fn::atomic::add" => OpAtomicAdd,
	Op "fn::atomic::sub" => OpAtomicSub,
	Op "fn::atomic::min" => OpAtomicMin,
	Op "fn::atomic::max" => OpAtomicMax,
	Op "fn::atomic::and" => OpAtomicAnd,
	Op "fn::atomic::or" => OpAtomicOr,
	Op "fn::atomic::xor" => OpAtomicXor,
	Op "fn::atomic::exchange" => OpAtomicExchange,
	Op "fn::atomic::compare_exchange" => OpAtomicCompareExchange,
	Op "fn::subgroup::add" => OpSubgroupAdd,
	Op "fn::subgroup::min" => OpSubgroupMin,
	Op "fn::subgroup::max" => OpSubgroupMax,
	Op "fn::subgroup::all" => OpSubgroupAll,
	Op "fn::subgroup::any" => OpSubgroupAny,
	Op "fn::subgroup::broadcast_first" => OpSubgroupBroadcastFirst,
	Op "fn::subgroup::shuffle" => OpSubgroupShuffle,
	Op "fn::tex::sample" => OpTexSample,
	Op "fn::tex::sample_lod" => OpTexSampleLod,
	Op "fn::tex::sample_lod_offset" => OpTexSampleLodOffset,
	Op "fn::tex::sample_grad" => OpTexSampleGrad,
	Op "fn::tex::sample_cmp" => OpTexSampleCmp,
	Op "fn::tex::gather" => OpTexGather,
	Op "fn::tex::fetch" => OpTexFetch,
	Op "fn::tex::size" => OpTexSize,
	Op "fn::tex::load" => OpTexLoad,
	Op "fn::tex::store" => OpTexStore,
	Op "fn::gpu::dpdx" => OpGpuDpdx,
	Op "fn::gpu::dpdy" => OpGpuDpdy,
	Op "fn::float::min" => OpFloatMin,
	Op "fn::float::max" => OpFloatMax,
	Op "fn::float::clamp" => OpFloatClamp,
	Op "fn::float::to_bits" => OpFloatToBits,
	Op "fn::int::bits_to_float" => OpIntBitsToFloat,
	Op "fn::vec::add" => OpVecAdd,
	Op "fn::vec::sub" => OpVecSub,
	Op "fn::vec::mul" => OpVecMul,
	Op "fn::vec::div" => OpVecDiv,
	Op "fn::vec::rem" => OpVecRem,
	Op "fn::vec::add_assign" => OpVecAddAssign,
	Op "fn::vec::sub_assign" => OpVecSubAssign,
	Op "fn::vec::mul_assign" => OpVecMulAssign,
	Op "fn::vec::div_assign" => OpVecDivAssign,
	Op "fn::vec::rem_assign" => OpVecRemAssign,
	Op "fn::vec::neg" => OpVecNeg,
	Op "fn::vec::splat" => OpVecSplat,
	Op "fn::vec::dot" => OpVecDot,
	Op "fn::vec::cross" => OpVecCross,
	Op "fn::vec::length" => OpVecLength,
	Op "fn::vec::normalize" => OpVecNormalize,
	Op "fn::vec::distance" => OpVecDistance,
	Op "fn::vec::reflect" => OpVecReflect,
	Op "fn::mat::mul_vec" => OpMatMulVec,
	Op "fn::mat::vec_mul" => OpMatVecMul,
	Op "fn::mat::mul" => OpMatMul,
	Op "fn::mat::transpose" => OpMatTranspose,
	Op "fn::bool::eq" => OpBoolEq,
	Op "fn::bool::ne" => OpBoolNe,
	Op "fn::bool::bitand" => OpBoolBitand,
	Op "fn::bool::bitor" => OpBoolBitor,
	Op "fn::bool::bitxor" => OpBoolBitxor,
	Op "fn::bool::not" => OpBoolNot,
	Op "fn::char::eq" => OpCharEq,
	Op "fn::char::ne" => OpCharNe,
	Op "fn::char::lt" => OpCharLt,
	Op "fn::char::le" => OpCharLe,
	Op "fn::char::gt" => OpCharGt,
	Op "fn::char::ge" => OpCharGe,
	Op "fn::ptr::eq" => OpPtrEq,
	Op "fn::ptr::ne" => OpPtrNe,
	Op "fn::ptr::lt" => OpPtrLt,
	Op "fn::ptr::le" => OpPtrLe,
	Op "fn::ptr::gt" => OpPtrGt,
	Op "fn::ptr::ge" => OpPtrGe,
	Op "fn::str::len" => OpStrLen,
	Op "fn::str::ptr" => OpStrPtr,
	Op "fn::str::as_bytes" => OpStrAsBytes,
	Op "fn::slice::len" => OpSliceLen,
	Op "fn::slice::ptr" => OpSlicePtr,
	Op "fn::slice::mut_ptr" => OpSliceMutPtr,
	Op "fn::slice::from_raw" => OpSliceFromRaw,
	Op "fn::enum::eq" => OpEnumEq,
	Op "fn::enum::ne" => OpEnumNe,
	Op "fn::struct::eq" => OpStructEq,
	Op "fn::struct::ne" => OpStructNe,
	Op "fn::flags::eq" => OpFlagsEq,
	Op "fn::flags::ne" => OpFlagsNe,
	Op "fn::flags::bitand" => OpFlagsBitand,
	Op "fn::flags::bitor" => OpFlagsBitor,
	Op "fn::flags::bitxor" => OpFlagsBitxor,
	Op "fn::flags::bitand_assign" => OpFlagsBitandAssign,
	Op "fn::flags::bitor_assign" => OpFlagsBitorAssign,
	Op "fn::flags::bitxor_assign" => OpFlagsBitxorAssign,
	Op "fn::flags::not" => OpFlagsNot,
	Op "fn::simd::splat" => OpSimdSplat,
	Op "fn::simd::zero" => OpSimdZero,
	Op "fn::simd::lanes" => OpSimdLanes,
	Op "fn::simd::from_array" => OpSimdFromArray,
	Op "fn::simd::to_array" => OpSimdToArray,
	Op "fn::simd::load" => OpSimdLoad,
	Op "fn::simd::store" => OpSimdStore,
	Op "fn::simd::load_masked" => OpSimdLoadMasked,
	Op "fn::simd::store_masked" => OpSimdStoreMasked,
	Op "fn::simd::while_lt" => OpSimdWhileLt,
	Op "fn::simd::eq" => OpSimdEq,
	Op "fn::simd::ne" => OpSimdNe,
	Op "fn::simd::lt" => OpSimdLt,
	Op "fn::simd::le" => OpSimdLe,
	Op "fn::simd::gt" => OpSimdGt,
	Op "fn::simd::ge" => OpSimdGe,
	Op "fn::simd::select" => OpSimdSelect,
	Op "fn::simd::any" => OpSimdAny,
	Op "fn::simd::all" => OpSimdAll,
	Op "fn::simd::to_bitmask" => OpSimdToBitmask,
	Op "fn::simd::fma" => OpSimdFma,
	Op "fn::simd::abs" => OpSimdAbs,
	Op "fn::simd::sqrt" => OpSimdSqrt,
	Op "fn::simd::min" => OpSimdMin,
	Op "fn::simd::max" => OpSimdMax,
	Op "fn::simd::reduce_sum" => OpSimdReduceSum,
	Op "fn::simd::reduce_min" => OpSimdReduceMin,
	Op "fn::simd::reduce_max" => OpSimdReduceMax,
	Op "fn::simd::reduce_and" => OpSimdReduceAnd,
	Op "fn::simd::reduce_or" => OpSimdReduceOr,
	Op "fn::simd::reduce_xor" => OpSimdReduceXor,
	Op "fn::simd::extract" => OpSimdExtract,
	Op "fn::simd::insert" => OpSimdInsert,
	Op "fn::simd::add" => OpSimdAdd,
	Op "fn::simd::sub" => OpSimdSub,
	Op "fn::simd::mul" => OpSimdMul,
	Op "fn::simd::div" => OpSimdDiv,
	Op "fn::simd::rem" => OpSimdRem,
	Op "fn::simd::saturating_add" => OpSimdAddSat,
	Op "fn::simd::saturating_sub" => OpSimdSubSat,
	Op "fn::simd::saturating_mul" => OpSimdMulSat,
	Op "fn::simd::bitand" => OpSimdBitAnd,
	Op "fn::simd::bitor" => OpSimdBitOr,
	Op "fn::simd::bitxor" => OpSimdBitXor,
	Op "fn::simd::shl" => OpSimdShl,
	Op "fn::simd::shr" => OpSimdShr,
	Op "fn::simd::neg" => OpSimdNeg,
	Op "fn::simd::not" => OpSimdNot,
}

impl LangKey {
	/// A texture, sampler or storage image: bound to a descriptor and taken by value.
	pub fn is_resource(self) -> bool {
		matches!(
			self,
			Self::TypeTexture2D
				| Self::TypeTexture3D
				| Self::TypeTextureCube
				| Self::TypeSampler
				| Self::TypeRWTexture2D
				| Self::TypeRWTexture3D
		)
	}

	/// A texel format of a storage image.
	pub fn is_format(self) -> bool {
		matches!(
			self,
			Self::TypeFormatRgba8
				| Self::TypeFormatRgba8Snorm
				| Self::TypeFormatRgba16f
				| Self::TypeFormatRgba32f
				| Self::TypeFormatR32f
				| Self::TypeFormatR32ui
				| Self::TypeFormatR32i
		)
	}

	/// The number of components of a `type::vecN` or of columns of a `type::matN`.
	pub fn vec_len(self) -> Option<u32> {
		match self {
			Self::TypeVec2 => Some(2),
			Self::TypeVec3 => Some(3),
			Self::TypeVec4 => Some(4),
			_ => None,
		}
	}

	pub fn mat_len(self) -> Option<u32> {
		match self {
			Self::TypeMat2 => Some(2),
			Self::TypeMat3 => Some(3),
			Self::TypeMat4 => Some(4),
			_ => None,
		}
	}

	/// The `type::vecN` the columns of a `type::matN` are.
	pub fn mat_column(self) -> Option<Self> {
		match self {
			Self::TypeMat2 => Some(Self::TypeVec2),
			Self::TypeMat3 => Some(Self::TypeVec3),
			Self::TypeMat4 => Some(Self::TypeVec4),
			_ => None,
		}
	}

	pub fn parse(name: &str) -> Option<Self> {
		Self::ALL.iter().copied().find(|k| k.name() == name)
	}

	/// The type the compiler defines for a `using` bound to this key without a type of its own.
	pub fn builtin_type(self) -> Option<TypeKind> {
		Some(match self {
			Self::TypeBool => TypeKind::Bool,
			Self::TypeChar => TypeKind::Char,
			Self::TypeStr => TypeKind::Str,
			Self::TypeIsize => TypeKind::ArchInt(true),
			Self::TypeUsize => TypeKind::ArchInt(false),
			Self::TypeI8 => TypeKind::Int(8, true),
			Self::TypeI16 => TypeKind::Int(16, true),
			Self::TypeI32 => TypeKind::Int(32, true),
			Self::TypeI64 => TypeKind::Int(64, true),
			Self::TypeI128 => TypeKind::Int(128, true),
			Self::TypeU8 => TypeKind::Int(8, false),
			Self::TypeU16 => TypeKind::Int(16, false),
			Self::TypeU32 => TypeKind::Int(32, false),
			Self::TypeU64 => TypeKind::Int(64, false),
			Self::TypeU128 => TypeKind::Int(128, false),
			Self::TypeF16 => TypeKind::Float(16),
			Self::TypeF32 => TypeKind::Float(32),
			Self::TypeF64 => TypeKind::Float(64),
			Self::TypeF128 => TypeKind::Float(128),
			_ => return None,
		})
	}
}


impl PrimTypes {
	/// Creates the primitive types in the crate that defines them; its `![lang]` bodiless
	/// `using` items then name these types.
	pub fn create(cre: &mut Krate) -> Self {
		let mut ty = |kind: TypeKind| {
			let layout = match kind {
				TypeKind::Str => Layout::DST,
				TypeKind::Never => Layout::new_inhabited(),
				_ => Layout::STATIC,
			};
			cre.push(Type {
				kind,
				layout,
				attr: TypeAttr::empty(),
			})
		};
		let b = |key: LangKey| key.builtin_type().unwrap();

		Self {
			ty_type: ty(TypeKind::GenericSelfType),
			ty_generic_self_type: ty(TypeKind::GenericSelfType),
			ty_error: ty(TypeKind::Error),
			ty_unit: ty(TypeKind::Unit),
			ty_never: ty(TypeKind::Never),
			ty_bool: ty(b(LangKey::TypeBool)),
			ty_char: ty(b(LangKey::TypeChar)),
			ty_str: ty(b(LangKey::TypeStr)),
			ty_isize: ty(b(LangKey::TypeIsize)),
			ty_usize: ty(b(LangKey::TypeUsize)),
			ty_i8: ty(b(LangKey::TypeI8)),
			ty_i16: ty(b(LangKey::TypeI16)),
			ty_i32: ty(b(LangKey::TypeI32)),
			ty_i64: ty(b(LangKey::TypeI64)),
			ty_i128: ty(b(LangKey::TypeI128)),
			ty_u8: ty(b(LangKey::TypeU8)),
			ty_u16: ty(b(LangKey::TypeU16)),
			ty_u32: ty(b(LangKey::TypeU32)),
			ty_u64: ty(b(LangKey::TypeU64)),
			ty_u128: ty(b(LangKey::TypeU128)),
			ty_f16: ty(b(LangKey::TypeF16)),
			ty_f32: ty(b(LangKey::TypeF32)),
			ty_f64: ty(b(LangKey::TypeF64)),
			ty_f128: ty(b(LangKey::TypeF128)),
		}
	}

	/// The primitive type with this kind, e.g. for a literal type fixed by inference.
	pub fn of_kind(&self, kind: TypeKind) -> Option<TypeId> {
		Some(match kind {
			TypeKind::Bool => self.ty_bool,
			TypeKind::Char => self.ty_char,
			TypeKind::ArchInt(true) => self.ty_isize,
			TypeKind::ArchInt(false) => self.ty_usize,
			TypeKind::Int(8, true) => self.ty_i8,
			TypeKind::Int(16, true) => self.ty_i16,
			TypeKind::Int(32, true) => self.ty_i32,
			TypeKind::Int(64, true) => self.ty_i64,
			TypeKind::Int(128, true) => self.ty_i128,
			TypeKind::Int(8, false) => self.ty_u8,
			TypeKind::Int(16, false) => self.ty_u16,
			TypeKind::Int(32, false) => self.ty_u32,
			TypeKind::Int(64, false) => self.ty_u64,
			TypeKind::Int(128, false) => self.ty_u128,
			TypeKind::Float(16) => self.ty_f16,
			TypeKind::Float(32) => self.ty_f32,
			TypeKind::Float(64) => self.ty_f64,
			TypeKind::Float(128) => self.ty_f128,
			_ => return None,
		})
	}

	pub fn by_key(&self, key: LangKey) -> Option<TypeId> {
		Some(match key {
			LangKey::TypeBool => self.ty_bool,
			LangKey::TypeChar => self.ty_char,
			LangKey::TypeStr => self.ty_str,
			LangKey::TypeIsize => self.ty_isize,
			LangKey::TypeUsize => self.ty_usize,
			LangKey::TypeI8 => self.ty_i8,
			LangKey::TypeI16 => self.ty_i16,
			LangKey::TypeI32 => self.ty_i32,
			LangKey::TypeI64 => self.ty_i64,
			LangKey::TypeI128 => self.ty_i128,
			LangKey::TypeU8 => self.ty_u8,
			LangKey::TypeU16 => self.ty_u16,
			LangKey::TypeU32 => self.ty_u32,
			LangKey::TypeU64 => self.ty_u64,
			LangKey::TypeU128 => self.ty_u128,
			LangKey::TypeF16 => self.ty_f16,
			LangKey::TypeF32 => self.ty_f32,
			LangKey::TypeF64 => self.ty_f64,
			LangKey::TypeF128 => self.ty_f128,
			_ => return None,
		})
	}
}
