// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use core::slice;

use qwc_arena::Arena;
use qwc_string_interner::Sid;
use rustc_hash::FxHashMap;

use crate::{
	AnyId, AnyRng, Block, BlokId, Inst, Rng, SymbId, Symbol, Type, TypeId, Value, ValueId,
	id::{InstId, LirId, LirKind, NodeKind, SpecAny},
};


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum SimdTier {
	Sse2,
	Avx2,
	Avx512,
}


#[derive(Default)]
pub struct Krate {
	// Arena
	list_type: Arena<Type>,
	list_symb: Arena<Symbol>,
	list_blok: Arena<Block>,
	list_inst: Arena<Inst>,
	list_valu: Arena<Value>,

	extra_data: (Arena<LirId<SpecAny>>, Arena<NodeKind>),

	// Symbol String
	symbols: Vec<String>,

	entries: Vec<crate::EntryPoint>,
	param_aliases: FxHashMap<SymbId, Vec<crate::ParamAlias>>,
	simd_tiers: FxHashMap<SymbId, SimdTier>,
	simd_dispatches: FxHashMap<SymbId, (SymbId, SymbId, SymbId)>,

	/// What the source calls a struct, for dumps.
	type_names: FxHashMap<TypeId, Sid>,
}


impl Krate {
	// Arena
	pub fn push<T: LirKind, P: PushApi<T>>(&mut self, obj: P) -> LirId<T> {
		P::push(self, obj)
	}
	pub fn get<I: GetApi>(&self, id: I) -> &I::Node {
		I::get(self, id)
	}
	pub fn get_mut<I: GetApi>(&mut self, id: I) -> &mut I::Node {
		I::get_mut(self, id)
	}


	pub fn entries(&self) -> &[crate::EntryPoint] {
		&self.entries
	}

	pub fn push_entry(&mut self, entry: crate::EntryPoint) {
		self.entries.push(entry);
	}

	pub fn name_type(&mut self, ty: TypeId, name: Sid) {
		if matches!(self.get(ty).kind, crate::TypeKind::Struct(..)) {
			self.type_names.entry(ty).or_insert(name);
		}
	}

	pub fn type_name(&self, ty: TypeId) -> Option<Sid> {
		self.type_names.get(&ty).copied()
	}

	pub fn set_param_alias(&mut self, symb: SymbId, aliases: Vec<crate::ParamAlias>) {
		self.param_aliases.insert(symb, aliases);
	}

	pub fn param_alias(&self, symb: SymbId) -> Option<&[crate::ParamAlias]> {
		self.param_aliases.get(&symb).map(Vec::as_slice)
	}

	pub fn set_simd_tier(&mut self, symb: SymbId, tier: SimdTier) {
		self.simd_tiers.insert(symb, tier);
	}

	pub fn simd_tier(&self, symb: SymbId) -> Option<SimdTier> {
		self.simd_tiers.get(&symb).copied()
	}

	pub fn set_simd_dispatch(&mut self, symb: SymbId, clones: (SymbId, SymbId, SymbId)) {
		self.simd_dispatches.insert(symb, clones);
	}

	pub fn simd_dispatch(&self, symb: SymbId) -> Option<(SymbId, SymbId, SymbId)> {
		self.simd_dispatches.get(&symb).copied()
	}

	// Extra
	pub fn extra<T: LirKind>(&mut self, vec: &[LirId<T>]) -> Rng<T> {
		let (ids, kds) = &mut self.extra_data;

		let vec = unsafe { slice::from_raw_parts(vec.as_ptr() as *const LirId<SpecAny>, vec.len()) };

		let irng = ids.extend_from_slice(vec);
		let krng = kds.extend_fill(T::kind(), vec.len());
		debug_assert_eq!(irng, krng);

		Rng::new(
			u32::try_from(irng.start).unwrap(),
			u32::try_from(irng.end).unwrap(),
		)
	}

	pub fn extra_any(&mut self, vec: &[AnyId]) -> AnyRng {
		let (ids, kds) = &mut self.extra_data;
		let start = ids.len();
		for any in vec {
			ids.push(any.id());
			kds.push(any.kind());
		}
		AnyRng::new(
			u32::try_from(start).unwrap(),
			u32::try_from(ids.len()).unwrap(),
		)
	}

	pub fn extra_get<T: LirKind>(&self, rng: Rng<T>) -> impl Iterator<Item = LirId<T>> {
		let (ids, kinds) = &self.extra_data;
		let range = rng.range();

		std::iter::zip(ids.range(range.clone()), kinds.range(range))
			.map(|(&id, &kind)| LirId::<T>::new_from((id, kind)))
	}

	pub fn extra_any_get(&self, rng: AnyRng) -> impl Iterator<Item = AnyId> {
		let (ids, kinds) = &self.extra_data;
		let range = rng.range();

		std::iter::zip(ids.range(range.clone()), kinds.range(range))
			.map(|(&id, &kind)| AnyId::new_from((id, kind)))
	}


	// Symbol
	pub fn sym(&mut self, str: &str) -> u32 {
		self.symbols.push(str.to_string());
		self.symbols.len() as u32 - 1
	}

	pub fn sym_str(&self, id: u32) -> &str {
		&self.symbols[id as usize]
	}

	pub fn symbols_len(&self) -> usize {
		self.list_symb.len()
	}

	pub fn types_len(&self) -> usize {
		self.list_type.len()
	}

	pub fn symbols(&self) -> impl Iterator<Item = &Symbol> {
		self.list_symb.iter()
	}

	pub fn type_ids(&self) -> impl Iterator<Item = TypeId> {
		(0..self.list_type.len() as u32).map(LirId::new)
	}

	pub fn types(&self) -> impl Iterator<Item = &Type> {
		self.list_type.iter()
	}


	// Size
	pub fn size_used<T: SizeApi>(&self) -> usize {
		T::size_used(self)
	}
	pub fn size_alloc<T: SizeApi>(&self) -> usize {
		T::size_alloc(self)
	}

	pub fn size_all_used(&self) -> usize {
		Self::size_used::<Type>(self)
			+ Self::size_used::<Symbol>(self)
			+ Self::size_used::<Block>(self)
			+ Self::size_used::<Inst>(self)
			+ Self::size_used::<Value>(self)
			+ Self::size_used::<AnyId>(self)
	}

	pub fn size_all_alloc(&self) -> usize {
		Self::size_alloc::<Type>(self)
			+ Self::size_alloc::<Symbol>(self)
			+ Self::size_alloc::<Block>(self)
			+ Self::size_alloc::<Inst>(self)
			+ Self::size_alloc::<Value>(self)
			+ Self::size_alloc::<AnyId>(self)
	}
}


// push & get
pub trait PushApi<T: LirKind> {
	fn push(krate: &mut Krate, obj: Self) -> LirId<T>;
}

pub trait GetApi {
	type Node;

	fn get(krate: &Krate, id: Self) -> &Self::Node;
	fn get_mut(krate: &mut Krate, id: Self) -> &mut Self::Node;
}

impl<T: LirKind> PushApi<T> for Type {
	fn push(krate: &mut Krate, obj: Self) -> LirId<T> {
		LirId::<T>::new(u32::try_from(krate.list_type.push(obj)).unwrap())
	}
}

impl GetApi for TypeId {
	type Node = Type;

	fn get(krate: &Krate, id: Self) -> &Self::Node {
		&krate.list_type[id.idx() as usize]
	}
	fn get_mut(krate: &mut Krate, id: Self) -> &mut Self::Node {
		&mut krate.list_type[id.idx() as usize]
	}
}

impl<T: LirKind> PushApi<T> for Symbol {
	fn push(krate: &mut Krate, obj: Self) -> LirId<T> {
		LirId::<T>::new(u32::try_from(krate.list_symb.push(obj)).unwrap())
	}
}

impl GetApi for SymbId {
	type Node = Symbol;

	fn get(krate: &Krate, id: Self) -> &Self::Node {
		&krate.list_symb[id.idx() as usize]
	}
	fn get_mut(krate: &mut Krate, id: Self) -> &mut Self::Node {
		&mut krate.list_symb[id.idx() as usize]
	}
}

impl<T: LirKind> PushApi<T> for Block {
	fn push(krate: &mut Krate, obj: Self) -> LirId<T> {
		LirId::<T>::new(u32::try_from(krate.list_blok.push(obj)).unwrap())
	}
}

impl GetApi for BlokId {
	type Node = Block;

	fn get(krate: &Krate, id: Self) -> &Self::Node {
		&krate.list_blok[id.idx() as usize]
	}
	fn get_mut(krate: &mut Krate, id: Self) -> &mut Self::Node {
		&mut krate.list_blok[id.idx() as usize]
	}
}

impl<T: LirKind> PushApi<T> for Inst {
	fn push(krate: &mut Krate, obj: Self) -> LirId<T> {
		LirId::<T>::new(u32::try_from(krate.list_inst.push(obj)).unwrap())
	}
}

impl GetApi for InstId {
	type Node = Inst;

	fn get(krate: &Krate, id: Self) -> &Self::Node {
		&krate.list_inst[id.idx() as usize]
	}
	fn get_mut(krate: &mut Krate, id: Self) -> &mut Self::Node {
		&mut krate.list_inst[id.idx() as usize]
	}
}

impl<T: LirKind> PushApi<T> for Value {
	fn push(krate: &mut Krate, obj: Self) -> LirId<T> {
		LirId::<T>::new(u32::try_from(krate.list_valu.push(obj)).unwrap())
	}
}

impl GetApi for ValueId {
	type Node = Value;

	fn get(krate: &Krate, id: Self) -> &Self::Node {
		&krate.list_valu[id.idx() as usize]
	}
	fn get_mut(krate: &mut Krate, id: Self) -> &mut Self::Node {
		&mut krate.list_valu[id.idx() as usize]
	}
}


// size api
pub trait SizeApi {
	fn size_used(cre: &Krate) -> usize;
	fn size_alloc(cre: &Krate) -> usize;
}

impl SizeApi for Type {
	fn size_used(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_type.len()
	}
	fn size_alloc(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_type.allocated_len()
	}
}

impl SizeApi for Symbol {
	fn size_used(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_symb.len()
	}
	fn size_alloc(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_symb.allocated_len()
	}
}

impl SizeApi for Block {
	fn size_used(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_blok.len()
	}
	fn size_alloc(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_blok.allocated_len()
	}
}

impl SizeApi for Inst {
	fn size_used(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_inst.len()
	}
	fn size_alloc(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_inst.allocated_len()
	}
}

impl SizeApi for Value {
	fn size_used(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_valu.len()
	}
	fn size_alloc(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_valu.allocated_len()
	}
}

impl SizeApi for AnyId {
	fn size_used(cre: &Krate) -> usize {
		(size_of::<LirId<SpecAny>>() * cre.extra_data.0.len())
			+ (size_of::<NodeKind>() * cre.extra_data.1.len())
	}
	fn size_alloc(cre: &Krate) -> usize {
		(size_of::<LirId<SpecAny>>() * cre.extra_data.0.allocated_len())
			+ (size_of::<NodeKind>() * cre.extra_data.1.allocated_len())
	}
}
