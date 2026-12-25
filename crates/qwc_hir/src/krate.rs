// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::{num::NonZero, slice};
use qwc_serial_macro::Encode;

use qwc_arena::Arena;
use qwc_string_interner::Sid;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
	AnyId, AnyRng, DefPath, DefPathId, Expr, ExprId, Item, ItemId, PrimTypes, Rng, Thing, ThingId,
	Type, TypeId,
	id::{HirId, HirKind, NodeKind, SpecAny},
};


#[derive(Debug, Copy, Clone, Encode, PartialEq, Eq, Hash)]
pub struct CID(pub(crate) NonZero<u16>);

impl CID {
	pub const fn as_u16(self) -> u16 {
		self.0.get()
	}
}

impl qwc_serial::Decoder for CID {
	fn decode(ctx: &mut qwc_serial::DecodeCtx) -> Result<Self, qwc_serial::DecodeErr> {
		let mut raw = u16::decode(ctx)?;
		if let Some(remap) = ctx.cid_remap {
			let known = usize::from(raw)
				.checked_sub(1)
				.and_then(|idx| remap.get(idx));
			raw = *known.ok_or(qwc_serial::DecodeErr::ImpossibleData)?;
		}
		let nz = NonZero::<u16>::new(raw).ok_or(qwc_serial::DecodeErr::ImpossibleData)?;
		Ok(CID(nz))
	}
}


#[derive(Default, Clone)]
pub struct Deps {
	imod: Vec<Krate>,
	prims: Option<PrimTypes>,
	indirect: Vec<CID>,
	size_bits: Option<u16>,
}

impl Deps {
	/// For a target whose `usize` has `bits` bits.
	pub fn with_size_bits(bits: u16) -> Self {
		Self {
			size_bits: Some(bits),
			..Self::default()
		}
	}

	pub fn size_bits(&self) -> u16 {
		self.size_bits.unwrap_or(64)
	}

	pub fn set_prims(&mut self, prims: PrimTypes) {
		self.prims = Some(prims);
	}

	pub fn prims(&self) -> Option<&PrimTypes> {
		self.prims.as_ref()
	}

	/// The crates only other dependencies ask for: their impls count, their names do not.
	pub fn set_indirect(&mut self, cids: Vec<CID>) {
		self.indirect = cids;
	}

	pub fn is_indirect(&self, cid: CID) -> bool {
		self.indirect.contains(&cid)
	}

	pub fn add(&mut self, cre: Krate) -> CID {
		self.imod.push(cre);

		CID(NonZero::<u16>::new(u16::try_from(self.imod.len()).unwrap()).unwrap())
	}

	pub fn get_next_id(&mut self) -> CID {
		CID(NonZero::<u16>::new(u16::try_from(self.imod.len() + 1).unwrap()).unwrap())
	}

	pub fn get(&self, cid: CID) -> &Krate {
		&self.imod[cid.0.get() as usize - 1]
	}

	pub fn get_mut(&mut self, cid: CID) -> &mut Krate {
		&mut self.imod[cid.0.get() as usize - 1]
	}

	pub fn iter(&self) -> impl Iterator<Item = &Krate> {
		self.imod.iter()
	}

	pub fn lang_item(&self, key: crate::LangKey) -> Option<ItemId> {
		self.imod.iter().find_map(|cre| cre.lang_item(key))
	}
}


pub trait LazyLoader: Send + Sync {
	fn load_type(&self, idx: usize) -> Type;
	fn load_expr(&self, idx: usize) -> Expr;
	fn load_item(&self, idx: usize) -> Item;
	fn load_thing(&self, idx: usize) -> Thing;
	fn load_dpath(&self, idx: usize) -> DefPath;
}

/// The impls, language items, shader interfaces, template locals and hidden nodes of a loaded
/// crate.
#[cfg(feature = "unit-internal")]
pub type UnitTables = (
	Vec<ItemId>,
	Vec<(crate::LangKey, ItemId)>,
	Vec<crate::ShaderMeta>,
	Vec<(ItemId, crate::LocalTable)>,
	Vec<AnyId>,
);

pub struct LazyKrateData {
	pub loader: std::sync::Arc<dyn LazyLoader>,
	pub types: Box<[std::sync::OnceLock<Type>]>,
	pub exprs: Box<[std::sync::OnceLock<Expr>]>,
	pub items: Box<[std::sync::OnceLock<Item>]>,
	pub thins: Box<[std::sync::OnceLock<Thing>]>,
	pub dpaths: Box<[std::sync::OnceLock<DefPath>]>,
	pub extra_ids: Vec<HirId<SpecAny>>,
	pub extra_kinds: Vec<NodeKind>,
	pub impl_items: Vec<ItemId>,
	pub lang_items: Vec<(crate::LangKey, ItemId)>,
	pub shader_meta: Vec<crate::ShaderMeta>,
	pub template_locals: FxHashMap<ItemId, crate::LocalTable>,
	pub hidden: FxHashSet<AnyId>,
}

#[derive(Clone)]
pub struct EagerData {
	list_type: Arena<Type>,
	list_expr: Arena<Expr>,
	list_item: Arena<Item>,
	list_thin: Arena<Thing>,
	list_dpath: Arena<DefPath>,
	extra_data: (Arena<HirId<SpecAny>>, Arena<NodeKind>),
	lang_items: Vec<(crate::LangKey, ItemId)>,
	shader_meta: Vec<crate::ShaderMeta>,
	local_tables: Vec<(ItemId, crate::LocalTable)>,
	local_index: FxHashMap<ItemId, usize>,
	positions: rustc_hash::FxHashMap<AnyId, qwc_diagnostic::Span>,
	reexports: Vec<(ItemId, Sid, crate::ReExport)>,
	hidden: Vec<AnyId>,
}

#[derive(Clone)]
pub enum KrateData {
	Eager(Box<EagerData>),
	Lazy(std::sync::Arc<LazyKrateData>),
}

#[derive(Clone)]
pub struct Krate {
	// Root
	root: Option<ItemId>,

	// cid
	cid: CID,

	data: KrateData,
}

impl Krate {
	// New
	pub fn new(cid: CID) -> Self {
		Self {
			root: None,
			cid,
			data: KrateData::Eager(Box::new(EagerData {
				list_type: Arena::new(),
				list_expr: Arena::new(),
				list_item: Arena::new(),
				list_thin: Arena::new(),
				list_dpath: Arena::new(),
				extra_data: (Arena::new(), Arena::new()),
				lang_items: Vec::new(),
				shader_meta: Vec::new(),
				local_tables: Vec::new(),
				local_index: Default::default(),
				positions: Default::default(),
				reexports: Vec::new(),
				hidden: Default::default(),
			})),
		}
	}

	#[cfg(feature = "unit-internal")]
	pub fn new_lazy(
		cid: CID,
		root: Option<ItemId>,
		loader: std::sync::Arc<dyn LazyLoader>,
		counts: (usize, usize, usize, usize, usize),
		extra_data: (Vec<HirId<SpecAny>>, Vec<NodeKind>),
		tables: UnitTables,
	) -> Self {
		let (t_cnt, e_cnt, i_cnt, th_cnt, d_cnt) = counts;
		let (impl_items, lang_items, shader_meta, template_locals, hidden) = tables;
		Self {
			root,
			cid,
			data: KrateData::Lazy(std::sync::Arc::new(LazyKrateData {
				loader,
				types: (0..t_cnt).map(|_| std::sync::OnceLock::new()).collect(),
				exprs: (0..e_cnt).map(|_| std::sync::OnceLock::new()).collect(),
				items: (0..i_cnt).map(|_| std::sync::OnceLock::new()).collect(),
				thins: (0..th_cnt).map(|_| std::sync::OnceLock::new()).collect(),
				dpaths: (0..d_cnt).map(|_| std::sync::OnceLock::new()).collect(),
				extra_ids: extra_data.0,
				extra_kinds: extra_data.1,
				impl_items,
				lang_items,
				shader_meta,
				template_locals: template_locals.into_iter().collect(),
				hidden: hidden.into_iter().collect(),
			})),
		}
	}

	pub fn cid(&self) -> CID {
		self.cid
	}

	// Root
	pub fn root(&self) -> Option<ItemId> {
		self.root
	}

	pub fn name(&self) -> Option<Sid> {
		let root = self.get(self.root?);
		match self.get(root.path) {
			DefPath::Root(sid) => Some(*sid),
			_ => root.name,
		}
	}

	pub fn set_root(&mut self, id: ItemId) {
		self.root = Some(id)
	}

	// Arena push & get
	pub fn push<T: HirKind, P: PushApi<T>>(&mut self, obj: P) -> HirId<T> {
		P::push(self, obj)
	}
	pub fn get<T: HirKind + GetApi<T>>(&self, id: HirId<T>) -> &T {
		T::get(self, id)
	}
	pub fn get_mut<T: HirKind + GetApi<T>>(&mut self, id: HirId<T>) -> &mut T {
		T::get_mut(self, id)
	}
	pub fn len<T: HirKind + IterApi<T>>(&self) -> usize {
		T::len(self)
	}
	pub fn is_empty<T: HirKind + IterApi<T>>(&self) -> bool {
		T::len(self) == 0
	}
	pub fn id_at<T: HirKind + IterApi<T>>(&self, idx: usize) -> HirId<T> {
		T::id_at(self, idx)
	}
	pub fn ids<T: HirKind + IterApi<T>>(&self) -> impl Iterator<Item = HirId<T>> + '_ {
		(0..T::len(self)).map(|idx| T::id_at(self, idx))
	}

	// Extra
	pub fn extra<T: HirKind>(&mut self, vec: &[HirId<T>]) -> Rng<T> {
		let eager = match &mut self.data {
			KrateData::Eager(eager) => eager,
			KrateData::Lazy(_) => panic!("cannot add extra to lazy krate"),
		};
		let (ids, kds) = &mut eager.extra_data;

		let vec = unsafe { slice::from_raw_parts(vec.as_ptr() as *const HirId<SpecAny>, vec.len()) };

		let irng = ids.extend_from_slice(vec);
		let krng = kds.extend_fill(T::kind(), vec.len());
		debug_assert_eq!(irng, krng);

		Rng::new(
			self.cid,
			u32::try_from(irng.start).unwrap(),
			u32::try_from(irng.end).unwrap(),
		)
	}

	pub fn extra_any(&mut self, vec: &[AnyId]) -> AnyRng {
		let eager = match &mut self.data {
			KrateData::Eager(eager) => eager,
			KrateData::Lazy(_) => panic!("cannot add extra to lazy krate"),
		};
		let (ids, kds) = &mut eager.extra_data;
		let start = ids.len();
		for any in vec {
			ids.push(any.id());
			kds.push(any.kind());
		}
		AnyRng::new(
			self.cid,
			u32::try_from(start).unwrap(),
			u32::try_from(ids.len()).unwrap(),
		)
	}

	pub fn extra_get<T: HirKind>(&self, rng: Rng<T>) -> Box<dyn Iterator<Item = HirId<T>> + '_> {
		assert_eq!(rng.cid(), self.cid);
		let range = rng.range();
		match &self.data {
			KrateData::Eager(eager) => {
				let (ids, kinds) = &eager.extra_data;
				Box::new(
					std::iter::zip(ids.range(range.clone()), kinds.range(range))
						.map(|(&id, &kind)| HirId::<T>::new_from((id, kind))),
				)
			}
			KrateData::Lazy(lazy) => Box::new(
				std::iter::zip(
					lazy.extra_ids[range.clone()].iter(),
					lazy.extra_kinds[range].iter(),
				)
				.map(|(&id, &kind)| HirId::<T>::new_from((id, kind))),
			),
		}
	}

	pub fn extra_any_get(&self, rng: AnyRng) -> Box<dyn Iterator<Item = AnyId> + '_> {
		assert_eq!(rng.cid(), self.cid);
		let range = rng.range();
		match &self.data {
			KrateData::Eager(eager) => {
				let (ids, kinds) = &eager.extra_data;
				Box::new(
					std::iter::zip(ids.range(range.clone()), kinds.range(range))
						.map(|(&id, &kind)| AnyId::new_from((id, kind))),
				)
			}
			KrateData::Lazy(lazy) => Box::new(
				std::iter::zip(
					lazy.extra_ids[range.clone()].iter(),
					lazy.extra_kinds[range].iter(),
				)
				.map(|(&id, &kind)| AnyId::new_from((id, kind))),
			),
		}
	}

	/// Records the locals of a function lowered in this crate; a loaded crate holds only those of
	/// its templates.
	pub fn set_locals(&mut self, item: ItemId, table: crate::LocalTable) {
		if let KrateData::Eager(eager) = &mut self.data {
			eager
				.local_index
				.entry(item)
				.or_insert(eager.local_tables.len());
			eager.local_tables.push((item, table));
		}
	}

	pub fn locals(&self, item: ItemId) -> Option<&crate::LocalTable> {
		match &self.data {
			KrateData::Eager(eager) => {
				let &idx = eager.local_index.get(&item)?;
				Some(&eager.local_tables[idx].1)
			}
			KrateData::Lazy(lazy) => lazy.template_locals.get(&item),
		}
	}

	/// The locals of the functions written in generic blocks, which dependents copy.
	pub fn template_locals(&self) -> Vec<(ItemId, &crate::LocalTable)> {
		self
			.templates()
			.into_iter()
			.filter_map(|id| Some((id, self.locals(id)?)))
			.collect()
	}

	/// The functions written in generic blocks.
	fn templates(&self) -> Vec<ItemId> {
		let mut out = vec![];
		for id in self.ids::<crate::Item>() {
			let crate::ItemKind::GenericNS { rng, .. } = self.get(id).kind else {
				continue;
			};
			for id in self.extra_get(rng) {
				match self.get(id).kind {
					crate::ItemKind::Impl { methods, .. } => out.extend(self.extra_get(methods)),
					_ => out.push(id),
				}
			}
		}
		out
	}

	/// Marks the items the templates use with `ItemAttr::Reached`.
	pub fn mark_reached(&mut self) {
		let mut work: Vec<ExprId> = self
			.templates()
			.into_iter()
			.filter(|id| id.cid() == self.cid())
			.filter_map(|id| match self.get(id).kind {
				crate::ItemKind::Function { expr, .. } => expr,
				_ => None,
			})
			.collect();
		let mut seen = rustc_hash::FxHashSet::default();
		while let Some(id) = work.pop() {
			if id.cid() != self.cid() || !seen.insert(id) {
				continue;
			}
			let kind = self.get(id).kind;
			if let crate::ExprKind::GlobalRef(item) = kind
				&& item.cid() == self.cid()
			{
				self.get_mut(item).attr |= crate::ItemAttr::Reached;
			}
			kind.for_each_child(self, |child| work.push(child));
		}
	}

	pub fn local_tables(&self) -> impl Iterator<Item = (ItemId, &crate::LocalTable)> {
		let list: &[(ItemId, crate::LocalTable)] = match &self.data {
			KrateData::Eager(eager) => &eager.local_tables,
			KrateData::Lazy(_) => &[],
		};
		list.iter().map(|(id, t)| (*id, t))
	}

	/// Records where a node lowered in this crate is declared; a loaded crate holds none.
	pub fn set_pos(&mut self, id: AnyId, pos: qwc_diagnostic::Span) {
		if let KrateData::Eager(eager) = &mut self.data {
			eager.positions.insert(id, pos);
		}
	}

	pub fn pos(&self, id: AnyId) -> Option<qwc_diagnostic::Span> {
		match &self.data {
			KrateData::Eager(eager) => eager.positions.get(&id).copied(),
			KrateData::Lazy(_) => None,
		}
	}

	pub fn impl_items(&self) -> Vec<ItemId> {
		match &self.data {
			KrateData::Eager(eager) => {
				let cid = self.cid;
				let mut list = Vec::new();
				for idx in 0..eager.list_item.len() {
					if matches!(eager.list_item[idx].kind, crate::ItemKind::Impl { .. }) {
						list.push(ItemId::new(cid, idx as u32));
					}
				}
				list
			}
			KrateData::Lazy(lazy) => lazy.impl_items.clone(),
		}
	}

	pub fn lang_items(&self) -> &[(crate::LangKey, ItemId)] {
		match &self.data {
			KrateData::Eager(eager) => &eager.lang_items,
			KrateData::Lazy(lazy) => &lazy.lang_items,
		}
	}

	pub fn lang_item(&self, key: crate::LangKey) -> Option<ItemId> {
		self
			.lang_items()
			.iter()
			.find_map(|&(k, id)| (k == key).then_some(id))
	}

	/// The key `item` is bound to, if any.
	pub fn lang_key_of(&self, item: ItemId) -> Option<crate::LangKey> {
		self
			.lang_items()
			.iter()
			.find_map(|&(k, id)| (id == item).then_some(k))
	}

	pub fn shader_meta(&self) -> &[crate::ShaderMeta] {
		match &self.data {
			KrateData::Eager(eager) => &eager.shader_meta,
			KrateData::Lazy(lazy) => &lazy.shader_meta,
		}
	}

	pub fn io_of(&self, owner: crate::IoOwner) -> Option<crate::IoAttr> {
		self.shader_meta().iter().find_map(|m| match *m {
			crate::ShaderMeta::Io { owner: o, attr } if o == owner => Some(attr),
			_ => None,
		})
	}

	/// The workgroup size of the compute entry point `item`.
	pub fn workgroup_of(&self, item: ItemId) -> Option<[u32; 3]> {
		self.shader_meta().iter().find_map(|m| match *m {
			crate::ShaderMeta::Workgroup { item: i, x, y, z } if i == item => Some([x, y, z]),
			_ => None,
		})
	}

	pub fn push_shader_meta(&mut self, meta: crate::ShaderMeta) {
		match &mut self.data {
			KrateData::Eager(eager) => eager.shader_meta.push(meta),
			KrateData::Lazy(_) => panic!("cannot add shader metadata to a loaded crate"),
		}
	}

	/// The names each namespace exports through `pub use`; a loaded crate has them in its exports.
	/// The names of the cases of an `enum`, `flags` or `variant`.
	pub fn member_names(&self, ty: crate::TypeId) -> Option<Vec<Sid>> {
		use crate::{Thing, TypeKind};

		let (TypeKind::ItemEnum { values: rng, .. }
		| TypeKind::ItemFlag { values: rng, .. }
		| TypeKind::ItemVariant { cases: rng, .. }) = self.get(ty).kind
		else {
			return None;
		};
		let name = |id| match *self.get(id) {
			Thing::NamedConst(name, _) | Thing::Case(name, ..) => name,
			_ => unreachable!(),
		};
		Some(self.extra_get(rng).map(name).collect())
	}

	pub fn reexports(&self) -> &[(ItemId, Sid, crate::ReExport)] {
		match &self.data {
			KrateData::Eager(eager) => &eager.reexports,
			KrateData::Lazy(_) => &[],
		}
	}

	pub fn push_reexport(&mut self, ns: ItemId, name: Sid, kind: crate::ReExport) {
		match &mut self.data {
			KrateData::Eager(eager) => eager.reexports.push((ns, name, kind)),
			KrateData::Lazy(_) => panic!("cannot add a re-export to a loaded crate"),
		}
	}

	/// Keeps a field or method to this crate.
	pub fn hide(&mut self, id: AnyId) {
		match &mut self.data {
			KrateData::Eager(eager) => eager.hidden.push(id),
			KrateData::Lazy(_) => panic!("cannot hide a node of a loaded crate"),
		}
	}

	pub fn is_hidden(&self, id: AnyId) -> bool {
		match &self.data {
			KrateData::Eager(eager) => eager.hidden.contains(&id),
			KrateData::Lazy(lazy) => lazy.hidden.contains(&id),
		}
	}

	/// What `hide` kept to this crate; a loaded crate only answers `is_hidden`.
	pub fn hidden(&self) -> &[AnyId] {
		match &self.data {
			KrateData::Eager(eager) => &eager.hidden,
			KrateData::Lazy(_) => &[],
		}
	}

	pub fn push_lang(&mut self, key: crate::LangKey, item: ItemId) {
		match &mut self.data {
			KrateData::Eager(eager) => eager.lang_items.push((key, item)),
			KrateData::Lazy(_) => panic!("cannot bind a lang item in a loaded crate"),
		}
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
			+ Self::size_used::<Expr>(self)
			+ Self::size_used::<Item>(self)
			+ Self::size_used::<Thing>(self)
			+ Self::size_used::<DefPath>(self)
			+ Self::size_used::<AnyId>(self)
	}

	pub fn size_all_alloc(&self) -> usize {
		Self::size_alloc::<Type>(self)
			+ Self::size_alloc::<Expr>(self)
			+ Self::size_alloc::<Item>(self)
			+ Self::size_alloc::<Thing>(self)
			+ Self::size_alloc::<DefPath>(self)
			+ Self::size_alloc::<AnyId>(self)
	}
}


#[cfg(feature = "unit-internal")]
impl Krate {
	pub fn types_count(&self) -> usize {
		match &self.data {
			KrateData::Eager(eager) => eager.list_type.len(),
			KrateData::Lazy(lazy) => lazy.types.len(),
		}
	}

	pub fn exprs_count(&self) -> usize {
		match &self.data {
			KrateData::Eager(eager) => eager.list_expr.len(),
			KrateData::Lazy(lazy) => lazy.exprs.len(),
		}
	}

	pub fn items_count(&self) -> usize {
		match &self.data {
			KrateData::Eager(eager) => eager.list_item.len(),
			KrateData::Lazy(lazy) => lazy.items.len(),
		}
	}

	pub fn thins_count(&self) -> usize {
		match &self.data {
			KrateData::Eager(eager) => eager.list_thin.len(),
			KrateData::Lazy(lazy) => lazy.thins.len(),
		}
	}

	pub fn dpaths_count(&self) -> usize {
		match &self.data {
			KrateData::Eager(eager) => eager.list_dpath.len(),
			KrateData::Lazy(lazy) => lazy.dpaths.len(),
		}
	}

	pub fn get_type_by_idx(&self, idx: usize) -> &Type {
		match &self.data {
			KrateData::Eager(eager) => &eager.list_type[idx],
			KrateData::Lazy(lazy) => lazy.types[idx].get_or_init(|| lazy.loader.load_type(idx)),
		}
	}

	pub fn get_expr_by_idx(&self, idx: usize) -> &Expr {
		match &self.data {
			KrateData::Eager(eager) => &eager.list_expr[idx],
			KrateData::Lazy(lazy) => lazy.exprs[idx].get_or_init(|| lazy.loader.load_expr(idx)),
		}
	}

	pub fn get_item_by_idx(&self, idx: usize) -> &Item {
		match &self.data {
			KrateData::Eager(eager) => &eager.list_item[idx],
			KrateData::Lazy(lazy) => lazy.items[idx].get_or_init(|| lazy.loader.load_item(idx)),
		}
	}

	pub fn get_thin_by_idx(&self, idx: usize) -> &Thing {
		match &self.data {
			KrateData::Eager(eager) => &eager.list_thin[idx],
			KrateData::Lazy(lazy) => lazy.thins[idx].get_or_init(|| lazy.loader.load_thing(idx)),
		}
	}

	pub fn get_dpath_by_idx(&self, idx: usize) -> &DefPath {
		match &self.data {
			KrateData::Eager(eager) => &eager.list_dpath[idx],
			KrateData::Lazy(lazy) => lazy.dpaths[idx].get_or_init(|| lazy.loader.load_dpath(idx)),
		}
	}

	pub fn extra_raw(&self) -> (Vec<HirId<SpecAny>>, Vec<NodeKind>) {
		match &self.data {
			KrateData::Eager(eager) => {
				let (ids, kinds) = &eager.extra_data;
				let id_vec = (0..ids.len()).map(|i| ids[i]).collect();
				let kd_vec = (0..kinds.len()).map(|i| kinds[i]).collect();
				(id_vec, kd_vec)
			}
			KrateData::Lazy(lazy) => (lazy.extra_ids.clone(), lazy.extra_kinds.clone()),
		}
	}
}


// Path Api
pub trait PathApi {
	fn path(&self) -> DefPathId;
}


// push & get
pub trait PushApi<T: HirKind> {
	fn push(krate: &mut Krate, obj: Self) -> HirId<T>;
}

pub trait GetApi<T: HirKind> {
	fn get(krate: &Krate, id: HirId<T>) -> &Self;
	fn get_mut(krate: &mut Krate, id: HirId<T>) -> &mut Self;
}


impl PushApi<Type> for Type {
	fn push(krate: &mut Krate, obj: Self) -> TypeId {
		let eager = match &mut krate.data {
			KrateData::Eager(eager) => eager,
			KrateData::Lazy(_) => panic!("cannot push to lazy krate"),
		};
		TypeId::new(krate.cid, u32::try_from(eager.list_type.push(obj)).unwrap())
	}
}

impl GetApi<Type> for Type {
	fn get(krate: &Krate, id: TypeId) -> &Self {
		assert_eq!(id.cid(), krate.cid);
		match &krate.data {
			KrateData::Eager(eager) => &eager.list_type[id.idx() as usize],
			KrateData::Lazy(lazy) => {
				lazy.types[id.idx() as usize].get_or_init(|| lazy.loader.load_type(id.idx() as usize))
			}
		}
	}
	fn get_mut(krate: &mut Krate, id: TypeId) -> &mut Self {
		assert_eq!(id.cid(), krate.cid);
		match &mut krate.data {
			KrateData::Eager(eager) => &mut eager.list_type[id.idx() as usize],
			KrateData::Lazy(_) => panic!("cannot get_mut on lazy krate"),
		}
	}
}


impl PushApi<Expr> for Expr {
	fn push(krate: &mut Krate, obj: Self) -> ExprId {
		let eager = match &mut krate.data {
			KrateData::Eager(eager) => eager,
			KrateData::Lazy(_) => panic!("cannot push to lazy krate"),
		};
		ExprId::new(krate.cid, u32::try_from(eager.list_expr.push(obj)).unwrap())
	}
}

impl GetApi<Expr> for Expr {
	fn get(krate: &Krate, id: ExprId) -> &Self {
		assert_eq!(id.cid(), krate.cid);
		match &krate.data {
			KrateData::Eager(eager) => &eager.list_expr[id.idx() as usize],
			KrateData::Lazy(lazy) => {
				lazy.exprs[id.idx() as usize].get_or_init(|| lazy.loader.load_expr(id.idx() as usize))
			}
		}
	}
	fn get_mut(krate: &mut Krate, id: ExprId) -> &mut Self {
		assert_eq!(id.cid(), krate.cid);
		match &mut krate.data {
			KrateData::Eager(eager) => &mut eager.list_expr[id.idx() as usize],
			KrateData::Lazy(_) => panic!("cannot get_mut on lazy krate"),
		}
	}
}


impl PushApi<Item> for Item {
	fn push(krate: &mut Krate, obj: Self) -> ItemId {
		let eager = match &mut krate.data {
			KrateData::Eager(eager) => eager,
			KrateData::Lazy(_) => panic!("cannot push to lazy krate"),
		};
		ItemId::new(krate.cid, u32::try_from(eager.list_item.push(obj)).unwrap())
	}
}

impl GetApi<Item> for Item {
	fn get(krate: &Krate, id: ItemId) -> &Self {
		assert_eq!(id.cid(), krate.cid);
		match &krate.data {
			KrateData::Eager(eager) => &eager.list_item[id.idx() as usize],
			KrateData::Lazy(lazy) => {
				lazy.items[id.idx() as usize].get_or_init(|| lazy.loader.load_item(id.idx() as usize))
			}
		}
	}
	fn get_mut(krate: &mut Krate, id: ItemId) -> &mut Self {
		assert_eq!(id.cid(), krate.cid);
		match &mut krate.data {
			KrateData::Eager(eager) => &mut eager.list_item[id.idx() as usize],
			KrateData::Lazy(_) => panic!("cannot get_mut on lazy krate"),
		}
	}
}


impl PushApi<Thing> for Thing {
	fn push(krate: &mut Krate, obj: Self) -> ThingId {
		let eager = match &mut krate.data {
			KrateData::Eager(eager) => eager,
			KrateData::Lazy(_) => panic!("cannot push to lazy krate"),
		};
		ThingId::new(krate.cid, u32::try_from(eager.list_thin.push(obj)).unwrap())
	}
}

impl GetApi<Thing> for Thing {
	fn get(krate: &Krate, id: ThingId) -> &Self {
		assert_eq!(id.cid(), krate.cid);
		match &krate.data {
			KrateData::Eager(eager) => &eager.list_thin[id.idx() as usize],
			KrateData::Lazy(lazy) => {
				lazy.thins[id.idx() as usize].get_or_init(|| lazy.loader.load_thing(id.idx() as usize))
			}
		}
	}
	fn get_mut(krate: &mut Krate, id: ThingId) -> &mut Self {
		assert_eq!(id.cid(), krate.cid);
		match &mut krate.data {
			KrateData::Eager(eager) => &mut eager.list_thin[id.idx() as usize],
			KrateData::Lazy(_) => panic!("cannot get_mut on lazy krate"),
		}
	}
}


impl PushApi<DefPath> for DefPath {
	fn push(krate: &mut Krate, obj: Self) -> DefPathId {
		let eager = match &mut krate.data {
			KrateData::Eager(eager) => eager,
			KrateData::Lazy(_) => panic!("cannot push to lazy krate"),
		};
		DefPathId::new(
			krate.cid,
			u32::try_from(eager.list_dpath.push(obj)).unwrap(),
		)
	}
}

impl GetApi<DefPath> for DefPath {
	fn get(krate: &Krate, id: DefPathId) -> &Self {
		assert_eq!(id.cid(), krate.cid);
		match &krate.data {
			KrateData::Eager(eager) => &eager.list_dpath[id.idx() as usize],
			KrateData::Lazy(lazy) => {
				lazy.dpaths[id.idx() as usize].get_or_init(|| lazy.loader.load_dpath(id.idx() as usize))
			}
		}
	}
	fn get_mut(krate: &mut Krate, id: DefPathId) -> &mut Self {
		assert_eq!(id.cid(), krate.cid);
		match &mut krate.data {
			KrateData::Eager(eager) => &mut eager.list_dpath[id.idx() as usize],
			KrateData::Lazy(_) => panic!("cannot get_mut on lazy krate"),
		}
	}
}


// iter api
pub trait IterApi<T: HirKind> {
	fn len(cre: &Krate) -> usize;
	fn id_at(cre: &Krate, idx: usize) -> HirId<T>;
}

impl IterApi<Type> for Type {
	fn len(cre: &Krate) -> usize {
		match &cre.data {
			KrateData::Eager(eager) => eager.list_type.len(),
			KrateData::Lazy(lazy) => lazy.types.len(),
		}
	}
	fn id_at(cre: &Krate, idx: usize) -> TypeId {
		TypeId::new(cre.cid, u32::try_from(idx).unwrap())
	}
}

impl IterApi<Expr> for Expr {
	fn len(cre: &Krate) -> usize {
		match &cre.data {
			KrateData::Eager(eager) => eager.list_expr.len(),
			KrateData::Lazy(lazy) => lazy.exprs.len(),
		}
	}
	fn id_at(cre: &Krate, idx: usize) -> ExprId {
		ExprId::new(cre.cid, u32::try_from(idx).unwrap())
	}
}

impl IterApi<Item> for Item {
	fn len(cre: &Krate) -> usize {
		match &cre.data {
			KrateData::Eager(eager) => eager.list_item.len(),
			KrateData::Lazy(lazy) => lazy.items.len(),
		}
	}
	fn id_at(cre: &Krate, idx: usize) -> ItemId {
		ItemId::new(cre.cid, u32::try_from(idx).unwrap())
	}
}

impl IterApi<Thing> for Thing {
	fn len(cre: &Krate) -> usize {
		match &cre.data {
			KrateData::Eager(eager) => eager.list_thin.len(),
			KrateData::Lazy(lazy) => lazy.thins.len(),
		}
	}
	fn id_at(cre: &Krate, idx: usize) -> ThingId {
		ThingId::new(cre.cid, u32::try_from(idx).unwrap())
	}
}

impl IterApi<DefPath> for DefPath {
	fn len(cre: &Krate) -> usize {
		match &cre.data {
			KrateData::Eager(eager) => eager.list_dpath.len(),
			KrateData::Lazy(lazy) => lazy.dpaths.len(),
		}
	}
	fn id_at(cre: &Krate, idx: usize) -> DefPathId {
		DefPathId::new(cre.cid, u32::try_from(idx).unwrap())
	}
}


// size api
pub trait SizeApi {
	fn size_used(cre: &Krate) -> usize;
	fn size_alloc(cre: &Krate) -> usize;
}

impl SizeApi for Type {
	fn size_used(cre: &Krate) -> usize {
		match &cre.data {
			KrateData::Eager(eager) => size_of::<Self>() * eager.list_type.len(),
			KrateData::Lazy(lazy) => size_of::<Self>() * lazy.types.len(),
		}
	}
	fn size_alloc(cre: &Krate) -> usize {
		match &cre.data {
			KrateData::Eager(eager) => size_of::<Self>() * eager.list_type.allocated_len(),
			KrateData::Lazy(lazy) => size_of::<Self>() * lazy.types.len(),
		}
	}
}

impl SizeApi for Expr {
	fn size_used(cre: &Krate) -> usize {
		match &cre.data {
			KrateData::Eager(eager) => size_of::<Self>() * eager.list_expr.len(),
			KrateData::Lazy(lazy) => size_of::<Self>() * lazy.exprs.len(),
		}
	}
	fn size_alloc(cre: &Krate) -> usize {
		match &cre.data {
			KrateData::Eager(eager) => size_of::<Self>() * eager.list_expr.allocated_len(),
			KrateData::Lazy(lazy) => size_of::<Self>() * lazy.exprs.len(),
		}
	}
}

impl SizeApi for Item {
	fn size_used(cre: &Krate) -> usize {
		match &cre.data {
			KrateData::Eager(eager) => size_of::<Self>() * eager.list_item.len(),
			KrateData::Lazy(lazy) => size_of::<Self>() * lazy.items.len(),
		}
	}
	fn size_alloc(cre: &Krate) -> usize {
		match &cre.data {
			KrateData::Eager(eager) => size_of::<Self>() * eager.list_item.allocated_len(),
			KrateData::Lazy(lazy) => size_of::<Self>() * lazy.items.len(),
		}
	}
}

impl SizeApi for Thing {
	fn size_used(cre: &Krate) -> usize {
		match &cre.data {
			KrateData::Eager(eager) => size_of::<Self>() * eager.list_thin.len(),
			KrateData::Lazy(lazy) => size_of::<Self>() * lazy.thins.len(),
		}
	}
	fn size_alloc(cre: &Krate) -> usize {
		match &cre.data {
			KrateData::Eager(eager) => size_of::<Self>() * eager.list_thin.allocated_len(),
			KrateData::Lazy(lazy) => size_of::<Self>() * lazy.thins.len(),
		}
	}
}

impl SizeApi for DefPath {
	fn size_used(cre: &Krate) -> usize {
		match &cre.data {
			KrateData::Eager(eager) => size_of::<Self>() * eager.list_dpath.len(),
			KrateData::Lazy(lazy) => size_of::<Self>() * lazy.dpaths.len(),
		}
	}
	fn size_alloc(cre: &Krate) -> usize {
		match &cre.data {
			KrateData::Eager(eager) => size_of::<Self>() * eager.list_dpath.allocated_len(),
			KrateData::Lazy(lazy) => size_of::<Self>() * lazy.dpaths.len(),
		}
	}
}

impl SizeApi for AnyId {
	fn size_used(cre: &Krate) -> usize {
		match &cre.data {
			KrateData::Eager(eager) => {
				(size_of::<HirId<SpecAny>>() * eager.extra_data.0.len())
					+ (size_of::<NodeKind>() * eager.extra_data.1.len())
			}
			KrateData::Lazy(lazy) => {
				(size_of::<HirId<SpecAny>>() * lazy.extra_ids.len())
					+ (size_of::<NodeKind>() * lazy.extra_kinds.len())
			}
		}
	}
	fn size_alloc(cre: &Krate) -> usize {
		match &cre.data {
			KrateData::Eager(eager) => {
				(size_of::<HirId<SpecAny>>() * eager.extra_data.0.allocated_len())
					+ (size_of::<NodeKind>() * eager.extra_data.1.allocated_len())
			}
			KrateData::Lazy(lazy) => {
				(size_of::<HirId<SpecAny>>() * lazy.extra_ids.len())
					+ (size_of::<NodeKind>() * lazy.extra_kinds.len())
			}
		}
	}
}
