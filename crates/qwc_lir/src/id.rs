// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::{marker::PhantomData, num::NonZeroU32};

use qwc_diagnostic::Status;

use crate::{Block, Inst, Krate, PushApi, Symbol, Type, Value};


// AstId
#[repr(transparent)]
#[derive(Debug, Copy, Clone)]
pub struct LirId<T>
where
	T: LirKind,
{
	idx: NonZeroU32,
	pkind: PhantomData<T>,
}

impl<T: LirKind> PartialEq for LirId<T> {
	fn eq(&self, other: &Self) -> bool {
		self.idx == other.idx
	}
}

impl<T: LirKind> Eq for LirId<T> {}

impl<T: LirKind> std::hash::Hash for LirId<T> {
	fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
		self.idx.hash(state);
	}
}


impl<T: LirKind> LirId<T> {
	pub(crate) fn new(idx: u32) -> Self {
		Self {
			idx: NonZeroU32::new(idx + 1).unwrap(),
			pkind: PhantomData,
		}
	}

	pub fn new_from(id: (LirId<SpecAny>, NodeKind)) -> Self {
		assert_eq!(T::kind(), id.1);
		LirId::<T>::new(id.0.idx())
	}

	pub fn idx(&self) -> u32 {
		self.idx.get() - 1
	}


	pub fn to_any(&self) -> AnyId {
		AnyId::new(self.idx(), T::kind())
	}

	pub fn from_any(id: AnyId) -> Self {
		assert_eq!(T::kind(), id.kind());
		LirId::<T>::new(id.idx())
	}
}

impl<T: LirKind> From<LirId<T>> for AnyId {
	fn from(val: LirId<T>) -> Self {
		val.to_any()
	}
}

pub type TypeId = LirId<Type>;
pub type SymbId = LirId<Symbol>;
pub type BlokId = LirId<Block>;
pub type InstId = LirId<Inst>;
pub type ValueId = LirId<Value>;


// Rng
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct Rng<T>
where
	T: LirKind,
{
	start: u32,
	end: u32,
	pkind: PhantomData<T>,
}

impl<T: LirKind> Rng<T> {
	pub fn new(start: u32, end: u32) -> Self {
		Self {
			start,
			end,
			pkind: PhantomData,
		}
	}

	pub fn count(&self) -> u32 {
		self.end - self.start
	}

	pub fn range(&self) -> std::ops::Range<usize> {
		(self.start as usize)..(self.end as usize)
	}

	pub fn empty() -> Self {
		Self {
			start: 0,
			end: 0,
			pkind: PhantomData,
		}
	}

	pub fn is_empty(&self) -> bool {
		self.start == self.end
	}
}

pub type TypeRng = Rng<Type>;
pub type SymbRng = Rng<Symbol>;
pub type BlokRng = Rng<Block>;
pub type InstRng = Rng<Inst>;
pub type ValueRng = Rng<Value>;


// AnyRng
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct AnyRng {
	start: u32,
	end: u32,
}

impl AnyRng {
	pub fn new(start: u32, end: u32) -> Self {
		Self { start, end }
	}

	pub fn range(&self) -> std::ops::Range<usize> {
		(self.start as usize)..(self.end as usize)
	}

	pub fn empty() -> Self {
		Self { start: 0, end: 0 }
	}

	pub fn is_empty(&self) -> bool {
		self.start == self.end
	}
}


// PushOkApi
pub trait PushOkApi<T: LirKind> {
	fn push(self, cre: &mut Krate) -> LirId<T>;
	fn push_ok(self, cre: &mut Krate) -> Status<LirId<T>>;
}

impl<T: LirKind, P: PushApi<T>> PushOkApi<T> for P {
	fn push(self, cre: &mut Krate) -> LirId<T> {
		cre.push(self)
	}
	fn push_ok(self, cre: &mut Krate) -> Status<LirId<T>> {
		Status::Success(cre.push(self))
	}
}


// AnyId
#[derive(Copy, Clone, PartialEq, Eq, Hash)]
pub struct SpecAny;

#[derive(Copy, Clone, PartialEq, Eq, Hash)]
pub struct AnyId {
	id: LirId<SpecAny>,
	kind: NodeKind,
}

impl AnyId {
	pub fn new(idx: u32, kind: NodeKind) -> Self {
		Self {
			id: LirId::new(idx),
			kind,
		}
	}

	pub fn new_from(id: (LirId<SpecAny>, NodeKind)) -> Self {
		Self {
			id: id.0,
			kind: id.1,
		}
	}


	pub(crate) fn idx(&self) -> u32 {
		self.id.idx()
	}

	pub(crate) fn id(&self) -> LirId<SpecAny> {
		self.id
	}

	pub(crate) fn kind(&self) -> NodeKind {
		self.kind
	}
}


// Trait
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum NodeKind {
	Any,
	Type,
	Symb,
	Blok,
	Inst,
	Value,
}


pub trait LirKind {
	fn kind() -> NodeKind;
}

impl LirKind for SpecAny {
	fn kind() -> NodeKind {
		NodeKind::Any
	}
}
impl LirKind for Type {
	fn kind() -> NodeKind {
		NodeKind::Type
	}
}
impl LirKind for Symbol {
	fn kind() -> NodeKind {
		NodeKind::Symb
	}
}
impl LirKind for Block {
	fn kind() -> NodeKind {
		NodeKind::Blok
	}
}
impl LirKind for Inst {
	fn kind() -> NodeKind {
		NodeKind::Inst
	}
}
impl LirKind for Value {
	fn kind() -> NodeKind {
		NodeKind::Value
	}
}
