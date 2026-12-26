// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::Summary;
use qwc_hir::{self as hir, CID};
use qwc_lir::{self as lir, LayoutInfo};
use qwc_mir as mir;
use qwc_mir_gen::TypeConv;
use qwc_string_interner::StrInterner;

use qwc_target::DialectOption;
use rustc_hash::{FxHashMap, FxHashSet};

use qwc_resolve::ExportMap;

use crate::{SymbLow, ty_interner::TypeInterner};


pub struct Ctx<'ast, 'hir, 'mir, 'a> {
	/// The crate of the body that is lowered.
	pub src: &'hir hir::Krate,
	/// The crate that is compiled.
	pub home: &'hir hir::Krate,
	pub deps: &'hir hir::Deps,
	pub mir: Option<&'hir mir::Krate>,
	pub conv: TypeConv<'hir>,
	pub sin: &'ast StrInterner,
	pub cre: &'mir mut lir::Krate,
	pub tin: &'mir mut TypeInterner<'a>,
	pub cmap: &'mir mut CacheMap,
	pub dialect: DialectOption,
	pub simd_bits: u32,
	pub simd_tier: Option<lir::SimdTier>,
	pub expmaps: FxHashMap<CID, &'hir ExportMap>,
}

impl<'ast, 'hir, 'mir, 'a> Ctx<'ast, 'hir, 'mir, 'a> {
	pub fn get_krate(&self, cid: hir::CID) -> &hir::Krate {
		if cid == self.src.cid() {
			self.src
		} else if cid == self.home.cid() {
			self.home
		} else {
			self.deps.get(cid)
		}
	}

	pub fn get<T: hir::HirKind + hir::GetApi<T>>(&self, id: hir::HirId<T>) -> &T {
		self.get_krate(id.cid()).get(id)
	}

	pub fn get_symbol(&self, id: hir::ItemId) -> Option<&str> {
		self.expmaps.get(&id.cid()).and_then(|exp| exp.symbol(&id))
	}
}

pub struct CacheMap {
	pub(crate) cache_type: FxHashMap<mir::TypeId, lir::TypeId>,
	pub(crate) cache_item: FxHashMap<hir::ItemId, Option<lir::SymbId>>,
	pub(crate) cache_tier_item: FxHashMap<(hir::ItemId, lir::SimdTier), Option<lir::SymbId>>,
	pub(crate) cache_vmt: FxHashMap<(mir::TypeId, mir::TypeId), lir::SymbId>,
	pub(crate) cache_variant: FxHashMap<mir::TypeId, crate::niche::VariantEncoding>,
	pub(crate) lowering_types: FxHashSet<mir::TypeId>,
}


pub struct LGen;

impl<'ast, 'hir, 'a> LGen {
	#[allow(clippy::too_many_arguments)]
	pub fn low(
		src: &'hir hir::Krate,
		deps: &'hir hir::Deps,
		mir: Option<&'hir mir::Krate>,
		sin: &'ast StrInterner,
		layinfo: &'a LayoutInfo,
		expmaps: &'hir [ExportMap],
		dialect: DialectOption,
	) -> (Option<lir::Krate>, Summary) {
		let mut cre = lir::Krate::default();
		let mut sum = Summary::new();
		let mut tin = TypeInterner::new(&mut cre, layinfo);
		let mut cmap = CacheMap {
			cache_type: FxHashMap::default(),
			cache_item: FxHashMap::default(),
			cache_tier_item: FxHashMap::default(),
			cache_vmt: FxHashMap::default(),
			cache_variant: FxHashMap::default(),
			lowering_types: Default::default(),
		};

		let root = src.root().unwrap();

		let expmaps = {
			let mut map = FxHashMap::default();

			for exp in expmaps {
				map.insert(exp.cid(), exp);
			}

			map
		};

		let mut ctx = Ctx {
			cre: &mut cre,
			tin: &mut tin,
			cmap: &mut cmap,
			dialect,
			simd_bits: 128,
			simd_tier: None,
			src,
			home: src,
			deps,
			conv: TypeConv::new(src, deps),
			mir,
			sin,
			expmaps,
		};

		let _ = SymbLow::low(&mut ctx, &mut sum, root);
		for &id in mir.iter().flat_map(|mir| &mir.reached) {
			let _ = SymbLow::low(&mut ctx, &mut sum, id);
		}

		(Some(cre), sum)
	}
}
