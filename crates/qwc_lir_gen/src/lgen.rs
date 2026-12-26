// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::collections::VecDeque;

use qwc_diagnostic::Summary;
use qwc_lir::{self as lir, LayoutInfo};
use qwc_mir as mir;
use qwc_string_interner::{Sid, StrInterner};
use qwc_target::DialectOption;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{SymbLow, niche::VariantEncoding, ty_interner::TypeInterner};


pub struct Ctx<'h, 'm, 'a> {
	pub mir: &'h mir::Krate,
	pub sin: &'h StrInterner,
	pub cre: &'m mut lir::Krate,
	pub tin: &'m mut TypeInterner<'a>,
	pub cmap: &'m mut CacheMap,
	pub dialect: DialectOption,
	/// The level of SIMD that what is lowered now may use; `None` for what every processor has.
	pub simd_tier: Option<lir::SimdTier>,
}

impl Ctx<'_, '_, '_> {
	/// How wide a `[T *]` is.
	pub fn simd_bits(&self) -> u32 {
		match self.simd_tier {
			None | Some(lir::SimdTier::Sse2) => 128,
			Some(lir::SimdTier::Avx2) => 256,
			Some(lir::SimdTier::Avx512) => 512,
		}
	}

	pub fn set_tier(&mut self, tier: Option<lir::SimdTier>) {
		if tier == self.simd_tier {
			return;
		}
		let types = self.cmap.other_types.remove(&tier).unwrap_or_default();
		let before = std::mem::replace(&mut self.cmap.types, types);
		self.cmap.other_types.insert(self.simd_tier, before);
		self.simd_tier = tier;
	}
}

/// The types lowered so far, for one level of SIMD.
#[derive(Default)]
pub struct TypeCache {
	pub types: FxHashMap<mir::TypeId, lir::TypeId>,
	pub variants: FxHashMap<mir::TypeId, VariantEncoding>,
	/// Those that are being lowered.
	pub open: FxHashSet<mir::TypeId>,
}

/// What a symbol of MIR is lowered for.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Instance {
	pub id: mir::SymId,
	pub tier: Option<lir::SimdTier>,
	/// How the memory is laid out that each parameter points to; empty for what the types say.
	pub layouts: Vec<lir::StructRule>,
}

#[derive(Default)]
pub struct CacheMap {
	pub types: TypeCache,
	pub other_types: FxHashMap<Option<lir::SimdTier>, TypeCache>,
	pub symbols: FxHashMap<Instance, lir::SymbId>,
	/// Functions whose bodies are still to be lowered.
	pub pending: VecDeque<(Instance, lir::SymbId)>,
	pub strs: FxHashMap<Sid, lir::SymbId>,
}


pub struct LGen;

impl LGen {
	pub fn low(
		mir: &mir::Krate,
		sin: &StrInterner,
		layinfo: &LayoutInfo,
		dialect: DialectOption,
	) -> (lir::Krate, Summary) {
		let mut cre = lir::Krate::default();
		let mut sum = Summary::new();
		let mut tin = TypeInterner::new(&mut cre, layinfo);
		let mut ctx = Ctx {
			mir,
			sin,
			cre: &mut cre,
			tin: &mut tin,
			cmap: &mut CacheMap::default(),
			dialect,
			simd_tier: None,
		};
		let _ = SymbLow::low_all(&mut ctx, &mut sum);
		(cre, sum)
	}
}
