// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use itertools::{Itertools, izip};
use qwc_comptime::{Evaluator, GetConst};
use qwc_diagnostic::{
	Applicability, Label, Message,
	Status::{self, Success},
	StatusApi, Suggestion, Summary,
	msg::*,
	ret_err, send_err,
};
use qwc_ast as ast;
use qwc_hir::{self as hir, PushOkApi, Span, TypeAttr};

use qwc_target::DialectOption;
use rustc_hash::FxHashMap;
use crate::{Bounds, Ctx, ExprLow, FunCtx, HiddenSpace, Specialization};

mod combinated_p;
mod enum_p;
mod fun_p;
mod helper;
mod hint_p;
pub(crate) mod int_p;
mod nominal_p;
pub(crate) mod resolve_p;
mod spec_p;
mod trait_p;
mod variant_p;
pub use variant_p::LangVariant;
pub use hint_p::TypeHint;


pub struct TypeLow;

impl TypeLow {
	/// A bare generic whose parameters all have defaults becomes its default instance
	pub fn low(ctx: &mut Ctx, sum: &mut Summary, id: ast::TypeId) -> Status<hir::TypeId> {
		let ty = Self::low_allow_generic(ctx, sum, id)?;
		let ty = Self::apply_defaults(ctx, sum, ty);
		if matches!(ctx.get(ty).kind, hir::TypeKind::GenericRaw { .. }) {
			return Self::missing_args(ctx, sum, id, "...");
		}
		Status::Success(ty)
	}

	pub fn read_layout(
		ctx: &Ctx,
		sum: &mut Summary,
		attrs: Option<&Vec<qwc_ast::Attribute>>,
	) -> Status<hir::TypeAttr> {
		helper::read_layout(ctx, sum, attrs)
	}

	pub fn apply_defaults(ctx: &mut Ctx, sum: &mut Summary, ty: hir::TypeId) -> hir::TypeId {
		let hir::TypeKind::GenericRaw { generic, kind } = ctx.get(ty).kind else {
			return ty;
		};
		if !Specialization::all_defaulted(ctx, generic) {
			return ty;
		}
		let fctx = FunCtx::new_const(Span::BUILTIN);
		match Specialization::low_args(ctx, sum, &fctx, generic, &[], Span::BUILTIN) {
			Status::Success(args) => Specialization::spec_type(ctx, sum, generic, &args, kind),
			_ => ty,
		}
	}

	/// Lowers `id` anew the next time, for another `Self`; the types it names stay.
	pub fn forget(ctx: &mut Ctx, id: ast::TypeId) {
		use ast::TypeKind as K;

		let mut work = vec![id];
		while let Some(id) = work.pop() {
			ctx.cmap.cache_type.remove(&id);
			let params = |rng: ast::ThingRng| {
				ctx
					.src
					.extra_get(rng)
					.filter_map(|id| match ctx.src.get(id).kind {
						ast::ThingKind::NamedType(_, ty) => Some(ty),
						_ => None,
					})
			};
			match ctx.src.get(id).kind {
				K::Ptr { kind, .. }
				| K::Ref { kind, .. }
				| K::Vector(kind, _)
				| K::VScale(kind)
				| K::Array(kind, _)
				| K::Slice(kind)
				| K::Range(kind)
				| K::Option(kind)
				| K::Dyn(kind) => work.push(kind),
				K::Result { sub, err } => work.extend([sub, err]),
				K::Path(items) | K::TupleAnon(items) => work.extend(ctx.src.extra_get(items)),
				K::Fun {
					self_kind,
					args,
					ret,
					..
				} => work.extend(self_kind.into_iter().chain(params(args)).chain(ret)),
				K::Spec { base, args } => {
					work.push(base);
					work.extend(
						ctx
							.src
							.extra_any_get(args)
							.filter(|arg| arg.kind() == ast::id::NodeKind::Type)
							.map(ast::TypeId::from_any),
					);
				}
				_ => {}
			}
		}
	}

	pub fn low_allow_generic(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: ast::TypeId,
	) -> Status<hir::TypeId> {
		if let Some(&id) = ctx.cmap.cache_type.get(&id) {
			return Status::Success(id);
		}

		// A type may refer to itself while its parts are being lowered.
		if let Some(&id) = ctx.cmap.open_types.get(&id) {
			return Status::Success(id);
		}

		if !ctx.cmap.lowering_types.insert(id) {
			let pos = ctx.src.get(id).pos;
			ret_err!(
				sum,
				Message::error(
					INVALID_VALUE.args(&["cyclic type definition"]),
					Label::new_pos(pos)
				)
			);
		}

		let res = Self::low_inner(ctx, sum, id);
		ctx.cmap.lowering_types.remove(&id);
		res
	}

	fn low_inner(ctx: &mut Ctx, sum: &mut Summary, id: ast::TypeId) -> Status<hir::TypeId> {
		let it = ctx.src.get(id);

		use ast::TypeKind::*;
		let it = match it.kind {
			// Resolve
			Nick(ident) => resolve_p::low_nick(ctx, sum, it, ident)?,
			Path(rng) => resolve_p::low_path(ctx, sum, it, rng)?,

			// Basic
			Unit => ctx.prims.ty_unit,
			Never => ctx.prims.ty_never,

			// Reference
			Ref {
				kind,
				ism,
				poly_mut,
				addrspace,
				lifetime,
				view,
			} => Self::low_ref(ctx, sum, it, kind, ism, poly_mut, addrspace, lifetime, view)?,
			Ptr {
				kind,
				ism,
				addrspace,
			} => Self::low_ptr(ctx, sum, it, kind, ism, addrspace)?,

			// Vector
			Vector(kind, ext) => Self::low_vector(ctx, sum, kind, ext)?,
			VScale(kind) => Self::low_vscale(ctx, sum, kind)?,

			// Sequentiel
			Array(kind, ext) => Self::low_array(ctx, sum, kind, ext)?,
			Slice(kind) => Self::low_slice(ctx, sum, kind)?,

			// Combinated
			Struct { path, .. } | Tuple { path, .. } => nominal_p::NominalLow::low(ctx, sum, id, path)?,

			TupleAnon(rng) => combinated_p::low_tuple_anon(ctx, sum, rng)?,

			Range(kind) => Self::low_range(ctx, sum, kind)?,

			// Trait
			Trait { fields, reqs, path } => trait_p::low_trait(ctx, sum, path, fields, reqs)?,
			Dyn(inner) => Self::low_dyn(ctx, sum, it.pos, inner)?,

			// Enum
			Enum { repr, fields, path } => enum_p::low_enum(ctx, sum, path, repr, fields)?,
			Flags { repr, fields, path } => enum_p::low_flags(ctx, sum, path, repr, fields)?,

			// Variant
			Variant { path, .. } => nominal_p::NominalLow::low(ctx, sum, id, path)?,
			Option(kind) => variant_p::low_option(ctx, sum, kind)?,
			Result { sub, err } => variant_p::low_result(ctx, sum, sub, err)?,

			// Context
			SelfT => match ctx.cmap.self_ty.last() {
				Some(&v) => return Status::Success(v),
				None => ret_err!(
					sum,
					Message::error(
						SELF_TYPE_IS_ONLY_ALLOWED_IN_ASSOCIATED_CONTEXT,
						Label::new_pos(it.pos)
					)
				),
			},

			// Function
			Fun {
				self_kind,
				args,
				ret,
				named,
				..
			} => fun_p::low_fun(ctx, sum, self_kind, args, ret, named)?,

			// Specialize
			Spec { base, args } => spec_p::low_specialize(ctx, sum, it, base, args)?,
			Sam {
				base,
				receiver,
				args,
				ret,
			} => spec_p::low_sam(ctx, sum, it, base, receiver, args, ret)?,

			_ => ret_err!(
				sum,
				Message::error(
					X_IS_NOT_SUPPORTED_YET.args(&["this type"]),
					Label::new_pos(it.pos)
				)
			),
		};

		ctx.cmap.cache_type.insert(id, it);

		Status::Success(it)
	}


	fn low_dyn(
		ctx: &mut Ctx,
		sum: &mut Summary,
		pos: Span,
		inner: ast::TypeId,
	) -> Status<hir::TypeId> {
		let trait_ty = Self::low(ctx, sum, inner)?;
		let hir::TypeKind::ItemTrait { .. } = ctx.get(trait_ty).kind else {
			ret_err!(
				sum,
				Message::error(
					DYN_REQUIRES_TRAIT.args(&[&ctx.type_name(sum, trait_ty)]),
					Label::new_pos(pos)
				)
			);
		};

		// Every method takes `&self` or `&uniq self`, and names `Self` nowhere else.
		let methods = Bounds::dyn_methods(ctx, trait_ty);
		for method in &methods {
			let hir::TypeKind::Fun {
				self_kind,
				args,
				ret,
				..
			} = ctx.get(method.fun).kind
			else {
				continue;
			};
			let by_ref =
				self_kind.is_some_and(|st| matches!(ctx.get(st).kind, hir::TypeKind::Ref { .. }));
			let names_self = ctx
				.extra_get(args)
				.filter_map(|id| match *ctx.get(id) {
					hir::Thing::NamedType(_, ty) => Some(ty),
					_ => None,
				})
				.chain([ret])
				.any(|ty| Bounds::names_self(ctx, ty));
			if !by_ref || names_self {
				ret_err!(
					sum,
					Message::error(
						TRAIT_NOT_DYN_COMPATIBLE
							.args(&[&ctx.type_name(sum, trait_ty), ctx.sin.str(method.name)]),
						Label::new_pos(pos)
					)
				);
			}
		}

		// `dyn Next(&self) -> i32` fixes the associated type `next` returns.
		let mut types = vec![];
		if let ast::TypeKind::Sam { ret: Some(ret), .. } = ctx.src.get(inner).kind {
			let ret = Self::low(ctx, sum, ret)?;
			let names = Bounds::assoc_names(ctx, trait_ty);
			for (idx, ty) in Bounds::returned_assocs(ctx, trait_ty, ret) {
				types.push((names[idx as usize], ty));
			}
		}
		let traits = methods
			.iter()
			.map(|m| m.trait_ty)
			.chain([trait_ty])
			.unique();
		for of in traits {
			let open = Bounds::assoc_names(ctx, of)
				.into_iter()
				.find(|name| of != trait_ty || !types.iter().any(|(n, _)| n == name));
			if let Some(open) = open {
				ret_err!(
					sum,
					Message::error(
						DYN_X_LEAVES_X_OPEN.args(&[&ctx.type_name(sum, trait_ty), ctx.sin.str(open)]),
						Label::new_pos(pos)
					)
				);
			}
		}
		let types = types
			.into_iter()
			.map(|(name, ty)| hir::Thing::NamedType(name, ty).push(ctx.cre))
			.collect_vec();
		let types = ctx.cre.extra(&types);
		Success(Self::dyn_trait(ctx, trait_ty, types))
	}

	pub fn dyn_trait(ctx: &mut Ctx, trait_ty: hir::TypeId, types: hir::ThingRng) -> hir::TypeId {
		if types.count() == 0 {
			return ctx.tin.ty_dyn_trait(ctx.cre, trait_ty);
		}
		hir::Type {
			kind: hir::TypeKind::DynTrait(trait_ty, types),
			layout: hir::Layout::STATIC,
			attr: TypeAttr::empty(),
		}
		.push(ctx.cre)
	}

	/// Resolves partial borrow field list (`{data, uniq stat}`) against struct type `struct_ty`.
	pub fn resolve_view_mask(
		ctx: &Ctx,
		sum: &mut Summary,
		struct_ty: hir::TypeId,
		view_rng: ast::ThingRng,
		span: Span,
	) -> Status<hir::ViewMask> {
		let resolved_ty = ctx.resolve_infer(struct_ty);
		let owner = ctx.get_krate(resolved_ty.cid());
		let fields = match owner.get(resolved_ty).kind {
			hir::TypeKind::Struct(f) | hir::TypeKind::ItemStruct { fields: f, .. } => f,
			_ => {
				ret_err!(
					sum,
					Message::error(PARTIAL_BORROW_REQUIRES_STRUCT, Label::new_pos(span))
				);
			}
		};

		let mut mask = hir::ViewMask::NONE;
		for tid in ctx.src.extra_get(view_rng) {
			let ast::ThingKind::ViewField(ident, fm) = ctx.src.get(tid).kind else {
				continue;
			};
			let mut found_idx = None;
			for (idx, fid) in owner.extra_get(fields).enumerate() {
				if let hir::Thing::NamedType(name, _) = *owner.get(fid)
					&& name == ident.sid()
				{
					found_idx = Some(idx as u32);
					break;
				}
			}
			let Some(idx) = found_idx else {
				ret_err!(
					sum,
					Message::error(
						HAS_NO_FIELD_NAMED_X.args(&[ident.str(ctx.far)]),
						Label::new_pos(ident)
					)
				);
			};
			ctx.note_member(ident, resolved_ty, ident.sid());
			if idx >= 64 {
				ret_err!(
					sum,
					Message::error(
						PARTIAL_BORROW_TOO_MANY_FIELDS.args(&[ident.str(ctx.far)]),
						Label::new_pos(ident)
					)
				);
			}
			let bit = 1u64 << idx;
			if (mask.all() & bit) != 0 {
				ret_err!(
					sum,
					Message::error(
						PARTIAL_BORROW_DUPLICATE_FIELD.args(&[ident.str(ctx.far)]),
						Label::new_pos(ident)
					)
				);
			}
			if fm {
				mask.uniq |= bit;
			} else {
				mask.read |= bit;
			}
		}
		Success(mask)
	}

	// Ref & Ptr
	#[allow(clippy::too_many_arguments)]
	fn low_ref(
		ctx: &mut Ctx,
		sum: &mut Summary,
		it: &ast::Type,
		kind: ast::TypeId,
		ism: bool,
		poly_mut: bool,
		addrspace: Option<(ast::ExprId, Span)>,
		lifetime: ast::Lifetime,
		view: Option<ast::ThingRng>,
	) -> Status<hir::TypeId> {
		if ctx.dialect.contains(DialectOption::DENY_POINTERS) {
			ret_err!(
				sum,
				Message::error(POINTERS_NOT_ALLOWED_IN_DIALECT, Label::new_pos(it.pos))
			);
		}

		let hir_lt = Self::low_lifetime(ctx, sum, lifetime)?;
		let kind = Self::low(ctx, sum, kind)?;
		let view_mask = if let Some(vrng) = view {
			Self::resolve_view_mask(ctx, sum, kind, vrng, it.pos)?
		} else {
			hir::ViewMask::NONE
		};
		let eff_ism = if view_mask.is_partial() {
			view_mask.uniq != 0
		} else {
			ism
		};

		let mut addr = addrspace
			.map(|(id, _)| Self::low_addrspace(ctx, sum, id))
			.transpose()?;

		if ctx
			.dialect
			.contains(DialectOption::SPECIFIED_ADDRESS_SPACES)
			&& addr.is_none()
		{
			addr = if ctx.cmap.resource_param {
				// Textures are descriptors; a read-only struct is a uniform buffer; anything else a
				// storage buffer
				let elem = match ctx.get(kind).kind {
					hir::TypeKind::Slice(elem) | hir::TypeKind::Array(elem, _) => elem,
					_ => kind,
				};
				let texture = ctx.lang_type_of(elem).is_some_and(|key| key.is_resource());
				let uniform = !ism && !matches!(ctx.get(kind).kind, hir::TypeKind::Slice(..));
				let space = if texture {
					qwc_target::GpuAddrSpace::UniformConstant
				} else if uniform {
					qwc_target::GpuAddrSpace::Uniform
				} else {
					qwc_target::GpuAddrSpace::StorageBuffer
				};
				Some(HiddenSpace::const_space(ctx, space))
			} else {
				HiddenSpace::hole(ctx, sum, it.pos)?
			};
		}
		HiddenSpace::note(ctx, addr);
		if !ctx
			.dialect
			.contains(DialectOption::SPECIFIED_ADDRESS_SPACES)
			&& let Some((addrspace, addr_pos)) = addrspace
		{
			addr = None;
			send_err!(
				sum,
				Message::warn(
					THERE_ARE_NO_ADDRESS_SPACES_IN_THIS_DIALECT,
					Label::new(ctx.src.get(addrspace).pos, THIS_WILL_BE_IGNORED)
				) + Suggestion::new(
					YOU_CAN_DELETE_THIS_DIRECTLY,
					Applicability::MaybeIncorrect,
					"".to_string(),
					Label::new_pos(addr_pos)
				)
			)
		}

		Success(
			ctx
				.tin
				.ty_ref_full(ctx.cre, kind, eff_ism, poly_mut, addr, hir_lt, view_mask),
		)
	}

	fn low_lifetime(ctx: &Ctx, sum: &mut Summary, lt: ast::Lifetime) -> Status<hir::Lifetime> {
		match lt {
			ast::Lifetime::Elided | ast::Lifetime::Anon(_) => Status::Success(hir::Lifetime::Elided),
			ast::Lifetime::Named(id) => {
				if ctx.sin.str(id.sid()) == "static" {
					Status::Success(hir::Lifetime::Static)
				} else {
					Status::Success(hir::Lifetime::Region(id.sid()))
				}
			}
			ast::Lifetime::Param(id) => {
				let Some(params) = ctx.cmap.fn_ret_params.last() else {
					ret_err!(
						sum,
						Message::error(
							UNKNOWN_LIFETIME_PARAM.args(&[id.str(ctx.far)]),
							Label::new_pos(id)
						)
					);
				};
				let Some((idx, &(_, pty, place))) = params
					.iter()
					.enumerate()
					.find(|(_, (p, ..))| *p == id.sid())
				else {
					ret_err!(
						sum,
						Message::error(
							UNKNOWN_LIFETIME_PARAM.args(&[id.str(ctx.far)]),
							Label::new_pos(id)
						)
					);
				};
				if let Some(place) = place {
					ctx.note_place(id, place);
				}
				if !Self::type_has_ref(ctx, pty) {
					ret_err!(
						sum,
						Message::error(
							LIFETIME_PARAM_NOT_A_REF.args(&[id.str(ctx.far)]),
							Label::new_pos(id)
						)
					);
				}
				Status::Success(hir::Lifetime::ParamSet(1u64 << (idx as u32)))
			}
			ast::Lifetime::Params(rng, span) => {
				let Some(params) = ctx.cmap.fn_ret_params.last() else {
					ret_err!(
						sum,
						Message::error(
							UNKNOWN_LIFETIME_PARAM.args(&["(...)"]),
							Label::new_pos(span)
						)
					);
				};
				let mut mask = 0u64;
				for tid in ctx.src.extra_get(rng) {
					if let ast::ThingKind::Name(id) = ctx.src.get(tid).kind {
						let Some((idx, &(_, pty, place))) = params
							.iter()
							.enumerate()
							.find(|(_, (p, ..))| *p == id.sid())
						else {
							ret_err!(
								sum,
								Message::error(
									UNKNOWN_LIFETIME_PARAM.args(&[id.str(ctx.far)]),
									Label::new_pos(id)
								)
							);
						};
						if let Some(place) = place {
							ctx.note_place(id, place);
						}
						if !Self::type_has_ref(ctx, pty) {
							ret_err!(
								sum,
								Message::error(
									LIFETIME_PARAM_NOT_A_REF.args(&[id.str(ctx.far)]),
									Label::new_pos(id)
								)
							);
						}
						mask |= 1u64 << (idx as u32);
					}
				}
				Status::Success(hir::Lifetime::ParamSet(mask))
			}
		}
	}

	fn type_has_ref(ctx: &Ctx, ty: hir::TypeId) -> bool {
		let mut visiting = rustc_hash::FxHashSet::default();
		Self::type_has_ref_inner(ctx, ty, &mut visiting)
	}

	fn type_has_ref_inner(
		ctx: &Ctx,
		ty: hir::TypeId,
		visiting: &mut rustc_hash::FxHashSet<hir::TypeId>,
	) -> bool {
		if !visiting.insert(ty) {
			return false;
		}
		let owner = if ty.cid() == ctx.cre.cid() {
			&*ctx.cre
		} else {
			ctx.ideps.get(ty.cid())
		};
		match owner.get(ty).kind {
			hir::TypeKind::Ref { .. } | hir::TypeKind::GenericType { .. } => true,
			hir::TypeKind::Array(e, _) | hir::TypeKind::Range(e) | hir::TypeKind::Slice(e) => {
				Self::type_has_ref_inner(ctx, e, visiting)
			}
			hir::TypeKind::Tuple(elems) | hir::TypeKind::ItemTuple { fields: elems, .. } => owner
				.extra_get(elems)
				.any(|e| Self::type_has_ref_inner(ctx, e, visiting)),
			hir::TypeKind::Struct(fields) | hir::TypeKind::ItemStruct { fields, .. } => {
				owner.extra_get(fields).any(|fid| {
					if let hir::Thing::NamedType(_, fty) = *ctx.get(fid) {
						Self::type_has_ref_inner(ctx, fty, visiting)
					} else {
						false
					}
				})
			}
			hir::TypeKind::ItemVariant { cases, .. } => owner.extra_get(cases).any(|cid| {
				if let hir::Thing::NamedType(_, cty) = *ctx.get(cid) {
					Self::type_has_ref_inner(ctx, cty, visiting)
				} else {
					false
				}
			}),
			_ => false,
		}
	}

	fn low_ptr(
		ctx: &mut Ctx,
		sum: &mut Summary,
		it: &ast::Type,
		kind: ast::TypeId,
		ism: bool,
		addrspace: Option<(ast::ExprId, Span)>,
	) -> Status<hir::TypeId> {
		if ctx.dialect.contains(DialectOption::DENY_POINTERS) {
			ret_err!(
				sum,
				Message::error(POINTERS_NOT_ALLOWED_IN_DIALECT, Label::new_pos(it.pos))
			);
		}

		let kind = Self::low(ctx, sum, kind)?;

		let mut addr = addrspace
			.map(|(id, _)| Self::low_addrspace(ctx, sum, id))
			.transpose()?;

		if ctx
			.dialect
			.contains(DialectOption::SPECIFIED_ADDRESS_SPACES)
			&& addr.is_none()
		{
			addr = HiddenSpace::hole(ctx, sum, it.pos)?;
		}
		HiddenSpace::note(ctx, addr);
		if !ctx
			.dialect
			.contains(DialectOption::SPECIFIED_ADDRESS_SPACES)
			&& let Some((addrspace, addr_pos)) = addrspace
		{
			addr = None;
			send_err!(
				sum,
				Message::warn(
					THERE_ARE_NO_ADDRESS_SPACES_IN_THIS_DIALECT,
					Label::new(ctx.src.get(addrspace).pos, THIS_WILL_BE_IGNORED)
				) + Suggestion::new(
					YOU_CAN_DELETE_THIS_DIRECTLY,
					Applicability::MaybeIncorrect,
					"".to_string(),
					Label::new_pos(addr_pos)
				)
			)
		}

		Success(ctx.tin.ty_ptr(ctx.cre, kind, ism, addr))
	}


	/// True if `ty` is a valid SIMD scalar element (`i8`..`i64`, `u8`..`u64`, `isize`, `usize`, `f16`/`f32`/`f64`, `bool`).
	pub fn is_simd_scalar(ctx: &Ctx, ty: hir::TypeId) -> bool {
		matches!(
			ctx.get(ctx.resolve_infer(ty)).kind,
			hir::TypeKind::Int(8 | 16 | 32 | 64, _)
				| hir::TypeKind::ArchInt(_)
				| hir::TypeKind::Float(16 | 32 | 64)
				| hir::TypeKind::Bool
				| hir::TypeKind::GenericType { .. }
		)
	}

	/// True if `ty` is or contains a target-dependent scalable vector `[T *]` or `Mask<[T *]>`.
	pub fn contains_vscale(ctx: &Ctx, ty: hir::TypeId) -> bool {
		let resolved = ctx.resolve_infer(ty);
		if ctx.lang_type_of(resolved) == Some(hir::LangKey::TypeSimdMask) {
			return ctx
				.spec_of_type(resolved)
				.and_then(|s| s.args.first().copied())
				.is_some_and(|a| Self::contains_vscale(ctx, hir::TypeId::from_any(a)));
		}
		match ctx.get(resolved).kind {
			hir::TypeKind::VScale(_) => true,
			hir::TypeKind::Array(e, _) | hir::TypeKind::Vector(e, _) | hir::TypeKind::Range(e) => {
				Self::contains_vscale(ctx, e)
			}
			hir::TypeKind::Tuple(rng) | hir::TypeKind::ItemTuple { fields: rng, .. } => ctx
				.get_krate(ty.cid())
				.extra_get(rng)
				.any(|t| Self::contains_vscale(ctx, t)),
			hir::TypeKind::Struct(rng) | hir::TypeKind::ItemStruct { fields: rng, .. } => {
				let k = ctx.get_krate(ty.cid());
				k.extra_get(rng).any(|tid| match *k.get(tid) {
					hir::Thing::NamedType(_, fty) => Self::contains_vscale(ctx, fty),
					_ => false,
				})
			}
			_ => false,
		}
	}

	/// A constant count and its value, or `None` if it depends on a value parameter.
	pub(crate) fn low_count(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: ast::ExprId,
	) -> Status<(hir::ExprId, Option<u64>)> {
		let pos = ctx.src.get(id).pos;
		let fctx = FunCtx::new_const(pos);
		let count = ExprLow::low(ctx, &fctx, sum, id)?;
		let ety = ctx.get(count).ety;
		if let hir::TypeKind::InferInt(_) = ctx.get(ety).kind {
			TypeMatch::matches(ctx, sum, ctx.prims.ty_usize, ety, pos, None)?;
		}

		let mut stack = vec![count];
		while let Some(id) = stack.pop() {
			let kind = ctx.get(id).kind;
			if matches!(
				kind,
				hir::ExprKind::GenericExpr { .. } | hir::ExprKind::SizeOf(_) | hir::ExprKind::AlignOf(_)
			) {
				return Success((count, None));
			}
			kind.for_each_child(ctx.get_krate(id.cid()), |child| stack.push(child));
		}

		match crate::specialize::const_count(ctx, count) {
			Some(val) => Success((count, Some(val))),
			None => ret_err!(
				sum,
				Message::error(FIXED_VALUE_CANNOT_BE_EVALUATED, Label::new_pos(pos))
			),
		}
	}

	/// The lane count of a fixed vector: a constant of at least one, or a value parameter.
	pub(crate) fn low_lanes(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: ast::ExprId,
	) -> Status<hir::ExprId> {
		let (lanes, count) = Self::low_count(ctx, sum, id)?;
		if count == Some(0) {
			ret_err!(
				sum,
				Message::error(
					INVALID_VALUE.args(&["a vector of 0 lanes"]),
					Label::new_pos(ctx.src.get(id).pos)
				)
			);
		}
		Success(lanes)
	}

	// Vector
	fn low_vector(
		ctx: &mut Ctx,
		sum: &mut Summary,
		kind: ast::TypeId,
		ext: ast::ExprId,
	) -> Status<hir::TypeId> {
		let elem_ty = TypeLow::low(ctx, sum, kind)?;

		// Check
		let lay = ctx.get(elem_ty).layout;
		let pos = ctx.src.get(kind).pos;

		if lay.is_dynamic() {
			ret_err!(
				sum,
				Message::error(
					DST_TYPES_CANNOT_EXIST_IN_X.args(&["vector"]),
					Label::new_pos(pos)
				)
			);
		}
		if !Self::is_simd_scalar(ctx, elem_ty) {
			ret_err!(
				sum,
				Message::error(
					SIMD_REQUIRES_SCALAR_ELEMENT.args(&[&ctx.type_name(sum, elem_ty)]),
					Label::new_pos(pos)
				)
			);
		}

		let len_expr = Self::low_lanes(ctx, sum, ext)?;


		// Post
		hir::Type {
			kind: hir::TypeKind::Vector(elem_ty, len_expr),
			layout: hir::Layout::STATIC,
			attr: TypeAttr::empty(),
		}
		.push_ok(ctx.cre)
	}

	fn low_vscale(ctx: &mut Ctx, sum: &mut Summary, kind: ast::TypeId) -> Status<hir::TypeId> {
		let hir_kind = TypeLow::low(ctx, sum, kind)?;

		// Check
		let lay = ctx.get(hir_kind).layout;
		let pos = ctx.src.get(kind).pos;

		if lay.is_dynamic() {
			ret_err!(
				sum,
				Message::error(
					DST_TYPES_CANNOT_EXIST_IN_X.args(&["vscale"]),
					Label::new_pos(pos)
				)
			);
		}
		if !Self::is_simd_scalar(ctx, hir_kind) {
			ret_err!(
				sum,
				Message::error(
					SIMD_REQUIRES_SCALAR_ELEMENT.args(&[&ctx.type_name(sum, hir_kind)]),
					Label::new_pos(pos)
				)
			);
		}


		// Post
		Status::Success(ctx.tin.ty_vscale(ctx.cre, hir_kind))
	}


	// Sequentiel
	/// Lowers the address space of a reference or pointer type (`&:N T`, `^:N T`). It is a `u16`
	fn low_addrspace(ctx: &mut Ctx, sum: &mut Summary, id: ast::ExprId) -> Status<hir::ExprId> {
		let pos = ctx.src.get(id).pos;
		let fctx = FunCtx::new_const(pos);

		let addr = ExprLow::low(ctx, &fctx, sum, id)?;
		let addr_ty = ctx.cre.get(addr).ety;
		TypeMatch::matches(ctx, sum, ctx.prims.ty_u16, addr_ty, pos, None)?;

		Success(addr)
	}

	fn low_array(
		ctx: &mut Ctx,
		sum: &mut Summary,
		kind: ast::TypeId,
		ext: ast::ExprId,
	) -> Status<hir::TypeId> {
		let elem_ty = TypeLow::low(ctx, sum, kind)?;

		// Check
		let lay = ctx.get(elem_ty).layout;
		let pos = ctx.src.get(kind).pos;

		if lay.is_dynamic() {
			ret_err!(
				sum,
				Message::error(
					DST_TYPES_CANNOT_EXIST_IN_X.args(&["array"]),
					Label::new_pos(pos)
				)
			);
		}
		if Self::contains_vscale(ctx, elem_ty) {
			ret_err!(
				sum,
				Message::error(
					VSCALE_CANNOT_EXIST_IN_X.args(&["an array"]),
					Label::new_pos(pos)
				)
			);
		}

		let (len_expr, _) = Self::low_count(ctx, sum, ext)?;


		// Post
		hir::Type {
			kind: hir::TypeKind::Array(elem_ty, len_expr),
			layout: hir::Layout::STATIC,
			attr: TypeAttr::empty(),
		}
		.push_ok(ctx.cre)
	}

	fn low_slice(ctx: &mut Ctx, sum: &mut Summary, kind: ast::TypeId) -> Status<hir::TypeId> {
		let hir_kind = TypeLow::low(ctx, sum, kind)?;

		// Check
		let lay = ctx.get(hir_kind).layout;
		let pos = ctx.src.get(kind).pos;

		if lay.is_dynamic() {
			ret_err!(
				sum,
				Message::error(
					DST_TYPES_CANNOT_EXIST_IN_X.args(&["slice"]),
					Label::new_pos(pos)
				)
			);
		}


		// Post
		Status::Success(ctx.tin.ty_slice(ctx.cre, hir_kind))
	}


	// Basic
	fn low_range(ctx: &mut Ctx, sum: &mut Summary, kind: ast::TypeId) -> Status<hir::TypeId> {
		let hir_kind = TypeLow::low(ctx, sum, kind)?;

		// Check
		let lay = ctx.get(hir_kind).layout;
		let pos = ctx.src.get(kind).pos;

		if lay.is_dynamic() {
			ret_err!(
				sum,
				Message::error(
					DST_TYPES_CANNOT_EXIST_IN_X.args(&["range"]),
					Label::new_pos(pos)
				)
			);
		}


		// Post
		Status::Success(ctx.tin.ty_range(ctx.cre, hir_kind))
	}
}


pub struct TypeMatch;

impl TypeMatch {
	pub(crate) fn same_instance(ctx: &Ctx, ty1: hir::TypeId, ty2: hir::TypeId) -> bool {
		Self::same_instance_with(ctx, ty1, ty2, None)
	}

	/// As `same_instance`, reading the associated types of a trait impl as `assoc_types`.
	fn same_instance_with(
		ctx: &Ctx,
		ty1: hir::TypeId,
		ty2: hir::TypeId,
		assoc_types: Option<&FxHashMap<u32, hir::TypeId>>,
	) -> bool {
		// Each crate has its own `u12`
		if matches!(ctx.get(ty1).kind, hir::TypeKind::Int(..)) {
			return ctx.get(ty1).kind == ctx.get(ty2).kind;
		}
		let (Some(s1), Some(s2)) = (ctx.spec_of_type(ty1), ctx.spec_of_type(ty2)) else {
			return false;
		};

		s1.generic == s2.generic
			&& s1.origin == s2.origin
			&& s1.args.len() == s2.args.len()
			&& s1
				.args
				.iter()
				.zip(&s2.args)
				.all(|(&a1, &a2)| match (a1.kind(), a2.kind()) {
					(hir::id::NodeKind::Type, hir::id::NodeKind::Type) => {
						let mut scratch = Summary::new();
						let (t1, t2) = (hir::TypeId::from_any(a1), hir::TypeId::from_any(a2));
						matches!(
							Self::matches(ctx, &mut scratch, t1, t2, Span::BUILTIN, assoc_types),
							Status::Success(())
						)
					}
					(hir::id::NodeKind::Expr, hir::id::NodeKind::Expr) => {
						let (e1, e2) = (hir::ExprId::from_any(a1), hir::ExprId::from_any(a2));
						e1 == e2
							|| matches!(
								(crate::specialize::const_arg(ctx, e1), crate::specialize::const_arg(ctx, e2)),
								(Some(c1), Some(c2)) if c1 == c2
							)
					}
					_ => false,
				})
	}

	pub fn matches(
		ctx: &Ctx,
		sum: &mut Summary,
		ty1: hir::TypeId,
		ty2: hir::TypeId,
		pos: Span,
		assoc_types: Option<&FxHashMap<u32, hir::TypeId>>,
	) -> Status<()> {
		let ty1 = ctx.resolve_infer(ty1);
		let ty2 = ctx.resolve_infer(ty2);

		if ty1 == ty2 || Self::same_instance_with(ctx, ty1, ty2, assoc_types) {
			return Status::Success(());
		}

		let ty1_ty = ctx.get(ty1).kind;
		let ty2_ty = ctx.get(ty2).kind;

		let self_ty = ctx.cmap.self_ty.last().copied();

		if ty1_ty == hir::TypeKind::GenericSelfType && ty2_ty == ty1_ty {
			return Status::Success(());
		}

		if let Some(self_ty) = self_ty
			&& ty1_ty == hir::TypeKind::GenericSelfType
		{
			if self_ty == ty2 {
				return Status::Success(());
			} else {
				ret_err!(
					sum,
					Message::error(
						MISMATCHED_TYPES.args(&[&ctx.type_name(sum, ty1), &ctx.type_name(sum, ty2)]),
						Label::new_pos(pos)
					)
				);
			}
		}

		if let Some(assoc_types) = assoc_types {
			if let hir::TypeKind::AssociatedType { idx, trait_ty } = ty1_ty
				&& Bounds::is_own_assoc(ctx, trait_ty)
				&& let Some(&expected) = assoc_types.get(&idx)
			{
				if expected == ty2 {
					return Status::Success(());
				} else {
					return Self::matches(ctx, sum, expected, ty2, pos, Some(assoc_types));
				}
			}
			if let hir::TypeKind::AssociatedType { idx, trait_ty } = ty2_ty
				&& Bounds::is_own_assoc(ctx, trait_ty)
				&& let Some(&expected) = assoc_types.get(&idx)
			{
				if ty1 == expected {
					return Status::Success(());
				} else {
					return Self::matches(ctx, sum, ty1, expected, pos, Some(assoc_types));
				}
			}
		}

		match (ty1_ty, ty2_ty) {
			(hir::TypeKind::Error, _) | (_, hir::TypeKind::Error) => Status::Success(()),
			(_, hir::TypeKind::Never) => Status::Success(()),

			(hir::TypeKind::InferInt(v1), hir::TypeKind::InferInt(v2)) => {
				let res = ctx.cmap.lit_infer.borrow_mut().unify_vars(v1, v2);
				match res {
					Ok(()) => Status::Success(()),
					Err((t1, t2)) => Self::matches(ctx, sum, t1, t2, pos, assoc_types),
				}
			}
			(hir::TypeKind::InferInt(v), hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(..)) => {
				let res = ctx.cmap.lit_infer.borrow_mut().unify_concrete(v, ty2);
				match res {
					Ok(()) => Status::Success(()),
					Err(existing) => Self::matches(ctx, sum, existing, ty2, pos, assoc_types),
				}
			}
			(hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(..), hir::TypeKind::InferInt(v)) => {
				let res = ctx.cmap.lit_infer.borrow_mut().unify_concrete(v, ty1);
				match res {
					Ok(()) => Status::Success(()),
					Err(existing) => Self::matches(ctx, sum, ty1, existing, pos, assoc_types),
				}
			}
			(hir::TypeKind::InferFloat(v1), hir::TypeKind::InferFloat(v2)) => {
				let res = ctx.cmap.lit_infer.borrow_mut().unify_vars(v1, v2);
				match res {
					Ok(()) => Status::Success(()),
					Err((t1, t2)) => Self::matches(ctx, sum, t1, t2, pos, assoc_types),
				}
			}
			(hir::TypeKind::InferFloat(v), hir::TypeKind::Float(..)) => {
				let res = ctx.cmap.lit_infer.borrow_mut().unify_concrete(v, ty2);
				match res {
					Ok(()) => Status::Success(()),
					Err(existing) => Self::matches(ctx, sum, existing, ty2, pos, assoc_types),
				}
			}
			(hir::TypeKind::Float(..), hir::TypeKind::InferFloat(v)) => {
				let res = ctx.cmap.lit_infer.borrow_mut().unify_concrete(v, ty1);
				match res {
					Ok(()) => Status::Success(()),
					Err(existing) => Self::matches(ctx, sum, ty1, existing, pos, assoc_types),
				}
			}

			(hir::TypeKind::GenericType { .. }, hir::TypeKind::GenericType { .. })
				if ty1_ty == ty2_ty =>
			{
				Status::Success(())
			}

			// An associated type of a parameter.
			(
				hir::TypeKind::AssociatedType {
					trait_ty: t1,
					idx: i1,
				},
				hir::TypeKind::AssociatedType {
					trait_ty: t2,
					idx: i2,
				},
			) if i1 == i2
				&& let (
					hir::TypeKind::TraitFrom {
						hidden: h1,
						trait_ty: t1,
					},
					hir::TypeKind::TraitFrom {
						hidden: h2,
						trait_ty: t2,
					},
				) = (ctx.get(t1).kind, ctx.get(t2).kind)
				&& crate::Bounds::same(ctx, h1, h2)
				&& crate::Bounds::same(ctx, t1, t2) =>
			{
				Status::Success(())
			}

			(hir::TypeKind::DynTrait(t1, types1), hir::TypeKind::DynTrait(t2, types2))
				if Bounds::same_types(ctx, types1, types2) =>
			{
				Self::matches(ctx, sum, t1, t2, pos, assoc_types)
			}

			(
				hir::TypeKind::Ref {
					kind: t1,
					ism: t1_ism,
					poly_mut: t1_poly,
					addrspace: as1,
					view: v1,
					..
				},
				hir::TypeKind::Ref {
					kind: t2,
					ism: t2_ism,
					poly_mut: t2_poly,
					addrspace: as2,
					view: v2,
					..
				},
			) if if v1.is_partial() || v2.is_partial() {
				hir::ViewMask::can_coerce(t2_ism, v2, t1_ism, v1)
			} else if t1_poly {
				t2_poly || t2_ism
			} else if !t1_ism {
				!t2_ism
			} else {
				t2_ism && !t2_poly
			} =>
			{
				if HiddenSpace::same(ctx, sum, as1, as2)? {
					Self::matches(ctx, sum, t1, t2, pos, assoc_types)
				} else {
					ret_err!(
						sum,
						Message::error(
							MISMATCHED_TYPES.args(&[&ctx.type_name(sum, ty1), &ctx.type_name(sum, ty2)]),
							Label::new_pos(pos)
						)
					);
				}
			}

			(
				hir::TypeKind::Ptr {
					kind: t1,
					ism: t1_ism,
					addrspace: as1,
				},
				hir::TypeKind::Ptr {
					kind: t2,
					ism: t2_ism,
					addrspace: as2,
				},
			) if t1_ism == t2_ism => {
				if HiddenSpace::same(ctx, sum, as1, as2)? {
					Self::matches(ctx, sum, t1, t2, pos, assoc_types)
				} else {
					ret_err!(
						sum,
						Message::error(
							MISMATCHED_TYPES.args(&[&ctx.type_name(sum, ty1), &ctx.type_name(sum, ty2)]),
							Label::new_pos(pos)
						)
					);
				}
			}

			(hir::TypeKind::Slice(t1), hir::TypeKind::Slice(t2)) => {
				Self::matches(ctx, sum, t1, t2, pos, assoc_types)
			}

			(hir::TypeKind::Array(t1, l1), hir::TypeKind::Array(t2, l2)) => {
				if Self::same_len(ctx, sum, l1, l2)? {
					Self::matches(ctx, sum, t1, t2, pos, assoc_types)?;
					ctx.cmap.lit_infer.borrow_mut().unify_seqs(ty1, ty2);
					Status::Success(())
				} else {
					ret_err!(
						sum,
						Message::error(
							MISMATCHED_TYPES.args(&[&ctx.type_name(sum, ty1), &ctx.type_name(sum, ty2)]),
							Label::new_pos(pos)
						)
					);
				}
			}

			(hir::TypeKind::Vector(t1, l1), hir::TypeKind::Vector(t2, l2)) => {
				if Self::same_len(ctx, sum, l1, l2)? {
					Self::matches(ctx, sum, t1, t2, pos, assoc_types)
				} else {
					ret_err!(
						sum,
						Message::error(
							MISMATCHED_TYPES.args(&[&ctx.type_name(sum, ty1), &ctx.type_name(sum, ty2)]),
							Label::new_pos(pos)
						)
					);
				}
			}

			// A `[..]` literal is a vector where one is expected.
			(hir::TypeKind::Vector(t1, l1), hir::TypeKind::Array(t2, l2))
			| (hir::TypeKind::Array(t1, l1), hir::TypeKind::Vector(t2, l2))
				if {
					let table = ctx.cmap.lit_infer.borrow();
					table.is_open_seq(ty1) || table.is_open_seq(ty2)
				} && Self::same_len(ctx, sum, l1, l2)? =>
			{
				Self::matches(ctx, sum, t1, t2, pos, assoc_types)?;
				let (seq, vec) = match ty1_ty {
					hir::TypeKind::Array(..) => (ty1, ty2),
					_ => (ty2, ty1),
				};
				ctx.cmap.lit_infer.borrow_mut().bind_seq(seq, vec);
				Status::Success(())
			}

			(hir::TypeKind::VScale(t1), hir::TypeKind::VScale(t2)) => {
				Self::matches(ctx, sum, t1, t2, pos, assoc_types)
			}

			(hir::TypeKind::Tuple(r1), hir::TypeKind::Tuple(r2)) => {
				let v1: Vec<hir::TypeId> = ctx.extra_get(r1).collect();
				let v2: Vec<hir::TypeId> = ctx.extra_get(r2).collect();
				if v1.len() != v2.len() {
					ret_err!(
						sum,
						Message::error(
							MISMATCHED_TYPES.args(&[&ctx.type_name(sum, ty1), &ctx.type_name(sum, ty2)]),
							Label::new_pos(pos)
						)
					);
				}
				for (t1, t2) in v1.into_iter().zip(v2) {
					Self::matches(ctx, sum, t1, t2, pos, assoc_types)?;
				}
				Status::Success(())
			}

			(hir::TypeKind::Fun { .. }, hir::TypeKind::Fun { .. }) if Self::same_sign(ctx, ty1, ty2) => {
				Status::Success(())
			}

			_ => {
				let hint = TypeHint::mismatch(ctx, sum, ty1, ty2);
				ret_err!(
					sum,
					Message::error(
						MISMATCHED_TYPES.args(&[&ctx.type_name(sum, ty1), &ctx.type_name(sum, ty2)]),
						Label::new_pos(pos)
					) + hint
				)
			}
		}
	}

	/// Whether a function of the type `is` can be called as one of the type `want`. A method is a
	/// function whose first parameter is `self`.
	fn same_sign(ctx: &Ctx, want: hir::TypeId, is: hir::TypeId) -> bool {
		let (Some((params1, ret1)), Some((params2, ret2))) = (ctx.sign_of(want), ctx.sign_of(is))
		else {
			return false;
		};
		let lifetime = |ty: hir::TypeId| match ctx.get(ty).kind {
			hir::TypeKind::Ref { lifetime, .. } => lifetime,
			_ => hir::Lifetime::Elided,
		};
		let param = |(&want, &is): (&hir::TypeId, &hir::TypeId)| {
			let any = !matches!(
				lifetime(is),
				hir::Lifetime::Static | hir::Lifetime::Region(_)
			);
			(any || lifetime(want) == lifetime(is)) && Bounds::same(ctx, want, is)
		};
		let ret = match (lifetime(ret1), lifetime(ret2)) {
			(want, is) if want == is => true,
			(hir::Lifetime::Elided, _) | (_, hir::Lifetime::Static) => true,
			(hir::Lifetime::ParamSet(want), hir::Lifetime::ParamSet(is)) => is & !want == 0,
			_ => false,
		};

		params1.len() == params2.len()
			&& params1.iter().zip(&params2).all(param)
			&& ret
			&& Bounds::same(ctx, ret1, ret2)
	}


	fn same_len(ctx: &Ctx, sum: &mut Summary, l1: hir::ExprId, l2: hir::ExprId) -> Status<bool> {
		if let (Some(l1), Some(l2)) = (crate::Count::of(ctx, l1), crate::Count::of(ctx, l2)) {
			return Status::Success(l1 == l2);
		}
		if [l1, l2]
			.iter()
			.any(|&len| crate::GenericImpl::generic_in_expr(ctx, len).is_some())
		{
			return Status::Success(false);
		}
		let mut len = |id: hir::ExprId| {
			Evaluator::new(ctx.cre, ctx.ideps)
				.eval(sum, id)?
				.get_u64(sum)
		};
		Status::Success(len(l1)? == len(l2)?)
	}

	pub fn match_fun(
		ctx: &Ctx,
		sum: &mut Summary,
		fun1: hir::TypeId,
		fun2: hir::TypeId,
		pos: Span,
		assoc_types: Option<&FxHashMap<u32, hir::TypeId>>,
	) -> Status<()> {
		let hir::TypeKind::Fun {
			self_kind: self_1,
			args: args_1,
			ret: ret_1,
			..
		} = ctx.get(fun1).kind
		else {
			unreachable!()
		};
		let hir::TypeKind::Fun {
			self_kind: self_2,
			args: args_2,
			ret: ret_2,
			..
		} = ctx.get(fun2).kind
		else {
			unreachable!()
		};

		// Self Match
		let mut read_only_poly_impl = false;
		match (self_1, self_2) {
			(None, None) => {}

			(None, Some(..)) => {
				ret_err!(
					sum,
					Message::error(INCOMPATIBLE_METHOD, Label::new(pos, UNEXPECTED_PARAMETER))
				)
			}

			(Some(..), None) => {
				ret_err!(
					sum,
					Message::error(
						INCOMPATIBLE_METHOD,
						Label::new(pos, ARGUMENT_X_IS_MISSING.args(&["self"]))
					)
				)
			}

			(Some(self_1), Some(self_2)) => {
				let self_1_ty = ctx.get(self_1).kind;
				let self_2_ty = ctx.get(self_2).kind;

				match (self_1_ty, self_2_ty) {
					(
						hir::TypeKind::Ref {
							kind: k1,
							ism: ism_1,
							poly_mut: poly_1,
							addrspace: as1,
							view: v1,
							..
						},
						hir::TypeKind::Ref {
							kind: k2,
							ism: ism_2,
							poly_mut: poly_2,
							addrspace: as2,
							view: v2,
							..
						},
					) if (ism_1 == ism_2 && poly_1 == poly_2 && v1 == v2)
						|| (poly_1 && !poly_2 && !ism_2 && v1 == v2) =>
					{
						if poly_1 && !poly_2 && !ism_2 {
							read_only_poly_impl = true;
						}
						if !HiddenSpace::same(ctx, sum, as1, as2)? {
							ret_err!(
								sum,
								Message::error(
									MISMATCHED_TYPES
										.args(&[&ctx.type_name(sum, self_1), &ctx.type_name(sum, self_2)]),
									Label::new_pos(pos)
								)
							);
						}

						if !matches!(ctx.get(k1).kind, hir::TypeKind::GenericSelfType)
							&& !matches!(ctx.get(k2).kind, hir::TypeKind::GenericSelfType)
						{
							TypeMatch::matches(ctx, sum, k1, k2, pos, assoc_types)?;
						}
					}

					_ => TypeMatch::matches(ctx, sum, self_1, self_2, pos, assoc_types)?,
				}
			}
		}


		// Args Match
		let krate_1 = ctx.get_krate(fun1.cid());
		let krate_2 = ctx.get_krate(fun2.cid());
		let args_1 = krate_1.extra_get(args_1).collect_vec();
		let args_2 = krate_2.extra_get(args_2).collect_vec();

		if args_1.len() != args_2.len() {
			ret_err!(
				sum,
				Message::error(
					FUNCTION_TAKES_X_ARGUMENTS_BUT_X_WERE_SUPPLIED
						.args(&[&args_1.len().to_string(), &args_2.len().to_string(),]),
					Label::new_pos(pos),
				)
			);
		}

		for (id_1, id_2) in izip!(args_1, args_2) {
			let hir::Thing::NamedType(_, id_1) = *krate_1.get(id_1) else {
				unreachable!()
			};
			let hir::Thing::NamedType(_, id_2) = *krate_2.get(id_2) else {
				unreachable!()
			};

			TypeMatch::matches(ctx, sum, id_1, id_2, pos, assoc_types)?;
		}


		// Ret Match
		if read_only_poly_impl
			&& let (
				hir::TypeKind::Ref {
					kind: rk1,
					poly_mut: true,
					addrspace: as1,
					..
				},
				hir::TypeKind::Ref {
					kind: rk2,
					ism: false,
					poly_mut: false,
					addrspace: as2,
					..
				},
			) = (ctx.get(ret_1).kind, ctx.get(ret_2).kind)
		{
			if !HiddenSpace::same(ctx, sum, as1, as2)? {
				ret_err!(
					sum,
					Message::error(
						MISMATCHED_TYPES.args(&[&ctx.type_name(sum, ret_1), &ctx.type_name(sum, ret_2)]),
						Label::new_pos(pos)
					)
				);
			}
			TypeMatch::matches(ctx, sum, rk1, rk2, pos, assoc_types)?;
		} else {
			TypeMatch::matches(ctx, sum, ret_1, ret_2, pos, assoc_types)?;
		}

		Status::Success(())
	}
}
