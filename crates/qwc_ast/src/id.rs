// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::{marker::PhantomData, num::NonZeroU32};

use crate::{DefPath, Expr, Field, Item, Krate, Patt, PushApi, Thing, Type};
use qwc_diagnostic::Status;


// AstId
#[repr(transparent)]
#[derive(Debug, Copy, Clone)]
pub struct AstId<T>
where
	T: AstKind,
{
	idx: NonZeroU32,
	pkind: PhantomData<T>,
}

impl<T: AstKind> PartialEq for AstId<T> {
	fn eq(&self, other: &Self) -> bool {
		self.idx == other.idx
	}
}

impl<T: AstKind> Eq for AstId<T> {}

impl<T: AstKind> std::hash::Hash for AstId<T> {
	fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
		self.idx.hash(state);
	}
}


impl<T: AstKind> AstId<T> {
	pub(crate) fn new(idx: u32) -> Self {
		Self {
			idx: NonZeroU32::new(idx + 1).unwrap(),
			pkind: PhantomData,
		}
	}

	pub fn new_from(id: (AstId<SpecAny>, NodeKind)) -> Self {
		assert_eq!(T::kind(), id.1);
		AstId::<T>::new(id.0.idx())
	}

	pub(crate) fn idx(&self) -> u32 {
		self.idx.get() - 1
	}


	pub fn to_any(&self) -> AnyId {
		AnyId::new(self.idx(), T::kind())
	}

	pub fn from_any(id: AnyId) -> Self {
		assert_eq!(T::kind(), id.kind());
		AstId::<T>::new(id.idx())
	}
}

impl<T: AstKind> From<AstId<T>> for AnyId {
	fn from(val: AstId<T>) -> Self {
		val.to_any()
	}
}

pub type TypeId = AstId<Type>;
pub type ExprId = AstId<Expr>;
pub type ItemId = AstId<Item>;
pub type PattId = AstId<Patt>;
pub type FieldId = AstId<Field>;
pub type ThingId = AstId<Thing>;
pub type DefPathId = AstId<DefPath>;


// Rng
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct Rng<T>
where
	T: AstKind,
{
	start: u32,
	end: u32,
	pkind: PhantomData<T>,
}

impl<T: AstKind> Rng<T> {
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
pub type ExprRng = Rng<Expr>;
pub type ItemRng = Rng<Item>;
pub type PattRng = Rng<Patt>;
pub type FieldRng = Rng<Field>;
pub type ThingRng = Rng<Thing>;
pub type DefPathRng = Rng<DefPath>;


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
pub trait PushOkApi<T: AstKind> {
	fn push(self, cre: &mut Krate) -> AstId<T>;
	fn push_ok(self, cre: &mut Krate) -> Status<AstId<T>>;
}

impl<T: AstKind, P: PushApi<T>> PushOkApi<T> for P {
	fn push(self, cre: &mut Krate) -> AstId<T> {
		cre.push(self)
	}

	fn push_ok(self, cre: &mut Krate) -> Status<AstId<T>> {
		Status::Success(cre.push(self))
	}
}


// AnyId
#[derive(Copy, Clone, PartialEq, Eq, Hash)]
pub struct SpecAny;

#[derive(Copy, Clone, PartialEq, Eq, Hash)]
pub struct AnyId {
	id: AstId<SpecAny>,
	kind: NodeKind,
}

impl AnyId {
	pub fn new(idx: u32, kind: NodeKind) -> Self {
		Self {
			id: AstId::new(idx),
			kind,
		}
	}

	pub fn new_from(id: (AstId<SpecAny>, NodeKind)) -> Self {
		Self {
			id: id.0,
			kind: id.1,
		}
	}


	pub(crate) fn idx(&self) -> u32 {
		self.id.idx()
	}

	pub(crate) fn id(&self) -> AstId<SpecAny> {
		self.id
	}

	pub fn kind(&self) -> NodeKind {
		self.kind
	}
}


// Trait
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum NodeKind {
	Any,
	Type,
	Expr,
	Item,
	Patt,
	Thing,
	Field,
	DefPath,
}


pub trait AstKind {
	fn kind() -> NodeKind;
}

impl AstKind for SpecAny {
	fn kind() -> NodeKind {
		NodeKind::Any
	}
}
impl AstKind for Type {
	fn kind() -> NodeKind {
		NodeKind::Type
	}
}
impl AstKind for Expr {
	fn kind() -> NodeKind {
		NodeKind::Expr
	}
}
impl AstKind for Item {
	fn kind() -> NodeKind {
		NodeKind::Item
	}
}
impl AstKind for Patt {
	fn kind() -> NodeKind {
		NodeKind::Patt
	}
}
impl AstKind for Field {
	fn kind() -> NodeKind {
		NodeKind::Field
	}
}
impl AstKind for Thing {
	fn kind() -> NodeKind {
		NodeKind::Thing
	}
}
impl AstKind for DefPath {
	fn kind() -> NodeKind {
		NodeKind::DefPath
	}
}
