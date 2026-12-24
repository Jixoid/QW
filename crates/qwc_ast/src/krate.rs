// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use core::slice;
use rustc_hash::{FxHashMap, FxHashSet};

use qwc_arena::{Arena, Files};
use qwc_diagnostic::{
	Label, Message,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_lexer::{WK, Word};
use qwc_string_interner::{Sid, StrInterner};

use crate::{
	AnyId, AnyRng, Attribute, DefPath, DefPathId, Expr, ExprId, Field, FieldId, Ident, Item, ItemId,
	Patt, PattId, Thing, ThingId, Type, TypeId,
	id::{AstId, AstKind, NodeKind, Rng, SpecAny},
};


#[derive(Default)]
pub struct Krate {
	// Root
	root: Option<ItemId>,

	// Arena
	list_type: Arena<Type>,
	list_expr: Arena<Expr>,
	list_item: Arena<Item>,
	list_patt: Arena<Patt>,
	list_fiel: Arena<Field>,
	list_thig: Arena<Thing>,
	list_path: Arena<DefPath>,

	extra_data: (Arena<AstId<SpecAny>>, Arena<NodeKind>),

	// Attribute
	map_attr: FxHashMap<AnyId, Vec<Attribute>>,

	/// The statements that no `;` ends.
	bare_stmts: FxHashSet<ExprId>,
}


impl Krate {
	// Root
	pub fn root(&self) -> Option<ItemId> {
		self.root
	}

	pub fn set_root(&mut self, id: ItemId) {
		self.root = Some(id)
	}


	pub fn set_bare_stmt(&mut self, id: ExprId) {
		self.bare_stmts.insert(id);
	}

	/// Whether the statement `id` ends with the `}` of its block and not with a `;`.
	pub fn is_bare_stmt(&self, id: ExprId) -> bool {
		self.bare_stmts.contains(&id)
	}


	// Arena
	pub fn push<T: AstKind, P: PushApi<T>>(&mut self, obj: P) -> AstId<T> {
		P::push(self, obj)
	}
	pub fn get<I: GetApi>(&self, id: I) -> &I::Node {
		I::get(self, id)
	}
	pub fn get_mut<I: GetApi>(&mut self, id: I) -> &mut I::Node {
		I::get_mut(self, id)
	}

	pub fn types(&self) -> impl Iterator<Item = &Type> {
		self.list_type.iter()
	}
	pub fn exprs(&self) -> impl Iterator<Item = &Expr> {
		self.list_expr.iter()
	}
	pub fn items(&self) -> impl Iterator<Item = &Item> {
		self.list_item.iter()
	}
	pub fn fields(&self) -> impl Iterator<Item = &Field> {
		self.list_fiel.iter()
	}


	// Extra
	pub fn extra<T: AstKind>(&mut self, vec: &[AstId<T>]) -> Rng<T> {
		let (ids, kds) = &mut self.extra_data;

		let vec = unsafe { slice::from_raw_parts(vec.as_ptr() as *const AstId<SpecAny>, vec.len()) };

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

	pub fn extra_get<T: AstKind>(&self, rng: Rng<T>) -> impl Iterator<Item = AstId<T>> {
		let (ids, kinds) = &self.extra_data;
		let range = rng.range();

		std::iter::zip(ids.range(range.clone()), kinds.range(range))
			.map(|(&id, &kind)| AstId::<T>::new_from((id, kind)))
	}

	pub fn extra_any_get(&self, rng: AnyRng) -> impl Iterator<Item = AnyId> {
		let (ids, kinds) = &self.extra_data;
		let range = rng.range();

		std::iter::zip(ids.range(range.clone()), kinds.range(range))
			.map(|(&id, &kind)| AnyId::new_from((id, kind)))
	}


	// Attach
	pub fn attach<T: AttachNode>(&mut self, id: impl Into<AnyId>, obj: T) {
		T::attach(self, id.into(), obj);
	}
	pub fn get_attached<T: AttachNode>(&self, id: impl Into<AnyId>) -> Option<&T> {
		T::get(self, id.into())
	}
	pub fn get_attached_mut<T: AttachNode>(&mut self, id: impl Into<AnyId>) -> Option<&mut T> {
		T::get_mut(self, id.into())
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
			+ Self::size_used::<Patt>(self)
			+ Self::size_used::<Field>(self)
			+ Self::size_used::<Thing>(self)
			+ Self::size_used::<DefPath>(self)
			+ Self::size_used::<AnyId>(self)
	}

	pub fn size_all_alloc(&self) -> usize {
		Self::size_alloc::<Type>(self)
			+ Self::size_alloc::<Expr>(self)
			+ Self::size_alloc::<Item>(self)
			+ Self::size_alloc::<Patt>(self)
			+ Self::size_alloc::<Field>(self)
			+ Self::size_alloc::<Thing>(self)
			+ Self::size_alloc::<DefPath>(self)
			+ Self::size_alloc::<AnyId>(self)
	}
}


// Ident save
pub trait IdentSave {
	fn ident(self, sum: &mut Summary, sin: &mut StrInterner, far: &Files) -> Status<Ident>;
	/// The parts of a number between its dots, as the names of tuple fields.
	fn number_idents(self, sin: &mut StrInterner, far: &Files) -> Vec<Ident>;
	fn string_sid(self, sum: &mut Summary, sin: &mut StrInterner, far: &Files) -> Status<Sid>;
	fn raw_sid(self, sin: &mut StrInterner, far: &Files) -> Status<Sid>;
}

impl IdentSave for Word {
	fn ident(self, sum: &mut Summary, sin: &mut StrInterner, far: &Files) -> Status<Ident> {
		let (off, len, fid, kind) = self.to();

		let str =
			str::from_utf8(&far.get(fid).map()[(off as usize)..((off as usize) + (len.get() as usize))])
				.unwrap();

		if kind != WK::Word {
			ret_err!(
				sum,
				Message::error(EXPECTED_IDENTIFIER, Label::new_pos(self))
			);
		}

		let sid = sin.sid(str);

		Success(Ident::new(off, len, fid, sid))
	}

	fn number_idents(self, sin: &mut StrInterner, far: &Files) -> Vec<Ident> {
		let (mut at, len, fid, _) = self.to();
		let bytes = &far.get(fid).map()[(at as usize)..((at as usize) + (len.get() as usize))];
		let mut idents = vec![];
		for part in str::from_utf8(bytes).unwrap().split('.') {
			let len = part.len() as u16;
			idents.push(Ident::new(at, len.try_into().unwrap(), fid, sin.sid(part)));
			at += len as u32 + 1;
		}
		idents
	}

	fn string_sid(self, sum: &mut Summary, sin: &mut StrInterner, far: &Files) -> Status<Sid> {
		let (off, len, fid, _) = self.to();

		let str = {
			let bytes =
				&far.get(fid).map()[(off as usize) + 1..(off as usize) + (len.get() as usize) - 1];
			String::from_utf8(bytes.to_vec()).unwrap()
		};
		let str = match unescape(&str) {
			Ok(str) => str,
			Err(escape) => ret_err!(
				sum,
				Message::error(UNKNOWN_ESCAPE_X.args(&[&escape]), Label::new_pos(self))
			),
		};

		let sid = sin.sid(&str);

		Success(sid)
	}

	fn raw_sid(self, sin: &mut StrInterner, far: &Files) -> Status<Sid> {
		let (off, len, fid, _) = self.to();

		let str =
			str::from_utf8(&far.get(fid).map()[(off as usize)..((off as usize) + (len.get() as usize))])
				.unwrap();

		let sid = sin.sid(str);

		Success(sid)
	}
}


// push & get
pub trait PushApi<T: AstKind> {
	fn push(krate: &mut Krate, obj: Self) -> AstId<T>;
}

pub trait GetApi {
	type Node;

	fn get(krate: &Krate, id: Self) -> &Self::Node;
	fn get_mut(krate: &mut Krate, id: Self) -> &mut Self::Node;
}

impl PushApi<Type> for Type {
	fn push(krate: &mut Krate, obj: Self) -> TypeId {
		TypeId::new(u32::try_from(krate.list_type.push(obj)).unwrap())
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

impl PushApi<Expr> for Expr {
	fn push(krate: &mut Krate, obj: Self) -> ExprId {
		ExprId::new(u32::try_from(krate.list_expr.push(obj)).unwrap())
	}
}

impl GetApi for ExprId {
	type Node = Expr;
	fn get(krate: &Krate, id: Self) -> &Self::Node {
		&krate.list_expr[id.idx() as usize]
	}
	fn get_mut(krate: &mut Krate, id: Self) -> &mut Self::Node {
		&mut krate.list_expr[id.idx() as usize]
	}
}

impl PushApi<Item> for Item {
	fn push(krate: &mut Krate, obj: Self) -> ItemId {
		ItemId::new(u32::try_from(krate.list_item.push(obj)).unwrap())
	}
}

impl GetApi for ItemId {
	type Node = Item;
	fn get(krate: &Krate, id: Self) -> &Self::Node {
		&krate.list_item[id.idx() as usize]
	}
	fn get_mut(krate: &mut Krate, id: Self) -> &mut Self::Node {
		&mut krate.list_item[id.idx() as usize]
	}
}

impl PushApi<Patt> for Patt {
	fn push(krate: &mut Krate, obj: Self) -> PattId {
		PattId::new(u32::try_from(krate.list_patt.push(obj)).unwrap())
	}
}

impl GetApi for PattId {
	type Node = Patt;
	fn get(krate: &Krate, id: Self) -> &Self::Node {
		&krate.list_patt[id.idx() as usize]
	}
	fn get_mut(krate: &mut Krate, id: Self) -> &mut Self::Node {
		&mut krate.list_patt[id.idx() as usize]
	}
}

impl PushApi<Field> for Field {
	fn push(krate: &mut Krate, obj: Self) -> FieldId {
		FieldId::new(u32::try_from(krate.list_fiel.push(obj)).unwrap())
	}
}

impl GetApi for FieldId {
	type Node = Field;
	fn get(krate: &Krate, id: Self) -> &Self::Node {
		&krate.list_fiel[id.idx() as usize]
	}
	fn get_mut(krate: &mut Krate, id: Self) -> &mut Self::Node {
		&mut krate.list_fiel[id.idx() as usize]
	}
}

impl PushApi<Thing> for Thing {
	fn push(krate: &mut Krate, obj: Self) -> ThingId {
		ThingId::new(u32::try_from(krate.list_thig.push(obj)).unwrap())
	}
}

impl GetApi for ThingId {
	type Node = Thing;
	fn get(krate: &Krate, id: Self) -> &Self::Node {
		&krate.list_thig[id.idx() as usize]
	}
	fn get_mut(krate: &mut Krate, id: Self) -> &mut Self::Node {
		&mut krate.list_thig[id.idx() as usize]
	}
}

impl PushApi<DefPath> for DefPath {
	fn push(krate: &mut Krate, obj: Self) -> DefPathId {
		DefPathId::new(u32::try_from(krate.list_path.push(obj)).unwrap())
	}
}

impl GetApi for DefPathId {
	type Node = DefPath;
	fn get(krate: &Krate, id: Self) -> &Self::Node {
		&krate.list_path[id.idx() as usize]
	}
	fn get_mut(krate: &mut Krate, id: Self) -> &mut Self::Node {
		&mut krate.list_path[id.idx() as usize]
	}
}


// attach
pub trait AttachNode: Sized {
	fn attach(krate: &mut Krate, id: AnyId, obj: Self);
	fn get(krate: &Krate, id: AnyId) -> Option<&Self>;
	fn get_mut(krate: &mut Krate, id: AnyId) -> Option<&mut Self>;
}

impl AttachNode for Vec<Attribute> {
	fn attach(krate: &mut Krate, id: AnyId, obj: Self) {
		krate.map_attr.insert(id, obj);
	}
	fn get(krate: &Krate, id: AnyId) -> Option<&Self> {
		krate.map_attr.get(&id)
	}
	fn get_mut(krate: &mut Krate, id: AnyId) -> Option<&mut Self> {
		krate.map_attr.get_mut(&id)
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

impl SizeApi for Expr {
	fn size_used(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_expr.len()
	}
	fn size_alloc(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_expr.allocated_len()
	}
}

impl SizeApi for Item {
	fn size_used(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_item.len()
	}
	fn size_alloc(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_item.allocated_len()
	}
}

impl SizeApi for Patt {
	fn size_used(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_patt.len()
	}
	fn size_alloc(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_patt.allocated_len()
	}
}

impl SizeApi for Field {
	fn size_used(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_fiel.len()
	}
	fn size_alloc(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_fiel.allocated_len()
	}
}

impl SizeApi for Thing {
	fn size_used(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_thig.len()
	}
	fn size_alloc(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_thig.allocated_len()
	}
}

impl SizeApi for DefPath {
	fn size_used(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_path.len()
	}
	fn size_alloc(cre: &Krate) -> usize {
		size_of::<Self>() * cre.list_path.allocated_len()
	}
}

impl SizeApi for AnyId {
	fn size_used(cre: &Krate) -> usize {
		(size_of::<AstId<SpecAny>>() * cre.extra_data.0.len())
			+ (size_of::<NodeKind>() * cre.extra_data.1.len())
	}
	fn size_alloc(cre: &Krate) -> usize {
		(size_of::<AstId<SpecAny>>() * cre.extra_data.0.allocated_len())
			+ (size_of::<NodeKind>() * cre.extra_data.1.allocated_len())
	}
}


/// The text of a literal with its escapes replaced; an escape there is none of, as an error.
fn unescape(text: &str) -> Result<String, String> {
	let mut out = String::with_capacity(text.len());
	let mut rest = text;
	while let Some(at) = rest.find('\\') {
		out.push_str(&rest[..at]);
		rest = &rest[at + 1..];

		let mut chars = rest.chars();
		let kind = chars.next().unwrap_or_default();
		let tail = chars.as_str();
		let code = |digits: &str, most: u32| {
			let hex = digits.bytes().all(|b| b.is_ascii_hexdigit());
			let code = u32::from_str_radix(digits, 16).ok().filter(|_| hex);
			code.filter(|&code| code <= most).and_then(char::from_u32)
		};
		let (found, used) = match kind {
			'n' => (Some('\n'), 0),
			't' => (Some('\t'), 0),
			'r' => (Some('\r'), 0),
			'0' => (Some('\0'), 0),
			'\\' | '"' | '\'' => (Some(kind), 0),
			'x' => (tail.get(..2).and_then(|digits| code(digits, 0x7f)), 2),
			'u' => {
				let digits = tail.strip_prefix('{').and_then(|tail| tail.split_once('}'));
				let used = digits.map_or(0, |(digits, _)| digits.len() + 2);
				(digits.and_then(|(digits, _)| code(digits, u32::MAX)), used)
			}
			_ => (None, 0),
		};
		let Some(found) = found else {
			return Err(format!("\\{kind}"));
		};
		out.push(found);
		rest = &tail[used..];
	}
	out.push_str(rest);
	Ok(out)
}
