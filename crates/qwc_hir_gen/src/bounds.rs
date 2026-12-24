// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use itertools::Itertools;
use qwc_ast as ast;
use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir::{self as hir, ExprCategory, LangKey, PushOkApi, TypeAttr};
use qwc_string_interner::Sid;
use rustc_hash::FxHashSet;

use crate::{Count, Ctx, GenericImpl, ItemLow, SpecInfo, Specialization, TypeLow, TypeMatch};


/// Type arguments written at `pos`.
pub struct ReqCheck {
	pub generic: hir::ItemId,
	pub args: Vec<hir::AnyId>,
	pub pos: Span,
}

#[derive(Copy, Clone)]
pub enum ImplRef {
	/// An impl of this crate, which may not be lowered yet.
	Ast(ast::ItemId),
	Hir(hir::ItemId),
}

/// An impl and the arguments of its generic block that make it fit.
struct ImplMatch {
	item: ImplRef,
	generic: Option<hir::ItemId>,
	args: Vec<hir::AnyId>,
}

/// A trait a type parameter is required to implement.
struct Bound {
	trait_ty: hir::TypeId,
	types: Option<hir::ThingRng>,
}

/// Why type arguments do not meet the requirements of their generic.
enum Unmet {
	Trait {
		ty: hir::TypeId,
		trait_ty: hir::TypeId,
	},
	Assoc {
		want: hir::TypeId,
		found: Option<hir::TypeId>,
	},
}


/// Which types implement which traits, and what a type parameter can do.
pub struct Bounds;

impl Bounds {
	// Requirements

	/// Records the parameters of `generic` as arguments.
	pub fn note_params(ctx: &mut Ctx, generic: hir::ItemId) {
		let params = Specialization::params(ctx, generic);
		let args = params
			.into_iter()
			.enumerate()
			.map(|(idx, param)| match param {
				hir::Thing::NamedType(_, ety) if ety != ctx.prims.ty_type => hir::Expr {
					kind: hir::ExprKind::GenericExpr {
						generic,
						idx: idx as u32,
					},
					category: ExprCategory::RValue,
					pos: Span::BUILTIN,
					ety,
				}
				.push(ctx.cre)
				.to_any(),
				_ => ctx
					.tin
					.ty_generic_type(ctx.cre, generic, idx as u32)
					.to_any(),
			})
			.collect();
		ctx.cmap.own_args.insert(generic, args);
	}

	/// The requirements written after `reqs`, in the scope of the block.
	pub fn low_reqs(
		ctx: &mut Ctx,
		sum: &mut Summary,
		generic: hir::ItemId,
		reqs: ast::ThingRng,
	) -> Status<hir::ThingRng> {
		let params = Specialization::params(ctx, generic);
		let mut out = vec![];

		for id in ctx.src.extra_get(reqs) {
			let ast::ThingKind::NamedTypeList(name, traits) = ctx.src.get(id).kind else {
				unreachable!()
			};
			let idx = params.iter().position(|param| match *param {
				hir::Thing::Name(sid) | hir::Thing::DefaultType(sid, _) => sid == name.sid(),
				hir::Thing::NamedType(sid, ty) => sid == name.sid() && ty == ctx.prims.ty_type,
				_ => false,
			});
			let Some(idx) = idx else {
				ret_err!(
					sum,
					Message::error(
						CANNOT_FIND_X_IN_SCOPE.args(&[name.str(ctx.far)]),
						Label::new_pos(name)
					)
				);
			};
			if let Some(&(_, def)) = ctx.lscp.get(&name.sid()) {
				ctx.note_place(name, def);
			}
			let ty = ctx.tin.ty_generic_type(ctx.cre, generic, idx as u32);

			for id in ctx.src.extra_get(traits) {
				let pos = ctx.src.get(id).pos;
				let trait_ty = TypeLow::low(ctx, sum, id)?;
				let hir::TypeKind::ItemTrait { .. } = ctx.get(trait_ty).kind else {
					ret_err!(
						sum,
						Message::error(
							EXPECTED_BUT_FOUND.args(&["trait", &ctx.type_name(sum, trait_ty)]),
							Label::new_pos(pos)
						)
					);
				};

				// `T: Add(self, T) -> T` fixes the associated type `add` returns.
				let mut types = vec![];
				if let ast::TypeKind::Sam { ret: Some(ret), .. } = ctx.src.get(id).kind {
					let ret = TypeLow::low(ctx, sum, ret)?;
					let names = Self::assoc_names(ctx, trait_ty);
					for (idx, ty) in Self::returned_assocs(ctx, trait_ty, ret) {
						types.push(hir::Thing::NamedType(names[idx as usize], ty).push(ctx.cre));
					}
				}
				let types = ctx.cre.extra(&types);

				let req = hir::Thing::Require {
					ty,
					trait_ty,
					types,
				}
				.push(ctx.cre);
				out.push(req);
				// The next ones may name what this one gives: `I: Iterator, F: Call(&self, I::Item)`.
				let known = ctx.cre.extra(&out);
				if let hir::ItemKind::GenericNS { reqs, .. } = &mut ctx.cre.get_mut(generic).kind {
					*reqs = known;
				}
			}
		}

		Success(ctx.cre.extra(&out))
	}

	/// Reports the written type arguments that do not meet the requirements of their generic.
	pub fn check_reqs(ctx: &mut Ctx, sum: &mut Summary) {
		let mut reported = false;
		while let Some(check) = ctx.cmap.req_checks.pop() {
			let Some(unmet) = Self::unmet(ctx, sum, check.generic, &check.args) else {
				continue;
			};
			reported = true;
			let msg = match unmet {
				Unmet::Trait { ty, trait_ty } => X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
					"trait",
					&ctx.type_name(sum, trait_ty),
					&ctx.type_name(sum, ty),
				]),
				Unmet::Assoc { want, found } => {
					let found = found.map_or("_".to_string(), |ty| ctx.type_name(sum, ty));
					MISMATCHED_TYPES.args(&[&ctx.type_name(sum, want), &found])
				}
			};
			sum.add(Message::error(msg, Label::new_pos(check.pos)));
		}

		// A method no impl gives follows from an unmet requirement, which says it better.
		for (self_ty, trait_ty, pos) in std::mem::take(&mut ctx.cmap.missing_methods) {
			if reported {
				break;
			}
			let msg = X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
				"trait",
				&ctx.type_name(sum, trait_ty),
				&ctx.type_name(sum, self_ty),
			]);
			sum.add(Message::error(msg, Label::new_pos(pos)));
		}
	}

	/// Reports the impls of this crate for whose type another impl gives the same trait.
	pub fn check_overlaps(ctx: &mut Ctx, sum: &mut Summary) {
		let mut written = ctx.cmap.written_impls.clone();
		written.sort_by_key(|&(.., pos)| pos.start());
		for (at, &(ty, trait_ty, pos)) in written.iter().enumerate() {
			let base = ctx.type_path(trait_ty).map(|path| ctx.base_path(path));
			let mut others = written[..at]
				.iter()
				.map(|&(ty, trait_ty, _)| (ty, trait_ty))
				.collect_vec();
			others.extend(
				Self::impls(ctx, base)
					.into_iter()
					.filter(|(.., item)| matches!(item, ImplRef::Hir(id) if id.cid() != ctx.cre.cid()))
					.map(|(ty, trait_ty, _)| (ty, trait_ty)),
			);
			let taken = others.into_iter().any(|other| {
				Self::covers(ctx, sum, other, (ty, trait_ty))
					|| Self::covers(ctx, sum, (ty, trait_ty), other)
			});
			if taken {
				let names = [&ctx.type_name(sum, trait_ty)[..], &ctx.type_name(sum, ty)];
				let msg = TRAIT_X_HAS_ANOTHER_IMPL_FOR_X.args(&names);
				sum.add(Message::error(msg, Label::new_pos(pos)));
			}
		}
	}

	/// Whether the impl `wide` is also one for the type and trait of the impl `narrow`.
	fn covers(
		ctx: &mut Ctx,
		sum: &mut Summary,
		wide: (hir::TypeId, hir::TypeId),
		narrow: (hir::TypeId, hir::TypeId),
	) -> bool {
		let path = |ctx: &Ctx, ty| ctx.type_path(ty).map(|path| ctx.base_path(path));
		if path(ctx, wide.1) != path(ctx, narrow.1) {
			return false;
		}
		match GenericImpl::bind_impl(ctx, wide, narrow) {
			Some((Some(generic), args)) => {
				// What a parameter does not require may still hold for a type given for it.
				let open = GenericImpl::generic_in(ctx, narrow.0).is_some();
				open || Self::satisfied(ctx, sum, generic, &args)
			}
			_ => false,
		}
	}

	/// Reports the impls of `Copy` and `Drop` that their type cannot have: a value is copied only
	/// if all its parts are, and one that is dropped or linear is not.
	pub fn check_markers(ctx: &mut Ctx, sum: &mut Summary) {
		let lang = |ctx: &Ctx, key| ctx.lang_trait(&mut Summary::new(), key, Span::BUILTIN).ok();
		let (copy, drop) = (lang(ctx, LangKey::TraitCopy), lang(ctx, LangKey::TraitDrop));
		for (ty, trait_ty, pos) in std::mem::take(&mut ctx.cmap.written_impls) {
			let is_copy = Some(trait_ty) == copy;
			if !is_copy && Some(trait_ty) != drop {
				continue;
			}
			if ctx.get(ty).attr.contains(TypeAttr::Linear) {
				let name = if is_copy { "Copy" } else { "Drop" };
				sum.add(Message::error(
					LINEAR_CANNOT_IMPL_X.args(&[name]),
					Label::new_pos(pos),
				));
			}
			if !is_copy {
				continue;
			}
			if drop.is_some_and(|drop| Self::implements(ctx, sum, ty, drop)) {
				sum.add(Message::error(COPY_AND_DROP_CONFLICT, Label::new_pos(pos)));
			}
			let part = Self::parts(ctx, ty)
				.into_iter()
				.find(|&part| !Self::implements(ctx, sum, part, trait_ty));
			if let Some(part) = part {
				let msg = X_NOT_IMPLEMENTED_FOR_TYPE.args(&[
					"trait",
					&ctx.type_name(sum, trait_ty),
					&ctx.type_name(sum, part),
				]);
				sum.add(Message::error(msg, Label::new_pos(pos)));
			}
		}
	}

	pub fn satisfied(
		ctx: &mut Ctx,
		sum: &mut Summary,
		generic: hir::ItemId,
		args: &[hir::AnyId],
	) -> bool {
		Self::unmet(ctx, sum, generic, args).is_none()
	}

	/// Whether the requirements of `generic` that the arguments known so far decide hold.
	pub fn may_satisfy(
		ctx: &mut Ctx,
		sum: &mut Summary,
		generic: hir::ItemId,
		binds: &[Option<hir::AnyId>],
	) -> bool {
		let hir::ItemKind::GenericNS { reqs, .. } = ctx.get(generic).kind else {
			return true;
		};
		ctx.extra_get(reqs).collect_vec().into_iter().all(|req| {
			let hir::Thing::Require { ty, trait_ty, .. } = *ctx.get(req) else {
				unreachable!()
			};
			let Some(ty) = GenericImpl::with_binds(ctx, sum, generic, ty, binds) else {
				return true;
			};
			match GenericImpl::with_binds(ctx, sum, generic, trait_ty, binds) {
				Some(trait_ty) => Self::implements(ctx, sum, ty, trait_ty),
				None => !Self::instances(ctx, sum, ty, trait_ty).is_empty(),
			}
		})
	}

	fn unmet(
		ctx: &mut Ctx,
		sum: &mut Summary,
		generic: hir::ItemId,
		args: &[hir::AnyId],
	) -> Option<Unmet> {
		if Specialization::is_identity(ctx, generic, args) {
			return None;
		}
		let hir::ItemKind::GenericNS { reqs, .. } = ctx.get(generic).kind else {
			return None;
		};
		for req in ctx.extra_get(reqs).collect_vec() {
			let hir::Thing::Require {
				ty,
				trait_ty,
				types,
			} = *ctx.get(req)
			else {
				unreachable!()
			};
			let ty = Specialization::spec_type(ctx, sum, generic, args, ty);
			let trait_ty = Specialization::spec_type(ctx, sum, generic, args, trait_ty);
			if !Self::implements(ctx, sum, ty, trait_ty) {
				return Some(Unmet::Trait { ty, trait_ty });
			}

			for id in ctx.extra_get(types).collect_vec() {
				let hir::Thing::NamedType(name, want) = *ctx.get(id) else {
					unreachable!()
				};
				let want = Specialization::spec_type(ctx, sum, generic, args, want);
				let idx = Self::assoc_names(ctx, trait_ty)
					.iter()
					.position(|&n| n == name)
					.unwrap();
				let found = Self::assoc(ctx, sum, ty, trait_ty, idx as u32);
				if found.is_none_or(|found| !Self::same(ctx, want, found)) {
					return Some(Unmet::Assoc { want, found });
				}
			}
		}
		None
	}


	// Impls

	/// Whether `ty` implements `trait_ty`: by an impl, generic or not, whose block's
	/// requirements hold, or as a requirement on the parameter `ty` is.
	pub fn implements(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ty: hir::TypeId,
		trait_ty: hir::TypeId,
	) -> bool {
		let ty = ctx.resolve_infer(ty);
		if [ty, trait_ty]
			.iter()
			.any(|&ty| ctx.get(ty).kind == hir::TypeKind::Error)
		{
			return true;
		}

		if ctx
			.cmap
			.proving
			.iter()
			.any(|&(t, r)| Self::same(ctx, t, ty) && Self::same(ctx, r, trait_ty))
		{
			return false;
		}
		ctx.cmap.proving.push((ty, trait_ty));
		let found = Self::of(ctx, ty)
			.iter()
			.any(|bound| Self::same(ctx, bound.trait_ty, trait_ty))
			|| Self::is_copy_trait(ctx, trait_ty) && Self::copies_itself(ctx, sum, ty, trait_ty)
			|| Self::find_impl(ctx, sum, ty, trait_ty).is_some()
			|| Self::through_ref(ctx, sum, ty, trait_ty)
				.is_some_and(|(ty, trait_ty)| Self::implements(ctx, sum, ty, trait_ty));
		ctx.cmap.proving.pop();
		found
	}

	/// `&T: Add(self, R)` asks for what `T: Add(&self, R)` gives: the same method.
	fn through_ref(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ty: hir::TypeId,
		trait_ty: hir::TypeId,
	) -> Option<(hir::TypeId, hir::TypeId)> {
		let hir::TypeKind::Ref {
			kind,
			ism,
			poly_mut: false,
			..
		} = ctx.get(ty).kind
		else {
			return None;
		};
		let SpecInfo {
			generic,
			origin: hir::SpecOrigin::Type(template),
			mut args,
		} = ctx.spec_of_type(trait_ty)?
		else {
			return None;
		};
		let by_value =
			|ctx: &Ctx| ctx.get(hir::TypeId::from_any(args[0])).kind == hir::TypeKind::GenericSelfType;
		if !Specialization::has_receiver(ctx, generic) || !by_value(ctx) {
			return None;
		}
		let this = ctx.prims.ty_generic_self_type;
		args[0] = ctx.tin.ty_ref(ctx.cre, this, ism, None).to_any();
		let trait_ty = Specialization::spec_type(ctx, sum, generic, &args, template);
		Some((kind, trait_ty))
	}

	/// Whether what the method of the type `fun` of `trait_ty` returns is made of associated types.
	/// They are the same for every borrow of `self`, so none can be in them; a trait open in its
	/// receiver has its own for each, but for `Call`, whose impls for the receivers are made from
	/// one another.
	pub fn returns_held(ctx: &Ctx, trait_ty: hir::TypeId, fun: hir::TypeId) -> bool {
		let call = ctx.lang_trait(&mut Summary::new(), LangKey::TraitCall, Span::BUILTIN);
		let open = ctx.spec_of_type(trait_ty).is_some_and(|spec| {
			Specialization::has_receiver(ctx, spec.generic)
				&& !call
					.ok()
					.is_some_and(|call| spec.origin == hir::SpecOrigin::Type(call))
		});
		let hir::TypeKind::Fun { ret, .. } = ctx.get(fun).kind else {
			return false;
		};
		let mut found = false;
		let mut seen = FxHashSet::default();
		let mut work = vec![ret];
		while let Some(ty) = work.pop() {
			if !seen.insert(ty) {
				continue;
			}
			match ctx.get(ty).kind {
				hir::TypeKind::AssociatedType { .. } => found = true,
				hir::TypeKind::Ref { .. } => return false,
				_ => work.extend(Self::parts(ctx, ty)),
			}
		}
		found && !open
	}

	fn is_copy_trait(ctx: &Ctx, trait_ty: hir::TypeId) -> bool {
		ctx
			.lang_trait(&mut Summary::new(), LangKey::TraitCopy, Span::BUILTIN)
			.ok()
			== Some(trait_ty)
	}

	/// The types that are `Copy` without an impl, as `TypeInfo::is_copy` has them.
	fn copies_itself(ctx: &mut Ctx, sum: &mut Summary, ty: hir::TypeId, copy: hir::TypeId) -> bool {
		use hir::TypeKind as K;

		if ctx.get(ty).attr.contains(TypeAttr::Linear) {
			return false;
		}
		match ctx.get(ty).kind {
			K::Unit
			| K::Never
			| K::Int(..)
			| K::ArchInt(..)
			| K::Float(..)
			| K::InferInt(..)
			| K::InferFloat(..)
			| K::Bool
			| K::Char
			| K::Ptr { .. }
			| K::Fun { .. }
			| K::ItemEnum { .. }
			| K::ItemFlag { .. }
			| K::Vector(..)
			| K::VScale(..)
			| K::Meta(..)
			| K::Ref { ism: false, .. } => true,

			K::Array(elem, _) | K::Range(elem) => Self::implements(ctx, sum, elem, copy),
			K::ItemStruct { path, .. } if ctx.get(path).is_closure(|cid| ctx.get_krate(cid)) => {
				Self::parts(ctx, ty)
					.into_iter()
					.all(|part| Self::implements(ctx, sum, part, copy))
			}
			K::Struct(..) => Self::parts(ctx, ty)
				.into_iter()
				.all(|part| Self::implements(ctx, sum, part, copy)),
			K::Tuple(elems) | K::ItemTuple { fields: elems, .. } => ctx
				.extra_get(elems)
				.collect_vec()
				.into_iter()
				.all(|elem| Self::implements(ctx, sum, elem, copy)),
			_ => false,
		}
	}

	/// Every written impl of the trait `base`; an instance of one is not an impl of its own.
	fn impls(
		ctx: &mut Ctx,
		base: Option<hir::DefPathId>,
	) -> Vec<(hir::TypeId, hir::TypeId, ImplRef)> {
		let of_base = |ctx: &Ctx, of| ctx.type_path(of).map(|path| ctx.base_path(path)) == base;
		let lowered = |ctx: &Ctx, item: hir::ItemId| match *ctx.get(item) {
			hir::Item {
				kind: hir::ItemKind::Impl {
					type_ty,
					trait_ty: Some(of),
					..
				},
				path,
				..
			} if ctx.spec_of_path(path).is_none() && of_base(ctx, of) => {
				Some((type_ty, of, ImplRef::Hir(item)))
			}
			_ => None,
		};

		let mut impls = match ctx.cmap.trait_impls.get(&base) {
			Some(impls) => impls.clone(),
			None => {
				let impls: Vec<_> = ctx
					.type_impls
					.iter()
					.flat_map(|(&pat, methods)| {
						methods
							.traits
							.iter()
							.map(move |(&of, &item)| (pat, of, ImplRef::Ast(item)))
					})
					.filter(|&(_, of, _)| of_base(ctx, of))
					.chain(
						ctx
							.imods
							.iter()
							.flat_map(|&cid| ctx.ideps.get(cid).impl_items())
							.filter_map(|item| lowered(ctx, item)),
					)
					.collect();
				ctx.cmap.trait_impls.insert(base, impls.clone());
				impls
			}
		};
		impls.extend(
			ctx
				.cmap
				.derived_impls
				.iter()
				.filter_map(|&item| lowered(ctx, item)),
		);
		impls
	}

	fn find_impl(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ty: hir::TypeId,
		trait_ty: hir::TypeId,
	) -> Option<ImplMatch> {
		let base = ctx.type_path(trait_ty).map(|path| ctx.base_path(path));

		for (pat, of, item) in Self::impls(ctx, base) {
			let Some((generic, args)) = GenericImpl::bind_impl(ctx, (pat, of), (ty, trait_ty)) else {
				continue;
			};
			if generic.is_none_or(|generic| Self::satisfied(ctx, sum, generic, &args)) {
				return Some(ImplMatch {
					item,
					generic,
					args,
				});
			}
		}
		let (ty, trait_ty) = Self::through_ref(ctx, sum, ty, trait_ty)?;
		Self::find_impl(ctx, sum, ty, trait_ty)
	}

	/// Pushes the impl that makes `ty` implement `trait_ty` as one of exactly these two types,
	/// which is how the later stages look impls up.
	pub fn materialize(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ty: hir::TypeId,
		trait_ty: hir::TypeId,
	) -> bool {
		if !ctx.cmap.materialized.insert((ty, trait_ty)) {
			return false;
		}
		let written = ctx
			.type_impls
			.get(&ty)
			.is_some_and(|methods| methods.traits.contains_key(&trait_ty));
		if written {
			return false;
		}
		let Some(found) = Self::find_impl(ctx, sum, ty, trait_ty) else {
			return false;
		};
		let Some(item) = Self::lowered(ctx, sum, &found) else {
			return false;
		};
		let exact = |ctx: &Ctx, item: hir::ItemId| {
			matches!(ctx.get(item).kind, hir::ItemKind::Impl { type_ty, trait_ty: Some(of), .. }
				if type_ty == ty && of == trait_ty)
		};
		let item = match found.generic {
			Some(generic) => Specialization::spec_item(ctx, sum, generic, &found.args, item),
			None => item,
		};
		if !exact(ctx, item) {
			let mut copy = *ctx.get(item);
			if let hir::ItemKind::Impl {
				type_ty,
				trait_ty: of,
				..
			} = &mut copy.kind
			{
				*type_ty = ty;
				*of = Some(trait_ty);
			}
			copy.push(ctx.cre);
		}
		true
	}

	/// Pushes the impls the method table of `ty` as `dyn trait_ty` is made of.
	pub fn materialize_dyn(ctx: &mut Ctx, sum: &mut Summary, ty: hir::TypeId, trait_ty: hir::TypeId) {
		let traits = Self::dyn_methods(ctx, trait_ty)
			.into_iter()
			.map(|method| method.trait_ty)
			.unique()
			.collect_vec();
		for trait_ty in traits {
			Self::materialize(ctx, sum, ty, trait_ty);
		}
	}

	/// The associated types of `ty` are those the target `&dyn Trait` fixes.
	pub fn check_dyn_types(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ty: hir::TypeId,
		target: hir::TypeId,
		pos: Span,
	) -> Status<()> {
		let hir::TypeKind::Ref { kind, .. } = ctx.get(target).kind else {
			unreachable!()
		};
		let hir::TypeKind::DynTrait(trait_ty, types) = ctx.get(kind).kind else {
			unreachable!()
		};
		let names = Self::assoc_names(ctx, trait_ty);
		for id in ctx.extra_get(types).collect_vec() {
			let hir::Thing::NamedType(name, want) = *ctx.get(id) else {
				unreachable!()
			};
			let idx = names.iter().position(|&n| n == name).unwrap();
			let found = Self::assoc(ctx, sum, ty, trait_ty, idx as u32);
			if found.is_none_or(|found| !Self::same(ctx, want, found)) {
				let found = found.map_or("_".to_string(), |ty| ctx.type_name(sum, ty));
				ret_err!(
					sum,
					Message::error(
						MISMATCHED_TYPES.args(&[&ctx.type_name(sum, want), &found]),
						Label::new_pos(pos)
					)
				);
			}
		}
		Success(())
	}

	/// Pushes the `Copy` and `Drop` impls of every generic instance this crate uses.
	pub fn materialize_marked(ctx: &mut Ctx, sum: &mut Summary) {
		let traits: Vec<_> = [LangKey::TraitCopy, LangKey::TraitDrop]
			.into_iter()
			.filter_map(|key| ctx.lang_trait(&mut Summary::new(), key, Span::BUILTIN).ok())
			.collect();
		let mut seen = FxHashSet::default();
		let (mut types, mut exprs) = (0, 0);

		// An impl may bring new types, and those new impls.
		loop {
			let mut work: Vec<hir::TypeId> = (types..ctx.cre.len::<hir::Type>())
				.map(|idx| ctx.cre.id_at(idx))
				.collect();
			types += work.len();
			let count = ctx.cre.len::<hir::Expr>();
			work.extend((exprs..count).map(|idx| ctx.cre.get(ctx.cre.id_at::<hir::Expr>(idx)).ety));
			exprs = count;
			if work.is_empty() {
				return;
			}

			while let Some(ty) = work.pop() {
				if !seen.insert(ty) {
					continue;
				}
				work.extend(Self::parts(ctx, ty));
				if ctx.spec_of_type(ty).is_some() {
					for &trait_ty in &traits {
						Self::materialize(ctx, sum, ty, trait_ty);
					}
				}
			}
		}
	}

	/// The types a value of `ty` is made of.
	pub fn parts(ctx: &Ctx, ty: hir::TypeId) -> Vec<hir::TypeId> {
		use hir::TypeKind as K;

		match ctx.get(ty).kind {
			K::Ref { kind, .. }
			| K::Ptr { kind, .. }
			| K::Slice(kind)
			| K::Array(kind, _)
			| K::Range(kind) => vec![kind],
			K::Tuple(items) | K::ItemTuple { fields: items, .. } => ctx.extra_get(items).collect(),
			K::Struct(fields) | K::ItemStruct { fields, .. } | K::ItemVariant { cases: fields, .. } => {
				ctx
					.extra_get(fields)
					.filter_map(|id| match *ctx.get(id) {
						hir::Thing::NamedType(_, ty) | hir::Thing::Case(_, ty, _) => Some(ty),
						_ => None,
					})
					.collect()
			}
			_ => vec![],
		}
	}

	fn lowered(ctx: &mut Ctx, sum: &mut Summary, found: &ImplMatch) -> Option<hir::ItemId> {
		match found.item {
			ImplRef::Ast(id) => ItemLow::low(ctx, sum, id).ok().flatten(),
			ImplRef::Hir(id) => Some(id),
		}
	}

	/// The method `idx` of `trait_ty` that `ty` has by an impl; `None` while `ty` is a parameter.
	pub fn method(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ty: hir::TypeId,
		trait_ty: hir::TypeId,
		idx: u32,
	) -> Option<hir::ItemId> {
		if Self::is_param(ctx, ty) {
			return None;
		}
		let hir::TypeKind::ItemTrait { methods, .. } = ctx.get(trait_ty).kind else {
			return None;
		};
		let hir::Thing::NamedType(name, _) = *ctx.get(ctx.extra_get(methods).nth(idx as usize)?) else {
			return None;
		};

		let found = Self::find_impl(ctx, sum, ty, trait_ty)?;
		let item = Self::lowered(ctx, sum, &found)?;
		let hir::ItemKind::Impl { methods, .. } = ctx.get(item).kind else {
			return None;
		};
		let method = ctx
			.extra_get(methods)
			.find(|&m| ctx.get(m).name == Some(name))?;
		Some(match found.generic {
			Some(generic) => Specialization::spec_item(ctx, sum, generic, &found.args, method),
			None => method,
		})
	}

	/// What the associated type `idx` of `trait_ty` is for `ty`; `None` if only an impl can tell.
	pub fn assoc(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ty: hir::TypeId,
		trait_ty: hir::TypeId,
		idx: u32,
	) -> Option<hir::TypeId> {
		let name = *Self::assoc_names(ctx, trait_ty).get(idx as usize)?;
		let named = |ctx: &Ctx, types: hir::ThingRng| {
			ctx.extra_get(types).find_map(|id| match *ctx.get(id) {
				hir::Thing::NamedType(n, ty) if n == name => Some(ty),
				_ => None,
			})
		};

		if Self::is_param(ctx, ty) {
			return Self::of(ctx, ty)
				.into_iter()
				.filter(|bound| Self::same(ctx, bound.trait_ty, trait_ty))
				.find_map(|bound| named(ctx, bound.types?));
		}

		if let hir::TypeKind::DynTrait(of, types) = ctx.get(ty).kind
			&& Self::same(ctx, of, trait_ty)
		{
			return named(ctx, types);
		}

		let Some(found) = Self::find_impl(ctx, sum, ty, trait_ty) else {
			let (ty, trait_ty) = Self::through_ref(ctx, sum, ty, trait_ty)?;
			return Self::assoc(ctx, sum, ty, trait_ty, idx);
		};
		let item = Self::lowered(ctx, sum, &found)?;
		let hir::ItemKind::Impl { types, .. } = ctx.get(item).kind else {
			return None;
		};
		let assoc = named(ctx, types)?;
		Some(match found.generic {
			Some(generic) => Specialization::spec_type(ctx, sum, generic, &found.args, assoc),
			None => assoc,
		})
	}

	/// The associated types of `trait_ty` that its first method fixes by returning `ret`.
	pub fn returned_assocs(
		ctx: &Ctx,
		trait_ty: hir::TypeId,
		ret: hir::TypeId,
	) -> Vec<(u32, hir::TypeId)> {
		let method = Self::dyn_methods(ctx, trait_ty)
			.into_iter()
			.next()
			.filter(|method| method.trait_ty == trait_ty);
		let Some(hir::DynMethod { fun, .. }) = method else {
			return vec![];
		};
		let hir::TypeKind::Fun { ret: pat, .. } = ctx.get(fun).kind else {
			return vec![];
		};
		let mut found = vec![];
		if !Self::fits_ret(ctx, pat, ret, &mut found) {
			return vec![];
		}
		found
	}

	/// Whether an associated type of `trait_ty` is the trait's own, not `T::Out` of a parameter.
	pub fn is_own_assoc(ctx: &Ctx, trait_ty: hir::TypeId) -> bool {
		!matches!(ctx.get(trait_ty).kind, hir::TypeKind::TraitFrom { .. })
	}

	/// Whether `ret` is `pat` with the associated types in `found`.
	pub fn fits_ret(
		ctx: &Ctx,
		pat: hir::TypeId,
		ret: hir::TypeId,
		found: &mut Vec<(u32, hir::TypeId)>,
	) -> bool {
		use hir::TypeKind as K;

		match (ctx.get(pat).kind, ctx.get(ret).kind) {
			(K::AssociatedType { idx, trait_ty }, _) if Self::is_own_assoc(ctx, trait_ty) => {
				if let Some(&(_, known)) = found.iter().find(|&&(i, _)| i == idx) {
					return Self::same(ctx, known, ret);
				}
				found.push((idx, ret));
				true
			}
			(
				K::Ref {
					kind: p, ism: m, ..
				},
				K::Ref {
					kind: r, ism: n, ..
				},
			)
			| (
				K::Ptr {
					kind: p, ism: m, ..
				},
				K::Ptr {
					kind: r, ism: n, ..
				},
			) if m == n => Self::fits_ret(ctx, p, r, found),
			(K::Slice(p), K::Slice(r)) => Self::fits_ret(ctx, p, r, found),
			(K::Tuple(p), K::Tuple(r)) if p.count() == r.count() => ctx
				.extra_get(p)
				.zip(ctx.extra_get(r))
				.all(|(p, r)| Self::fits_ret(ctx, p, r, found)),
			_ => match (Self::instance_of(ctx, pat), Self::instance_of(ctx, ret)) {
				(Some((p, p_args)), Some((r, r_args))) if p == r && p_args.len() == r_args.len() => {
					p_args.into_iter().zip(r_args).all(|(p, r)| {
						if p.kind() == hir::id::NodeKind::Type && r.kind() == hir::id::NodeKind::Type {
							let (p, r) = (hir::TypeId::from_any(p), hir::TypeId::from_any(r));
							return Self::fits_ret(ctx, p, r, found);
						}
						Self::same_arg(ctx, p, r)
					})
				}
				_ => Self::same(ctx, pat, ret),
			},
		}
	}

	pub fn dyn_methods(ctx: &Ctx, trait_ty: hir::TypeId) -> Vec<hir::DynMethod> {
		hir::DynMethod::all(&|cid| ctx.get_krate(cid), trait_ty)
	}

	/// Whether `Self` is in `ty`.
	pub fn names_self(ctx: &Ctx, ty: hir::TypeId) -> bool {
		if ctx.get(ty).kind == hir::TypeKind::GenericSelfType {
			return true;
		}
		if let Some(spec) = ctx.spec_of_type(ty) {
			return spec.args.iter().any(|&arg| {
				arg.kind() == hir::id::NodeKind::Type && Self::names_self(ctx, hir::TypeId::from_any(arg))
			});
		}
		ctx.get(ty).kind.path().is_none()
			&& Self::parts(ctx, ty)
				.into_iter()
				.any(|part| Self::names_self(ctx, part))
	}

	/// Whether two `dyn` fix their associated types alike.
	pub fn same_types(ctx: &Ctx, a: hir::ThingRng, b: hir::ThingRng) -> bool {
		let types = |rng| {
			ctx
				.extra_get(rng)
				.filter_map(|id| match *ctx.get(id) {
					hir::Thing::NamedType(name, ty) => Some((name, ty)),
					_ => None,
				})
				.collect_vec()
		};
		let (a, b) = (types(a), types(b));
		a.len() == b.len()
			&& a
				.iter()
				.zip(&b)
				.all(|(a, b)| a.0 == b.0 && Self::same(ctx, a.1, b.1))
	}

	/// The methods `sid` of the trait `of_trait` that `dyn_ty` has; `idx` is the slot in its
	/// method table.
	pub fn dyn_op_methods(
		ctx: &mut Ctx,
		sum: &mut Summary,
		dyn_ty: hir::TypeId,
		sid: Sid,
		of_trait: Option<hir::DefPathId>,
		pos: Span,
	) -> Vec<hir::ExprId> {
		let hir::TypeKind::DynTrait(iface_ty, _) = ctx.get(dyn_ty).kind else {
			return vec![];
		};
		let mut found = vec![];
		for (idx, method) in Self::dyn_methods(ctx, iface_ty).into_iter().enumerate() {
			let path = ctx
				.type_path(method.trait_ty)
				.map(|path| ctx.base_path(path));
			if method.name != sid || path != of_trait {
				continue;
			}
			let ety = Self::for_self(ctx, sum, method.fun, dyn_ty, method.trait_ty);
			let callee = hir::Expr {
				kind: hir::ExprKind::TraitMethod {
					self_ty: dyn_ty,
					trait_ty: method.trait_ty,
					idx: idx as u32,
					held: Self::returns_held(ctx, method.trait_ty, method.fun),
				},
				category: ExprCategory::RValue,
				pos,
				ety,
			};
			found.push(callee.push(ctx.cre));
		}
		found
	}

	/// The type of `method` when called through `dyn_ty`: `self` stays thin, as the method table
	/// has it, and the associated types are the ones `dyn_ty` fixes.
	pub fn dyn_fun(
		ctx: &mut Ctx,
		sum: &mut Summary,
		dyn_ty: hir::TypeId,
		method: hir::DynMethod,
	) -> hir::TypeId {
		let hir::TypeKind::Fun {
			self_kind: this, ..
		} = ctx.get(method.fun).kind
		else {
			unreachable!()
		};
		let fun = Self::for_self(ctx, sum, method.fun, dyn_ty, method.trait_ty);
		if let hir::TypeKind::Fun { self_kind, .. } = &mut ctx.cre.get_mut(fun).kind {
			*self_kind = this;
		}
		fun
	}

	pub fn assoc_names(ctx: &Ctx, trait_ty: hir::TypeId) -> Vec<Sid> {
		let hir::TypeKind::ItemTrait { types, .. } = ctx.get(trait_ty).kind else {
			return vec![];
		};
		ctx
			.extra_get(types)
			.filter_map(|id| match *ctx.get(id) {
				hir::Thing::Name(name) | hir::Thing::NamedType(name, _) => Some(name),
				_ => None,
			})
			.collect()
	}

	/// Whether both name one type, wherever they were written.
	pub fn same(ctx: &Ctx, a: hir::TypeId, b: hir::TypeId) -> bool {
		if a == b {
			return true;
		}
		if let (Some((origin1, args1)), Some((origin2, args2))) =
			(Self::instance_of(ctx, a), Self::instance_of(ctx, b))
		{
			return origin1 == origin2
				&& args1.len() == args2.len()
				&& args1
					.iter()
					.zip(&args2)
					.all(|(&a, &b)| Self::same_arg(ctx, a, b));
		}

		// What converts is not the same: `&uniq T` to `&T`, or `!` to anything.
		let (a_kind, b_kind) = (ctx.get(a).kind, ctx.get(b).kind);
		if let (hir::TypeKind::Ref { ism: a, .. }, hir::TypeKind::Ref { ism: b, .. }) = (a_kind, b_kind)
			&& a != b
		{
			return false;
		}
		let literal = [a_kind, b_kind].iter().any(|kind| {
			matches!(
				kind,
				hir::TypeKind::InferInt(_) | hir::TypeKind::InferFloat(_)
			)
		});
		if !literal && std::mem::discriminant(&a_kind) != std::mem::discriminant(&b_kind) {
			return false;
		}
		if let (Some(a), Some(b)) = (a_kind.path(), b_kind.path()) {
			return a == b;
		}
		if a_kind == hir::TypeKind::GenericSelfType {
			return true;
		}
		if let (hir::TypeKind::Ref { kind: a, .. }, hir::TypeKind::Ref { kind: b, .. }) =
			(a_kind, b_kind)
			&& ctx.get(a).kind == hir::TypeKind::GenericSelfType
		{
			return ctx.get(b).kind == hir::TypeKind::GenericSelfType;
		}
		TypeMatch::matches(ctx, &mut Summary::new(), a, b, Span::BUILTIN, None).is_success()
	}

	pub fn same_arg(ctx: &Ctx, a: hir::AnyId, b: hir::AnyId) -> bool {
		use hir::id::NodeKind as N;

		if a == b {
			return true;
		}
		match (a.kind(), b.kind()) {
			(N::Type, N::Type) => Self::same(ctx, hir::TypeId::from_any(a), hir::TypeId::from_any(b)),
			(N::Expr, N::Expr) => {
				let (a, b) = (hir::ExprId::from_any(a), hir::ExprId::from_any(b));
				ctx.get(a).kind == ctx.get(b).kind
					|| Count::of(ctx, a).is_some_and(|n| Some(n) == Count::of(ctx, b))
			}
			_ => false,
		}
	}

	/// The template of a generic type and its arguments. The template itself, which its own block
	/// names, has the block's parameters.
	pub fn instance_of(ctx: &Ctx, ty: hir::TypeId) -> Option<(hir::SpecOrigin, Vec<hir::AnyId>)> {
		if let Some(SpecInfo { origin, args, .. }) = ctx.spec_of_type(ty) {
			return Some((origin, args));
		}
		let generic = ctx.cmap.generic_types.get(&ty)?;
		let args = ctx.cmap.own_args.get(generic)?;
		Some((hir::SpecOrigin::Type(ty), args.clone()))
	}


	// Parameters

	/// A type parameter, or an associated type of one.
	pub fn is_param(ctx: &Ctx, ty: hir::TypeId) -> bool {
		matches!(
			ctx.get(ty).kind,
			hir::TypeKind::GenericType { .. } | hir::TypeKind::AssociatedType { .. }
		)
	}

	/// The traits `ty` is required to implement, with the traits those require.
	fn of(ctx: &Ctx, ty: hir::TypeId) -> Vec<Bound> {
		let mut bounds: Vec<Bound> = vec![];
		let hir::TypeKind::GenericType { generic, .. } = ctx.get(ty).kind else {
			return bounds;
		};
		let hir::ItemKind::GenericNS { reqs, .. } = ctx.get(generic).kind else {
			return bounds;
		};

		for id in ctx.extra_get(reqs) {
			if let hir::Thing::Require {
				ty: of,
				trait_ty,
				types,
			} = *ctx.get(id)
				&& ctx.get(of).kind == ctx.get(ty).kind
			{
				bounds.push(Bound {
					trait_ty,
					types: Some(types),
				});
			}
		}

		let mut next = 0;
		while next < bounds.len() {
			if let hir::TypeKind::ItemTrait { reqs, .. } = ctx.get(bounds[next].trait_ty).kind {
				for trait_ty in ctx.extra_get(reqs) {
					if !bounds.iter().any(|b| Self::same(ctx, b.trait_ty, trait_ty)) {
						bounds.push(Bound {
							trait_ty,
							types: None,
						});
					}
				}
			}
			next += 1;
		}
		bounds
	}

	/// The methods `sid` the parameter `ty` has by its requirements; with `of_trait`, only those
	/// of that trait.
	pub fn param_methods(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ty: hir::TypeId,
		sid: Sid,
		of_trait: Option<hir::DefPathId>,
		pos: Span,
	) -> Vec<hir::ExprId> {
		let mut found = vec![];
		for Bound { trait_ty, .. } in Self::of(ctx, ty) {
			let path = ctx.type_path(trait_ty).map(|path| ctx.base_path(path));
			if of_trait.is_some() && path != of_trait {
				continue;
			}
			let hir::TypeKind::ItemTrait { methods, .. } = ctx.get(trait_ty).kind else {
				continue;
			};
			let method = ctx
				.extra_get(methods)
				.enumerate()
				.find_map(|(idx, id)| match *ctx.get(id) {
					hir::Thing::NamedType(name, fun) if name == sid => Some((idx as u32, fun)),
					_ => None,
				});
			let Some((idx, fun)) = method else {
				continue;
			};

			let ety = Self::for_self(ctx, sum, fun, ty, trait_ty);
			found.push(
				hir::Expr {
					kind: hir::ExprKind::TraitMethod {
						self_ty: ty,
						trait_ty,
						idx,
						held: Self::returns_held(ctx, trait_ty, fun),
					},
					category: ExprCategory::RValue,
					pos,
					ety,
				}
				.push(ctx.cre),
			);
		}
		found
	}

	/// The instance of the trait `of` that `ty` implements, if there is only one but for the
	/// receiver.
	pub fn sole_trait(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ty: hir::TypeId,
		of: hir::TypeId,
	) -> Option<hir::TypeId> {
		let traits = Self::instances(ctx, sum, ty, of);
		let first = *traits.first()?;
		let params = |ctx: &Ctx, of| {
			let spec = ctx.spec_of_type(of)?;
			let from = Specialization::has_receiver(ctx, spec.generic) as usize;
			Some(spec.args[from..].to_vec())
		};
		let same = |&other: &hir::TypeId| match (params(ctx, first), params(ctx, other)) {
			(Some(a), Some(b)) => a.iter().zip(&b).all(|(&a, &b)| Self::same_arg(ctx, a, b)),
			_ => true,
		};
		traits.iter().all(same).then_some(first)
	}

	/// The instances of the trait `of` that `ty` implements.
	fn instances(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ty: hir::TypeId,
		of: hir::TypeId,
	) -> Vec<hir::TypeId> {
		let base_of = |ctx: &Ctx, of| ctx.type_path(of).map(|path| ctx.base_path(path));
		let base = base_of(ctx, of);
		let mut traits: Vec<hir::TypeId> = Self::of(ctx, ty)
			.into_iter()
			.map(|bound| bound.trait_ty)
			.filter(|&of| base_of(ctx, of) == base)
			.collect();
		if traits.is_empty() {
			for (pat, pat_trait, _) in Self::impls(ctx, base) {
				traits.extend(GenericImpl::trait_for(ctx, sum, (pat, pat_trait), ty));
			}
		}
		traits
	}

	/// The generic block of the trait `trait_ty`, from the parameters its methods name.
	pub fn block_of(ctx: &Ctx, trait_ty: hir::TypeId) -> Option<hir::ItemId> {
		let hir::TypeKind::ItemTrait { methods, .. } = ctx.get(trait_ty).kind else {
			return None;
		};
		ctx.extra_get(methods).find_map(|id| match *ctx.get(id) {
			hir::Thing::NamedType(_, fun) => GenericImpl::generic_in(ctx, fun),
			_ => None,
		})
	}

	/// What `ty` is called with, when all its impls of `Call` agree on it.
	pub fn call_args(ctx: &mut Ctx, sum: &mut Summary, ty: hir::TypeId) -> Option<hir::TypeId> {
		let call = ctx
			.lang_trait(&mut Summary::new(), LangKey::TraitCall, Span::BUILTIN)
			.ok()?;
		let of = Self::sole_trait(ctx, sum, ty, call)?;
		Some(hir::TypeId::from_any(*ctx.spec_of_type(of)?.args.get(1)?))
	}

	/// The associated type `idx` of `trait_ty` for `self_ty`, which stays open for a parameter.
	pub fn project(
		ctx: &mut Ctx,
		sum: &mut Summary,
		self_ty: hir::TypeId,
		trait_ty: hir::TypeId,
		idx: u32,
	) -> hir::TypeId {
		if let Some(ty) = Self::assoc(ctx, sum, self_ty, trait_ty, idx) {
			return ty;
		}
		let owner = ctx.tin.ty_trait_from(ctx.cre, self_ty, trait_ty);
		hir::Type {
			kind: hir::TypeKind::AssociatedType {
				trait_ty: owner,
				idx,
			},
			layout: hir::Layout::STATIC,
			attr: TypeAttr::empty(),
		}
		.push(ctx.cre)
	}

	/// The type `ty::name`, by a requirement on the parameter `ty` or an impl of the type `ty`.
	pub fn assoc_named(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ty: hir::TypeId,
		name: ast::Ident,
	) -> Status<Option<hir::TypeId>> {
		let traits: Vec<hir::TypeId> = if Self::is_param(ctx, ty) {
			Self::of(ctx, ty).iter().map(|b| b.trait_ty).collect()
		} else if let hir::TypeKind::GenericSelfType = ctx.get(ty).kind {
			let reqs = ctx.cmap.trait_reqs.last().copied();
			reqs.map_or(vec![], |reqs| ctx.extra_get(reqs).collect())
		} else {
			Self::traits_of(ctx, sum, ty)
		};

		let mut found: Vec<(hir::TypeId, u32)> = vec![];
		for trait_ty in traits {
			let idx = Self::assoc_names(ctx, trait_ty)
				.iter()
				.position(|&n| n == name.sid());
			if let Some(idx) = idx
				&& !found.iter().any(|&(of, _)| Self::same(ctx, of, trait_ty))
			{
				found.push((trait_ty, idx as u32));
			}
		}
		match found[..] {
			[] => Success(None),
			[(trait_ty, idx)] => {
				ctx.note_member(name, trait_ty, name.sid());
				Success(Some(Self::project(ctx, sum, ty, trait_ty, idx)))
			}
			_ => ret_err!(
				sum,
				Message::error(
					MORE_THAN_ONE_TRAIT_OF_X_HAS_X.args(&[&ctx.type_name(sum, ty), name.str(ctx.far)]),
					Label::new_pos(name)
				)
			),
		}
	}

	/// The traits the type `ty` implements.
	fn traits_of(ctx: &mut Ctx, sum: &mut Summary, ty: hir::TypeId) -> Vec<hir::TypeId> {
		let mut bases = vec![];
		let written = ctx.type_impls.values().flat_map(|m| m.traits.keys());
		let loaded = ctx.imods.iter().flat_map(|&cid| {
			let krate = ctx.ideps.get(cid);
			let of = |item: hir::ItemId| match krate.get(item).kind {
				hir::ItemKind::Impl { trait_ty, .. } => trait_ty,
				_ => None,
			};
			krate.impl_items().into_iter().filter_map(of)
		});
		for of in written.copied().chain(loaded) {
			if !Self::assoc_names(ctx, of).is_empty() && !bases.contains(&of) {
				bases.push(of);
			}
		}
		bases.retain(|&of| Self::find_impl(ctx, sum, ty, of).is_some());
		bases
	}

	/// `ty` of the declaration of `trait_ty`, with `Self` and its associated types those of
	/// `self_ty`.
	fn for_self(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ty: hir::TypeId,
		self_ty: hir::TypeId,
		trait_ty: hir::TypeId,
	) -> hir::TypeId {
		Self::in_trait(ctx, sum, ty, self_ty, Some(trait_ty))
	}

	/// `ty` of the declaration of a trait, with the associated types of the traits it requires those
	/// of `self_ty`.
	pub fn for_required(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ty: hir::TypeId,
		self_ty: hir::TypeId,
	) -> hir::TypeId {
		Self::in_trait(ctx, sum, ty, self_ty, None)
	}

	/// `Self` and the trait's own associated types stay without `trait_ty`.
	fn in_trait(
		ctx: &mut Ctx,
		sum: &mut Summary,
		ty: hir::TypeId,
		self_ty: hir::TypeId,
		trait_ty: Option<hir::TypeId>,
	) -> hir::TypeId {
		use hir::TypeKind as K;

		let it = *ctx.get(ty);
		let kind = match it.kind {
			K::GenericSelfType => return trait_ty.map_or(ty, |_| self_ty),
			K::AssociatedType { idx, trait_ty: of } if Self::is_own_assoc(ctx, of) => {
				return match trait_ty {
					Some(trait_ty) => Self::project(ctx, sum, self_ty, trait_ty, idx),
					None => ty,
				};
			}
			// `Self::Out` of a trait that this one requires.
			K::AssociatedType { idx, trait_ty: of }
				if let K::TraitFrom {
					hidden,
					trait_ty: of,
				} = ctx.get(of).kind =>
			{
				let hidden = match ctx.get(hidden).kind {
					K::GenericSelfType => self_ty,
					_ => return ty,
				};
				return Self::project(ctx, sum, hidden, of, idx);
			}

			K::Ref {
				kind,
				ism,
				poly_mut,
				addrspace,
				lifetime,
				view,
			} => {
				let kind = Self::in_trait(ctx, sum, kind, self_ty, trait_ty);
				return ctx
					.tin
					.ty_ref_full(ctx.cre, kind, ism, poly_mut, addrspace, lifetime, view);
			}
			K::Ptr {
				kind,
				ism,
				addrspace,
			} => {
				let kind = Self::in_trait(ctx, sum, kind, self_ty, trait_ty);
				return ctx.tin.ty_ptr(ctx.cre, kind, ism, addrspace);
			}
			K::Slice(kind) => {
				let kind = Self::in_trait(ctx, sum, kind, self_ty, trait_ty);
				return ctx.tin.ty_slice(ctx.cre, kind);
			}
			K::Array(kind, len) => K::Array(Self::in_trait(ctx, sum, kind, self_ty, trait_ty), len),
			K::Vector(kind, len) => K::Vector(Self::in_trait(ctx, sum, kind, self_ty, trait_ty), len),
			K::Tuple(items) => {
				let items = ctx.extra_get(items).collect_vec();
				let items = items
					.into_iter()
					.map(|ty| Self::in_trait(ctx, sum, ty, self_ty, trait_ty))
					.collect_vec();
				K::Tuple(ctx.cre.extra(&items))
			}
			K::Fun {
				self_kind,
				args,
				ret,
				named,
			} => {
				let params = ctx.extra_get(args).map(|id| *ctx.get(id)).collect_vec();
				let params = params
					.into_iter()
					.map(|param| {
						let hir::Thing::NamedType(name, ty) = param else {
							unreachable!()
						};
						let ty = Self::in_trait(ctx, sum, ty, self_ty, trait_ty);
						hir::Thing::NamedType(name, ty).push(ctx.cre)
					})
					.collect_vec();
				K::Fun {
					self_kind: self_kind.map(|ty| Self::in_trait(ctx, sum, ty, self_ty, trait_ty)),
					args: ctx.cre.extra(&params),
					ret: Self::in_trait(ctx, sum, ret, self_ty, trait_ty),
					named,
				}
			}

			_ => {
				let Some(SpecInfo {
					generic,
					origin: hir::SpecOrigin::Type(template),
					args,
				}) = ctx.spec_of_type(ty)
				else {
					return ty;
				};
				let new = args
					.iter()
					.map(|&arg| match arg.kind() {
						hir::id::NodeKind::Type => {
							Self::in_trait(ctx, sum, hir::TypeId::from_any(arg), self_ty, trait_ty).to_any()
						}
						_ => arg,
					})
					.collect_vec();
				if new == args {
					return ty;
				}
				return Specialization::spec_type(ctx, sum, generic, &new, template);
			}
		};
		hir::Type { kind, ..it }.push(ctx.cre)
	}
}
