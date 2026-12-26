// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_hir::{self as hir, ItemAttr, ItemId, ItemKind};
use qwc_mangling::{Mangler, ManglerBare, ManglerQW};
use qwc_mir::{self as mir, AggregateKind, Const, Constant, SymId, SymbolKind};
use qwc_ops::{IoKind, IoSlot, IoValue, SymbolStat};
use qwc_string_interner::StrInterner;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{TypeConv, lower, ops};


type MethodTables = FxHashMap<(mir::TypeId, mir::TypeId), (ItemId, hir::ItemRng)>;

/// What is made of the functions and variables of other crates that this one uses.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Others {
	/// Only their names, for the linker.
	Named,
	/// Also what small ones do, so that they can take the place of a call.
	Small,
	/// All of them, for targets without a linker.
	Whole,
}

/// A function of another crate with more statements is only called.
const SMALL: usize = 40;

/// What is made of a crate so far.
pub struct Gen<'a> {
	pub home: &'a hir::Krate,
	pub deps: &'a hir::Deps,
	pub sin: &'a StrInterner,
	pub conv: TypeConv<'a>,
	pub symbols: Vec<mir::Symbol>,
	pub bodies: Vec<mir::Body>,
	pub roots: Vec<SymId>,
	pub drop_fns: FxHashMap<mir::TypeId, SymId>,
	others: Others,
	known: FxHashMap<ItemId, SymId>,
	/// Functions whose bodies are still to be lowered if nothing else did.
	pending: Vec<(ItemId, SymId)>,
	/// Used by a function that turned out not to be small, so not waiting in `pending`.
	put_off: FxHashSet<SymId>,
	/// Something was named that the linker does not find from here.
	met_hidden: bool,
	ends: FxHashMap<mir::TypeId, bool>,
	/// The methods of impls of traits.
	trait_methods: FxHashSet<ItemId>,
	/// The methods on `self` of `![linear]` types that no trait asks for.
	linear_methods: FxHashSet<ItemId>,
	impls: Option<MethodTables>,
	tables: FxHashMap<(mir::TypeId, mir::TypeId), SymId>,
}

impl<'a> Gen<'a> {
	pub fn new(home: &'a hir::Krate, deps: &'a hir::Deps, sin: &'a StrInterner, others: Others) -> Self {
		let mut it = Self {
			home,
			deps,
			sin,
			conv: TypeConv::new(home, deps),
			symbols: vec![],
			bodies: vec![],
			roots: vec![],
			drop_fns: FxHashMap::default(),
			others,
			known: FxHashMap::default(),
			pending: vec![],
			put_off: FxHashSet::default(),
			met_hidden: false,
			ends: FxHashMap::default(),
			trait_methods: FxHashSet::default(),
			linear_methods: FxHashSet::default(),
			impls: None,
			tables: FxHashMap::default(),
		};
		for krate in it.krates() {
			for id in krate.impl_items() {
				let ItemKind::Impl {
					type_ty,
					trait_ty,
					methods,
					..
				} = krate.get(id).kind
				else {
					continue;
				};
				let of = it.krate(type_ty.cid()).get(type_ty);
				if trait_ty.is_none() {
					if of.attr.contains(hir::TypeAttr::Linear) {
						it.linear_methods.extend(krate.extra_get(methods));
					}
				} else {
					it.trait_methods.extend(krate.extra_get(methods));
				}
			}
		}
		it
	}

	/// This crate, then the others.
	fn krates(&self) -> Vec<&'a hir::Krate> {
		let home = self.home;
		let others = self.deps.iter().filter(|krate| krate.cid() != home.cid());
		std::iter::once(home).chain(others).collect()
	}

	pub fn krate(&self, cid: hir::CID) -> &'a hir::Krate {
		self.conv.krate(cid)
	}

	pub fn finish(mut self) -> mir::Krate {
		while let Some((item, sym)) = self.pending.pop() {
			if let SymbolKind::Fun(mir::Fun { body: None, .. }) = self.symbols[sym.0 as usize].kind {
				self.lower_pending(item, sym);
			}
		}
		mir::Krate {
			types: self.conv.types,
			symbols: self.symbols,
			bodies: self.bodies,
			roots: self.roots,
			drop_fns: self.drop_fns,
		}
	}

	fn lower_pending(&mut self, item: ItemId, sym: SymId) {
		if self.symbols[sym.0 as usize].stat != SymbolStat::Copy {
			lower::lower_fn(self, item, false);
			return;
		}
		let (bodies, pending) = (self.bodies.len(), self.pending.len());
		self.met_hidden = false;
		lower::lower_fn(self, item, false);
		let types = &self.conv.types;
		let small = self.bodies[bodies..].iter().all(|body| {
			let size: usize = body.blocks.iter().map(|blk| blk.stmts.len() + 1).sum();
			size <= SMALL && !body.locals.iter().any(|it| types.needs_drop(it.ty))
		});
		if small && !self.met_hidden {
			return;
		}
		for sym in self.bodies.drain(bodies..).filter_map(|body| body.sym) {
			let symbol = &mut self.symbols[sym.0 as usize];
			symbol.stat = SymbolStat::Import;
			if let SymbolKind::Fun(fun) = &mut symbol.kind {
				fun.body = None;
			}
		}
		for (_, sym) in self.pending.drain(pending..) {
			self.symbols[sym.0 as usize].stat = SymbolStat::Import;
			self.put_off.insert(sym);
		}
	}

	pub fn add_body(&mut self, body: mir::Body) {
		if let Some(sym) = body.sym
			&& let SymbolKind::Fun(fun) = &mut self.symbols[sym.0 as usize].kind
		{
			fun.body = Some(self.bodies.len());
		}
		self.bodies.push(body);
	}

	/// The function written in the source that `id` is an instance of.
	pub fn origin(&self, mut id: ItemId) -> ItemId {
		loop {
			let krate = self.krate(id.cid());
			match *krate.get(krate.get(id).path) {
				hir::DefPath::Spec {
					origin: hir::SpecOrigin::Item(origin),
					..
				} => id = origin,
				_ => return id,
			}
		}
	}

	pub fn is_drop_fn(&self, id: ItemId) -> bool {
		self.conv.is_drop_method(id) || self.conv.is_drop_method(self.origin(id))
	}

	pub fn is_linear_method(&self, id: ItemId) -> bool {
		self.linear_methods.contains(&id) || self.linear_methods.contains(&self.origin(id))
	}

	/// Whether something happens at the end of a value of type `ty`, or has to have happened before.
	/// Makes the symbols of the `Drop::drop` functions that `code` calls for it.
	pub fn has_end(&mut self, ty: mir::TypeId, code: bool) -> bool {
		if let Some(&ends) = self.ends.get(&ty) {
			return ends;
		}
		let types = &self.conv.types;
		let drops = types.needs_drop(ty);
		let ends = drops || types.is_linear(ty);
		if drops && code {
			let mut seen = FxHashSet::default();
			let mut work = vec![ty];
			while let Some(ty) = work.pop() {
				if !seen.insert(ty) {
					continue;
				}
				work.extend(self.conv.types.parts(ty));
				if !self.drop_fns.contains_key(&ty)
					&& let Some(item) = self.conv.drop_method(ty)
				{
					let sym = self.symbol(item);
					self.drop_fns.insert(ty, sym);
				}
			}
		}
		if code || !drops {
			self.ends.insert(ty, ends);
		}
		ends
	}


	fn link_name(&self, id: ItemId) -> String {
		let krate = self.krate(id.cid());
		let it = krate.get(id);
		match it.name {
			Some(name) if it.attr.is_bare_mangling() => self.sin.str(name).to_string(),
			None if it.attr.is_bare_mangling() => {
				ManglerBare::generate(krate, self.deps, self.sin, it.path)
			}
			_ => ManglerQW::generate(krate, self.deps, self.sin, it.path),
		}
	}

	pub fn is_instance(&self, id: ItemId) -> bool {
		let krate = self.krate(id.cid());
		matches!(krate.get(krate.get(id).path), hir::DefPath::Spec { .. })
	}

	/// Who can see the function or variable `id` in the output of its crate.
	fn stat(&self, id: ItemId) -> SymbolStat {
		let it = self.krate(id.cid()).get(id);
		if it.attr.contains(ItemAttr::Entry) || it.attr.is_shader() {
			return SymbolStat::Export;
		}
		let instance = self.is_instance(id);
		let private = it.vis == hir::ItemVis::Private && !it.attr.contains(ItemAttr::Reached);
		if private && (instance || !self.trait_methods.contains(&id)) {
			SymbolStat::Private
		} else if instance && matches!(it.kind, ItemKind::Function { .. }) {
			SymbolStat::Shared
		} else {
			SymbolStat::Export
		}
	}

	/// The symbol of a function or a module variable.
	pub fn symbol(&mut self, id: ItemId) -> SymId {
		let foreign = id.cid() != self.home.cid();
		if foreign && self.others == Others::Small && self.stat(id) == SymbolStat::Private {
			self.met_hidden = true;
		}
		if let Some(&sym) = self.known.get(&id) {
			if self.put_off.remove(&sym) {
				self.symbols[sym.0 as usize].stat = SymbolStat::Copy;
				self.pending.push((id, sym));
			}
			return sym;
		}
		let it = *self.krate(id.cid()).get(id);
		let own = !foreign || self.others != Others::Named;
		let sym = SymId(self.symbols.len() as u32);
		self.known.insert(id, sym);

		// Filled in once what it names is known; that may name this one.
		self.symbols.push(mir::Symbol {
			name: self.link_name(id),
			stat: SymbolStat::Import,
			kind: SymbolKind::Var {
				ty: mir::Types::UNIT,
				value: None,
				ism: false,
				workgroup: false,
			},
		});
		let (kind, held) = match it.kind {
			ItemKind::Function { kind, expr } => {
				let whole = !foreign || self.others == Others::Whole;
				let special = [ItemAttr::C, ItemAttr::Entry, ItemAttr::SimdDispatch];
				let copied = own && !special.into_iter().any(|attr| it.attr.contains(attr));
				let held = expr.is_some() && (whole || copied);
				if held {
					self.pending.push((id, sym));
				}
				let fun = mir::Fun {
					sig: self.conv.ty(kind),
					body: None,
					main: held && it.attr.contains(ItemAttr::Entry) && id.cid() == self.home.cid(),
					c: it.attr.contains(ItemAttr::C),
					simd_dispatch: it.attr.contains(ItemAttr::SimdDispatch),
					shader: held.then(|| self.shader(id, &it, kind)).flatten(),
				};
				(SymbolKind::Fun(fun), held)
			}
			ItemKind::Variable { kind, expr, ism } => {
				let value = expr
					.filter(|_| own)
					.map(|expr| self.constant(self.krate(id.cid()), expr));
				let known = |val: &Constant| {
					let simple = matches!(val.val, Const::Bool(_) | Const::Int { .. } | Const::Float { .. });
					simple && !ism
				};
				let copied = foreign && self.others == Others::Small;
				let value = value.filter(|val| !copied || known(val));
				let held = own && (!copied || value.is_some());
				let kind = SymbolKind::Var {
					ty: self.conv.ty(kind),
					value,
					ism,
					workgroup: it.attr.contains(ItemAttr::Workgroup),
				};
				(kind, held)
			}
			other => unreachable!("{other:?} has no symbol"),
		};
		let stat = match held {
			true if !foreign => self.stat(id),
			true if self.others == Others::Small => SymbolStat::Copy,
			true => SymbolStat::Private,
			false => SymbolStat::Import,
		};
		let slot = &mut self.symbols[sym.0 as usize];
		slot.kind = kind;
		slot.stat = stat;
		sym
	}

	/// The value of a module variable, which HIR has worked out.
	fn constant(&mut self, krate: &'a hir::Krate, id: hir::ExprId) -> Constant {
		use hir::ExprKind as E;

		let it = krate.get(id);
		let all = |it: &mut Self, rng: hir::ExprRng| -> Vec<Constant> {
			krate
				.extra_get(rng)
				.map(|id| it.constant(krate, id))
				.collect()
		};
		let val = match it.kind {
			E::GenericRaw { kind: inner, .. } | E::CastToTrait { expr: inner, .. } => {
				return self.constant(krate, inner);
			}
			E::Const(hir::Const::Array(_, items)) => {
				Const::Aggregate(AggregateKind::Array, all(self, items))
			}
			E::Repeat { items, .. } => Const::Repeat(all(self, items)),
			E::CombinatedInit { fields, .. } => {
				Const::Aggregate(AggregateKind::Struct, all(self, fields))
			}
			E::VariantNew { case, payload } => {
				let payload = self.constant(krate, payload);
				Const::Aggregate(AggregateKind::Variant(case), vec![payload])
			}
			E::GlobalRef(item) => Const::Fun(self.symbol(item)),
			E::Const(val) => ops::constant(val),
			E::SizeOf(ty) => Const::SizeOf(self.conv.ty(ty)),
			E::AlignOf(ty) => Const::AlignOf(self.conv.ty(ty)),
			other => panic!(
				"a module variable has the value {other:?} (at {:?})",
				it.pos
			),
		};
		Constant {
			ty: self.conv.ty(it.ety),
			val,
		}
	}

	/// The table of the methods of `of` behind a `&dyn` of `iface`.
	pub fn table(&mut self, of: hir::TypeId, iface: hir::TypeId) -> SymId {
		let key = (self.conv.ty(of), self.conv.ty(iface));
		if let Some(&sym) = self.tables.get(&key) {
			return sym;
		}
		if self.impls.is_none() {
			let mut impls = FxHashMap::default();
			for krate in self.krates() {
				for id in krate.impl_items() {
					if let ItemKind::Impl {
						type_ty,
						trait_ty: Some(trait_ty),
						methods,
						..
					} = krate.get(id).kind
					{
						let key = (self.conv.ty(type_ty), self.conv.ty(trait_ty));
						impls.entry(key).or_insert((id, methods));
					}
				}
			}
			self.impls = Some(impls);
		}

		let mut methods = vec![];
		let slots = {
			let conv = &self.conv;
			hir::DynMethod::all(&|cid| conv.krate(cid), iface)
		};
		for method in slots {
			let trait_ty = self.conv.ty(method.trait_ty);
			let found = self.impls.as_ref().unwrap().get(&(key.0, trait_ty));
			let id = found.and_then(|(_, methods)| {
				let krate = self.krate(methods.cid());
				krate
					.extra_get(*methods)
					.find(|&id| krate.get(id).name == Some(method.name))
			});
			methods.push(self.symbol(id.expect("the impl behind a `&dyn` must exist")));
		}

		let base = match self.impls.as_ref().unwrap().get(&key) {
			Some(&(id, _)) => {
				let krate = self.krate(id.cid());
				ManglerQW::generate(krate, self.deps, self.sin, krate.get(id).path)
			}
			None => self.tables.len().to_string(),
		};
		let sym = SymId(self.symbols.len() as u32);
		self.symbols.push(mir::Symbol {
			name: format!("vmt_{base}"),
			stat: SymbolStat::Private,
			kind: SymbolKind::Vmt {
				of: key.0,
				iface: key.1,
				methods,
			},
		});
		self.tables.insert(key, sym);
		sym
	}


	/// What the attributes of the entry point `id` say of its parameters and result.
	fn shader(&mut self, id: ItemId, it: &hir::Item, kind: hir::TypeId) -> Option<mir::Shader> {
		let stage = ops::stage(hir::ShaderStage::of(it.attr)?);
		let krate = self.krate(id.cid());
		let of = self.krate(kind.cid());
		let hir::TypeKind::Fun { args, ret, .. } = of.get(kind).kind else {
			unreachable!()
		};
		let named = |rng: hir::ThingRng, krate: &hir::Krate| -> Vec<hir::TypeId> {
			let ty = |id| match *krate.get(id) {
				hir::Thing::NamedType(_, ty) => ty,
				_ => unreachable!(),
			};
			krate.extra_get(rng).map(ty).collect()
		};

		let mut inputs = vec![];
		for (idx, ty) in named(args, of).into_iter().enumerate() {
			let idx = idx as u32;
			if let Some(attr) = krate.io_of(hir::IoOwner::Param(id, idx)) {
				let ty = self.conv.ty(ty);
				let mut value = io_value(IoSlot::Param(idx), ty, attr);
				if let IoKind::Resource { writable, .. } = &mut value.kind {
					*writable = matches!(
						self.conv.types.kind(ty),
						mir::TypeKind::Ref { uniq: true, .. }
					);
				}
				inputs.push(value);
			}
		}

		let mut outputs = vec![];
		if let Some(attr) = krate.io_of(hir::IoOwner::Ret(id)) {
			outputs.push(io_value(IoSlot::Ret, self.conv.ty(ret), attr));
		} else {
			let of = self.krate(ret.cid());
			if let hir::TypeKind::ItemStruct { fields, .. } = of.get(ret).kind {
				for (idx, field) in named(fields, of).into_iter().enumerate() {
					let idx = idx as u32;
					if let Some(attr) = of.io_of(hir::IoOwner::Field(ret, idx)) {
						outputs.push(io_value(IoSlot::RetField(idx), self.conv.ty(field), attr));
					}
				}
			}
		}

		Some(mir::Shader {
			stage,
			inputs,
			outputs,
			workgroup: krate.workgroup_of(id).unwrap_or([1, 1, 1]),
		})
	}
}

fn io_value(slot: IoSlot, ty: mir::TypeId, attr: hir::IoAttr) -> IoValue<mir::TypeId> {
	let kind = match attr.kind {
		hir::IoKind::Location(loc) => IoKind::Location(loc),
		hir::IoKind::PushConstant => IoKind::PushConstant,
		hir::IoKind::Resource { group, binding } => IoKind::Resource {
			group,
			binding,
			writable: false,
		},
		hir::IoKind::Builtin(b) => IoKind::Builtin(ops::builtin(b)),
	};
	IoValue {
		slot,
		ty,
		kind,
		interp: ops::interpolation(attr.interp),
		invariant: attr.invariant,
	}
}
