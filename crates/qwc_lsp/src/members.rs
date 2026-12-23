// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast as ast;
use qwc_hir as hir;
use qwc_string_interner::Sid;

use crate::AnalysisState;


/// What a name or an expression stands for: a value of a type, or the type itself.
#[derive(Clone, Copy, Debug)]
pub enum Val {
	Value(hir::TypeId),
	Type(hir::TypeId),
}


pub struct Method {
	pub name: Sid,
	pub kind: hir::TypeId,
	pub has_self: bool,
	pub def: hir::AnyId,
}


pub struct Member {
	pub name: String,
	pub kind: hir::TypeId,
	pub def: Option<hir::AnyId>,
}


impl AnalysisState {
	pub(crate) fn ty(&self, ty: hir::TypeId) -> &hir::Type {
		self.hir_deps.get(ty.cid()).get(ty)
	}

	pub(crate) fn deref(&self, mut ty: hir::TypeId) -> hir::TypeId {
		for _ in 0..8 {
			match self.ty(ty).kind {
				hir::TypeKind::Ref { kind, .. } | hir::TypeKind::Ptr { kind, .. } => ty = kind,
				_ => break,
			}
		}
		ty
	}

	fn hir_segments(&self, mut path: hir::DefPathId) -> Vec<Sid> {
		let mut out = vec![];
		loop {
			match *self.hir_deps.get(path.cid()).get(path) {
				hir::DefPath::Root(sid) => {
					out.push(sid);
					break;
				}
				hir::DefPath::Path { base, name } => {
					out.push(name);
					path = base;
				}
				hir::DefPath::Impl { base, .. } | hir::DefPath::Spec { base, .. } => path = base,
				hir::DefPath::Closure { base, .. } => path = base,
				hir::DefPath::AnonymousTuple(_) => break,
			}
		}
		out.reverse();
		out
	}

	fn ast_segments(&self, mut path: ast::DefPathId) -> Vec<Sid> {
		let mut out = vec![];
		loop {
			match *self.krate.get(path) {
				ast::DefPath::Root(sid) => {
					out.push(sid);
					break;
				}
				ast::DefPath::Path { base, name } => {
					out.push(name);
					path = base;
				}
				ast::DefPath::Impl(base) | ast::DefPath::Generic(base) | ast::DefPath::Use(base) => {
					path = base
				}
			}
		}
		out.reverse();
		out
	}

	/// The HIR form of an item of the crate being edited, found by its path.
	pub(crate) fn val_of_ast_item(&self, item: ast::ItemId) -> Option<Val> {
		let cre = self.hir_deps.get(self.hir_cid?);
		let want = self.ast_segments(self.krate.get(item).path);

		for id in cre.ids::<hir::Item>() {
			let it = cre.get(id);
			if it.name != want.last().copied() || self.hir_segments(it.path) != want {
				continue;
			}
			match it.kind {
				hir::ItemKind::Using { kind } => return Some(Val::Type(kind)),
				hir::ItemKind::Function { kind, .. } | hir::ItemKind::Variable { kind, .. } => {
					return Some(Val::Value(kind));
				}
				_ => {}
			}
		}

		cre.ids::<hir::Type>().find_map(|id| {
			let path = cre.get(id).kind.path()?;
			let spec = matches!(cre.get(path), hir::DefPath::Spec { .. });
			(!spec && self.hir_segments(path) == want).then_some(Val::Type(id))
		})
	}

	fn spec_of(&self, ty: hir::TypeId) -> Option<(hir::ItemId, hir::SpecOrigin)> {
		let path = self.ty(ty).kind.path()?;
		match *self.hir_deps.get(path.cid()).get(path) {
			hir::DefPath::Spec {
				generic, origin, ..
			} => Some((generic, origin)),
			_ => None,
		}
	}

	/// Whether an impl for `impl_ty` serves values of `ty`; an instance takes the impls of its
	/// template as well as those of any other instance of it, and the template those of all.
	fn impl_serves(&self, impl_ty: hir::TypeId, ty: hir::TypeId) -> bool {
		if impl_ty == ty {
			return true;
		}
		let (a, b) = (self.ty(impl_ty).kind, self.ty(ty).kind);
		let prim = matches!(
			a,
			hir::TypeKind::Int(..)
				| hir::TypeKind::ArchInt(_)
				| hir::TypeKind::Float(_)
				| hir::TypeKind::Bool
				| hir::TypeKind::Char
				| hir::TypeKind::Str
		);
		if prim {
			return a == b;
		}
		match (self.spec_of(impl_ty), self.spec_of(ty)) {
			(Some(s1), Some(s2)) => s1 == s2,
			(None, Some((_, origin))) => origin == hir::SpecOrigin::Type(impl_ty),
			(Some((_, origin)), None) => origin == hir::SpecOrigin::Type(ty),
			_ => false,
		}
	}

	pub(crate) fn fields_of(&self, ty: hir::TypeId) -> Vec<Member> {
		let ty = self.deref(ty);
		let cre = self.hir_deps.get(ty.cid());
		let named = |rng: hir::ThingRng| -> Vec<Member> {
			cre
				.extra_get(rng)
				.filter_map(|id| match *cre.get(id) {
					hir::Thing::NamedType(name, kind) => Some(Member {
						name: self.interner.str(name).to_string(),
						kind,
						def: Some(id.to_any()),
					}),
					_ => None,
				})
				.collect()
		};
		let indexed = |rng: hir::TypeRng| -> Vec<Member> {
			cre
				.extra_get(rng)
				.enumerate()
				.map(|(idx, kind)| Member {
					name: idx.to_string(),
					kind,
					def: None,
				})
				.collect()
		};

		match cre.get(ty).kind {
			hir::TypeKind::ItemStruct { fields, .. } | hir::TypeKind::Struct(fields) => named(fields),
			hir::TypeKind::ItemTuple { fields, .. } | hir::TypeKind::Tuple(fields) => indexed(fields),
			_ => vec![],
		}
	}

	pub(crate) fn methods_of(&self, ty: hir::TypeId) -> Vec<Method> {
		let ty = self.deref(ty);
		let mut out = vec![];

		for cre in self.hir_deps.iter() {
			for impl_id in cre.impl_items() {
				let hir::ItemKind::Impl {
					type_ty, methods, ..
				} = cre.get(impl_id).kind
				else {
					continue;
				};
				if !self.impl_serves(type_ty, ty) {
					continue;
				}
				for m in cre.extra_get(methods) {
					let it = cre.get(m);
					let (Some(name), hir::ItemKind::Function { kind, .. }) = (it.name, it.kind) else {
						continue;
					};
					let has_self = matches!(
						self.ty(kind).kind,
						hir::TypeKind::Fun {
							self_kind: Some(_),
							..
						}
					);
					out.push(Method {
						name,
						kind,
						has_self,
						def: m.to_any(),
					});
				}
			}
		}

		let mut trait_ty = ty;
		if let hir::TypeKind::DynTrait(inner, _) = self.hir_deps.get(trait_ty.cid()).get(trait_ty).kind
		{
			trait_ty = inner;
		}
		let cre = self.hir_deps.get(trait_ty.cid());
		if let hir::TypeKind::ItemTrait { methods, .. } = cre.get(trait_ty).kind {
			for id in cre.extra_get(methods) {
				if let hir::Thing::NamedType(name, kind) = *cre.get(id) {
					out.push(Method {
						name,
						kind,
						has_self: true,
						def: id.to_any(),
					});
				}
			}
		}

		out
	}

	/// The values written `Type::Name`: enum values and variant cases.
	pub(crate) fn cases_of(&self, ty: hir::TypeId) -> Vec<Member> {
		let cre = self.hir_deps.get(ty.cid());
		let rng = match cre.get(ty).kind {
			hir::TypeKind::ItemEnum { values, .. } | hir::TypeKind::ItemFlag { values, .. } => values,
			hir::TypeKind::ItemVariant { cases, .. } => cases,
			_ => return vec![],
		};
		cre
			.extra_get(rng)
			.filter_map(|id| match *cre.get(id) {
				hir::Thing::NamedConst(name, _) | hir::Thing::Case(name, ..) => Some(Member {
					name: self.interner.str(name).to_string(),
					kind: ty,
					def: Some(id.to_any()),
				}),
				_ => None,
			})
			.collect()
	}

	/// The value `.name` or `Type::name` reaches from `val`.
	pub(crate) fn member(&self, val: Val, name: &str) -> Option<Val> {
		self.find_member(val, name).map(|(val, _)| val)
	}

	/// As `member`, with the node that declares the member.
	pub(crate) fn find_member(&self, val: Val, name: &str) -> Option<(Val, Option<hir::AnyId>)> {
		let ty = match val {
			Val::Value(ty) => {
				if let Some(f) = self.fields_of(ty).into_iter().find(|f| f.name == name) {
					return Some((Val::Value(f.kind), f.def));
				}
				ty
			}
			Val::Type(ty) => {
				if let Some(c) = self.cases_of(ty).into_iter().find(|c| c.name == name) {
					return Some((Val::Value(ty), c.def));
				}
				ty
			}
		};
		let sid = self.interner.get(name)?;
		let m = self.methods_of(ty).into_iter().find(|m| m.name == sid)?;
		Some((Val::Value(m.kind), Some(m.def)))
	}

	/// The template an instance of a generic type was made from.
	pub(crate) fn origin_type(&self, ty: hir::TypeId) -> Option<hir::TypeId> {
		match self.spec_of(self.deref(ty))? {
			(_, hir::SpecOrigin::Type(origin)) => Some(origin),
			_ => None,
		}
	}

	/// Where a node is declared; an instance is declared where its template is.
	pub(crate) fn def_pos(&self, id: hir::AnyId) -> Option<qwc_diagnostic::Span> {
		let cre = self.hir_deps.get(id.cid());
		if let Some(pos) = cre.pos(id) {
			return Some(pos);
		}
		let path = match id.kind() {
			hir::id::NodeKind::Item => cre.get(hir::ItemId::from_any(id)).path,
			hir::id::NodeKind::Type => cre.get(hir::TypeId::from_any(id)).kind.path()?,
			_ => return None,
		};
		match *self.hir_deps.get(path.cid()).get(path) {
			hir::DefPath::Spec {
				origin: hir::SpecOrigin::Item(origin),
				..
			} => self.def_pos(origin.to_any()),
			hir::DefPath::Spec {
				origin: hir::SpecOrigin::Type(origin),
				..
			} => self.def_pos(origin.to_any()),
			_ => None,
		}
	}

	pub(crate) fn call(&self, val: Val) -> Option<Val> {
		match val {
			Val::Value(ty) => match self.ty(self.deref(ty)).kind {
				hir::TypeKind::Fun { ret, .. } => Some(Val::Value(ret)),
				_ => None,
			},
			Val::Type(ty) => Some(Val::Value(ty)),
		}
	}

	pub(crate) fn index(&self, val: Val) -> Option<Val> {
		let Val::Value(ty) = val else {
			return None;
		};
		match self.ty(self.deref(ty)).kind {
			hir::TypeKind::Array(elem, _)
			| hir::TypeKind::Slice(elem)
			| hir::TypeKind::Vector(elem, _) => Some(Val::Value(elem)),
			_ => None,
		}
	}

	pub(crate) fn type_name(&self, ty: hir::TypeId) -> String {
		self.type_name_in(ty, 4)
	}

	/// The arguments of the instance at `path`.
	fn spec_args(&self, path: hir::DefPathId) -> Vec<hir::AnyId> {
		let cre = self.hir_deps.get(path.cid());
		match *cre.get(path) {
			hir::DefPath::Spec { args, .. } => {
				self.hir_deps.get(args.cid()).extra_any_get(args).collect()
			}
			_ => vec![],
		}
	}

	fn param_name(&self, generic: hir::ItemId, idx: u32) -> String {
		let cre = self.hir_deps.get(generic.cid());
		let hir::ItemKind::GenericNS { args, .. } = cre.get(generic).kind else {
			return "_".into();
		};
		match cre.extra_get(args).nth(idx as usize).map(|id| *cre.get(id)) {
			Some(
				hir::Thing::Name(sid) | hir::Thing::NamedType(sid, _) | hir::Thing::DefaultType(sid, _),
			) => self.interner.str(sid).to_string(),
			_ => "_".into(),
		}
	}

	fn const_name(&self, id: hir::ExprId) -> String {
		use hir::Const::*;
		match self.hir_deps.get(id.cid()).get(id).kind {
			hir::ExprKind::GenericExpr { generic, idx } => self.param_name(generic, idx),
			hir::ExprKind::Const(val) => match val {
				Bool(v) => v.to_string(),
				Char(v) => format!("{v:?}"),
				U8(v) => v.to_string(),
				U16(v) => v.to_string(),
				U32(v) => v.to_string(),
				U64(v) => v.to_string(),
				U128(v) => v.to_string(),
				I8(v) => v.to_string(),
				I16(v) => v.to_string(),
				I32(v) => v.to_string(),
				I64(v) => v.to_string(),
				I128(v) => v.to_string(),
				_ => "_".into(),
			},
			_ => "_".into(),
		}
	}

	fn type_name_in(&self, ty: hir::TypeId, depth: u8) -> String {
		if depth == 0 {
			return "..".into();
		}
		let name = |t| self.type_name_in(t, depth - 1);
		let cre = self.hir_deps.get(ty.cid());
		let kind = cre.get(ty).kind;

		if let Some(path) = kind.path() {
			let segs = self.hir_segments(path);
			let base = segs
				.last()
				.map_or_else(|| "_".into(), |s| self.interner.str(*s).to_string());
			let args: Vec<_> = self
				.spec_args(path)
				.into_iter()
				.map(|arg| match arg.kind() {
					hir::id::NodeKind::Type => name(hir::TypeId::from_any(arg)),
					_ => self.const_name(hir::ExprId::from_any(arg)),
				})
				.collect();
			return match &args[..] {
				[] => base,
				[some] if base == "Option" => format!("?{some}"),
				[ok, err] if base == "Result" => format!("<{ok} ! {err}>"),
				_ => format!("{base}<{}>", args.join(", ")),
			};
		}

		match kind {
			hir::TypeKind::Int(bits, true) => format!("i{bits}"),
			hir::TypeKind::Int(bits, false) => format!("u{bits}"),
			hir::TypeKind::ArchInt(true) => "isize".into(),
			hir::TypeKind::ArchInt(false) => "usize".into(),
			hir::TypeKind::Float(bits) => format!("f{bits}"),
			hir::TypeKind::Bool => "bool".into(),
			hir::TypeKind::Char => "char".into(),
			hir::TypeKind::Str => "str".into(),
			hir::TypeKind::Unit => "()".into(),
			hir::TypeKind::Never => "never".into(),
			hir::TypeKind::Ref { kind, ism, .. } => {
				format!("&{}{}", if ism { "uniq " } else { "" }, name(kind))
			}
			hir::TypeKind::Ptr { kind, ism, .. } => {
				format!("^{}{}", if ism { "mut " } else { "" }, name(kind))
			}
			hir::TypeKind::Array(elem, len) => format!("[{}; {}]", name(elem), self.const_name(len)),
			hir::TypeKind::Vector(elem, len) => format!("[{} * {}]", name(elem), self.const_name(len)),
			hir::TypeKind::VScale(elem) => format!("[{} *]", name(elem)),
			hir::TypeKind::DynTrait(of, _) => format!("dyn {}", name(of)),
			hir::TypeKind::GenericRaw { kind, .. } => name(kind),
			hir::TypeKind::GenericSelfType => "Self".into(),
			hir::TypeKind::GenericType { generic, idx } => self.param_name(generic, idx),
			hir::TypeKind::Slice(elem) => format!("[{}]", name(elem)),
			hir::TypeKind::Tuple(rng) => {
				let parts: Vec<_> = cre.extra_get(rng).map(name).collect();
				format!("({})", parts.join(", "))
			}
			hir::TypeKind::Fun { args, ret, .. } => {
				let parts: Vec<_> = cre
					.extra_get(args)
					.filter_map(|id| match *cre.get(id) {
						hir::Thing::NamedType(n, t) => Some(format!("{}: {}", self.interner.str(n), name(t))),
						_ => None,
					})
					.collect();
				let ret = if self.ty(ret).kind == hir::TypeKind::Unit {
					String::new()
				} else {
					format!(" -> {}", name(ret))
				};
				format!("fun({}){ret}", parts.join(", "))
			}
			_ => "_".into(),
		}
	}
}
