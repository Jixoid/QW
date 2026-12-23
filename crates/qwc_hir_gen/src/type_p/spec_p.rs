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
use qwc_hir::{self as hir, LangKey, PushOkApi};
use qwc_diagnostic::{Applicability, Label, Message, Status, Suggestion, Summary, msg::*, ret_err};
use qwc_resolve::{self as resolve, Resolver};

use crate::{Ctx, FunCtx, ItemLow, Specialization, TypeLow, expr_p::operator_p::instantiate_poly_mut};


pub fn low_specialize(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Type,
	base_id: ast::TypeId,
	args: ast::AnyRng,
) -> Status<hir::TypeId> {
	let base = TypeLow::low_allow_generic(ctx, sum, base_id)?;

	let (generic, kind) = match ctx.get(base).kind {
		hir::TypeKind::GenericRaw { generic, kind } => (generic, kind),
		_ => match TypeLow::own_block(ctx, base_id) {
			Some(block) => {
				let generic = ItemLow::generic_header(ctx, sum, block)?;
				ctx.cmap.generic_types.insert(base, generic);
				(generic, base)
			}
			None => ret_err!(
				sum,
				Message::error(
					TYPE_X_DOES_NOT_HAVE_A_GENERIC.args(&[&ctx.type_name(sum, base)]),
					Label::new_pos(it.pos)
				)
			),
		},
	};

	let received = ctx.src.extra_any_get(args).collect_vec();
	let fctx = FunCtx::new_const(it.pos);
	let args = Specialization::low_args(ctx, sum, &fctx, generic, &received, it.pos)?;
	if Specialization::is_identity(ctx, generic, &args) {
		return Status::Success(kind);
	}
	let spec = Specialization::spec_type(ctx, sum, generic, &args, kind);

	TypeLow::check_elements(ctx, sum, spec, &args, it.pos)?;
	Status::Success(spec)
}


/// Lower parenthesized SAM trait syntax: `Trait(receiver?, Arg1, ...) -> Ret?`.
pub fn low_sam(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Type,
	base: ast::TypeId,
	receiver: ast::SamReceiver,
	args: ast::TypeRng,
	ret: Option<ast::TypeId>,
) -> Status<hir::TypeId> {
	let base_ty = TypeLow::low_allow_generic(ctx, sum, base)?;

	let (generic_opt, trait_ty) = match ctx.get(base_ty).kind {
		hir::TypeKind::GenericRaw { generic, kind } => {
			if matches!(ctx.get(kind).kind, hir::TypeKind::ItemTrait { .. }) {
				(Some(generic), kind)
			} else {
				ret_err!(
					sum,
					Message::error(
						SAM_REQUIRES_TRAIT.args(&[&ctx.type_name(sum, base_ty)]),
						Label::new_pos(it.pos)
					)
				);
			}
		}
		hir::TypeKind::ItemTrait { .. } => (None, base_ty),
		_ => ret_err!(
			sum,
			Message::error(
				SAM_REQUIRES_TRAIT.args(&[&ctx.type_name(sum, base_ty)]),
				Label::new_pos(it.pos)
			)
		),
	};

	let hir::TypeKind::ItemTrait { methods, .. } = ctx.get(trait_ty).kind else {
		unreachable!()
	};

	if methods.count() != 1 {
		ret_err!(
			sum,
			Message::error(
				TRAIT_NOT_SAM.args(&[&ctx.type_name(sum, base_ty), &methods.count().to_string()]),
				Label::new_pos(it.pos)
			)
		);
	}

	let (method_name, method_fn_ty) = {
		let krate = ctx.get_krate(trait_ty.cid());
		let mid = krate.extra_get(methods).next().unwrap();
		match *krate.get(mid) {
			hir::Thing::NamedType(name, fn_ty) => (name, fn_ty),
			_ => unreachable!(),
		}
	};

	let hir::TypeKind::Fun {
		self_kind,
		args: method_args_rng,
		ret: method_ret_ty,
		..
	} = ctx.get(method_fn_ty).kind
	else {
		unreachable!()
	};

	let open = generic_opt.filter(|&generic| Specialization::has_receiver(ctx, generic));

	// The receiver repeats the one of the method, or chooses it when the trait leaves it open.
	if receiver == ast::SamReceiver::None {
		if let Some(self_kind) = self_kind {
			let want = match ctx.get(self_kind).kind {
				hir::TypeKind::Ref { poly_mut: true, .. } => "&?uniq self",
				hir::TypeKind::Ref { ism: true, .. } => "&uniq self",
				hir::TypeKind::Ref { .. } => "&self",
				_ => "self",
			};
			ret_err!(
				sum,
				Message::error(
					SAM_RECEIVER_IS_MISSING.args(&[want, &ctx.type_name(sum, base_ty)]),
					Label::new_pos(it.pos)
				)
			);
		}
	} else {
		let ok = if open.is_some() {
			receiver != ast::SamReceiver::RefPoly
		} else {
			matches!(
				(receiver, self_kind.map(|st| ctx.get(st).kind)),
				(
					ast::SamReceiver::ByValue,
					Some(hir::TypeKind::GenericSelfType)
				) | (
					ast::SamReceiver::Ref,
					Some(hir::TypeKind::Ref { ism: false, .. })
				) | (
					ast::SamReceiver::RefUniq,
					Some(hir::TypeKind::Ref { ism: true, .. })
						| Some(hir::TypeKind::Ref { poly_mut: true, .. }),
				) | (
					ast::SamReceiver::RefPoly,
					Some(hir::TypeKind::Ref { poly_mut: true, .. }),
				)
			)
		};
		if !ok {
			let rstr = match receiver {
				ast::SamReceiver::None => "",
				ast::SamReceiver::ByValue => "self",
				ast::SamReceiver::Ref => "&",
				ast::SamReceiver::RefUniq => "&uniq",
				ast::SamReceiver::RefPoly => "&?uniq",
			};
			ret_err!(
				sum,
				Message::error(
					SAM_RECEIVER_MISMATCH.args(&[
						rstr,
						&ctx.type_name(sum, base_ty),
						ctx.sin.str(method_name),
					]),
					Label::new_pos(it.pos)
				)
			);
		}
	}

	// Lower supplied argument types and return type (defaulting omitted return to `()`).
	let mut supplied_args = Vec::new();
	for arg_ast in ctx.src.extra_get(args) {
		supplied_args.push(TypeLow::low(ctx, sum, arg_ast)?);
	}
	let supplied_ret = match ret {
		Some(r) => TypeLow::low(ctx, sum, r)?,
		None => ctx.prims.ty_unit,
	};

	// What a `&?uniq` method returns follows the receiver.
	let method_ret_ty = instantiate_poly_mut(
		ctx,
		method_ret_ty,
		receiver == ast::SamReceiver::RefUniq,
		receiver == ast::SamReceiver::RefPoly,
	);

	let method_param_tys: Vec<hir::TypeId> = {
		let krate = ctx.get_krate(method_fn_ty.cid());
		krate
			.extra_get(method_args_rng)
			.map(|tid| match *krate.get(tid) {
				hir::Thing::NamedType(_, ty) => ty,
				_ => unreachable!(),
			})
			.collect()
	};

	if supplied_args.len() != method_param_tys.len() {
		ret_err!(
			sum,
			Message::error(
				FUNCTION_TAKES_X_ARGUMENTS_BUT_X_WERE_SUPPLIED.args(&[
					&method_param_tys.len().to_string(),
					&supplied_args.len().to_string(),
				]),
				Label::new_pos(it.pos)
			)
		);
	}

	let Some(generic) = generic_opt else {
		// Non-generic SAM trait: verify parameter & return types match directly.
		let mut fixed = vec![];
		for (&mty, &sty) in method_param_tys.iter().zip(&supplied_args) {
			if !crate::Bounds::fits_ret(ctx, mty, sty, &mut fixed) {
				crate::TypeMatch::matches(ctx, sum, mty, sty, it.pos, None)?;
			}
		}
		let fits = ret.is_none()
			&& matches!(
				ctx.get(method_ret_ty).kind,
				hir::TypeKind::AssociatedType { .. }
			)
			|| crate::Bounds::fits_ret(ctx, method_ret_ty, supplied_ret, &mut fixed);
		if !fits {
			crate::TypeMatch::matches(ctx, sum, method_ret_ty, supplied_ret, it.pos, None)?;
		}
		return Status::Success(trait_ty);
	};

	// Generic SAM trait: bind generic parameters from method parameter & return positions.
	let hir::ItemKind::GenericNS {
		args: gen_params_rng,
		..
	} = ctx.get(generic).kind
	else {
		unreachable!()
	};
	let gen_count = gen_params_rng.count() as usize;
	let mut bindings: Vec<Option<hir::TypeId>> = vec![None; gen_count];

	fn bind_pattern(
		ctx: &Ctx,
		generic: hir::ItemId,
		pat: hir::TypeId,
		actual: hir::TypeId,
		bindings: &mut [Option<hir::TypeId>],
	) {
		match (ctx.get(pat).kind, ctx.get(actual).kind) {
			(hir::TypeKind::GenericType { generic: g, idx }, _) if g == generic => {
				if (idx as usize) < bindings.len() && bindings[idx as usize].is_none() {
					bindings[idx as usize] = Some(actual);
				}
			}
			(hir::TypeKind::Ref { kind: p, .. }, hir::TypeKind::Ref { kind: a, .. })
			| (hir::TypeKind::Ptr { kind: p, .. }, hir::TypeKind::Ptr { kind: a, .. })
			| (hir::TypeKind::Slice(p), hir::TypeKind::Slice(a)) => {
				bind_pattern(ctx, generic, p, a, bindings);
			}
			_ => {}
		}
	}

	if open.is_some() {
		let this = ctx.prims.ty_generic_self_type;
		bindings[0] = Some(match receiver {
			ast::SamReceiver::Ref => ctx.tin.ty_ref(ctx.cre, this, false, None),
			ast::SamReceiver::RefUniq => ctx.tin.ty_ref(ctx.cre, this, true, None),
			_ => this,
		});
	}
	for (&mty, &sty) in method_param_tys.iter().zip(&supplied_args) {
		bind_pattern(ctx, generic, mty, sty, &mut bindings);
	}
	bind_pattern(ctx, generic, method_ret_ty, supplied_ret, &mut bindings);

	// Fill any remaining unbound generic parameters from defaults, or fail via `low_args`.
	let mut spec_args: Vec<hir::AnyId> = Vec::with_capacity(gen_count);
	let gen_param_ids: Vec<hir::ThingId> = ctx
		.get_krate(generic.cid())
		.extra_get(gen_params_rng)
		.collect();
	for (i, b) in bindings.into_iter().enumerate() {
		if let Some(ty) = b {
			spec_args.push(ty.to_any());
		} else {
			let default_ty = match *ctx.get(gen_param_ids[i]) {
				hir::Thing::DefaultType(_, dty) => Some(dty),
				_ => None,
			};
			if let Some(dty) = default_ty {
				spec_args.push(dty.to_any());
			} else {
				ret_err!(
					sum,
					Message::error(
						FUNCTION_TAKES_X_ARGUMENTS_BUT_X_WERE_SUPPLIED
							.args(&[&gen_count.to_string(), &spec_args.len().to_string(),]),
						Label::new_pos(it.pos)
					)
				);
			}
		}
	}

	let spec = Specialization::spec_type(ctx, sum, generic, &spec_args, trait_ty);
	Status::Success(spec)
}

impl TypeLow {
	pub(crate) fn note_generic_blocks(
		ctx: &mut Ctx,
		items: ast::ItemRng,
		scope: ast::AnyId,
		block: Option<ast::ItemId>,
	) {
		for id in ctx.src.extra_get(items) {
			ctx.cmap.item_scopes.insert(id, scope);
			if let Some(block) = block {
				ctx.cmap.generic_blocks.insert(id, block);
			}
			match ctx.src.get(id).kind {
				ast::ItemKind::Module(rng) | ast::ItemKind::ModuleFile(rng, ..) => {
					Self::note_generic_blocks(ctx, rng, id.to_any(), None)
				}
				ast::ItemKind::Generic { ctn, .. } => {
					Self::note_generic_blocks(ctx, ctn, id.to_any(), Some(id))
				}
				_ => {}
			}
		}
	}

	/// What the name `id` stands for, without reporting an unknown one.
	fn named_kind(ctx: &Ctx, id: ast::TypeId) -> Option<resolve::ScopeKind> {
		let mut scratch = Summary::new();
		let resolver = Resolver::new(ctx.scp, ctx.sin, ctx.lscp, ctx.ideps, ctx.imods);
		let found = match ctx.src.get(id).kind {
			ast::TypeKind::Nick(ident) => resolver.lookup(&mut scratch, ident),
			ast::TypeKind::Path(rng) => {
				let names = ctx
					.src
					.extra_get(rng)
					.map(|id| match ctx.src.get(id).kind {
						ast::TypeKind::Nick(ident) => Some(ident),
						_ => None,
					})
					.collect::<Option<Vec<_>>>()?;
				resolver.resolve_path(&mut scratch, &names)
			}
			_ => return None,
		};
		match found {
			Status::Success(found) => Some(found.get_k().0),
			Status::Fail => None,
		}
	}

	/// The enclosing `generic` block, when `id` names a type written in it.
	fn own_block(ctx: &Ctx, id: ast::TypeId) -> Option<ast::ItemId> {
		match Self::named_kind(ctx, id)? {
			resolve::ScopeKind::Ast(resolve::ScopeKindAst::Type(item)) => {
				ctx.cmap.generic_blocks.get(&item).copied()
			}
			_ => None,
		}
	}

	/// The generic whose block declares the type `template`.
	pub(crate) fn generic_of_template(
		ctx: &mut Ctx,
		sum: &mut Summary,
		template: hir::TypeId,
	) -> Status<Option<hir::ItemId>> {
		let block = ctx.cmap.generic_blocks.iter().find_map(|(item, &block)| {
			let ast::ItemKind::ItemTy(_) = ctx.src.get(*item).kind else {
				return None;
			};
			let hir_item = (*ctx.cmap.cache_item.get(item)?)?;
			matches!(ctx.get(hir_item).kind, hir::ItemKind::Using { kind } if kind == template)
				.then_some(block)
		});
		let Some(block) = block else {
			return Status::Success(None);
		};
		let generic = ItemLow::generic_header(ctx, sum, block)?;
		ctx.cmap.generic_types.insert(template, generic);
		Status::Success(Some(generic))
	}

	/// The value parameter `id` names: `N` alone parses as a type.
	pub(crate) fn low_value_param(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: ast::TypeId,
	) -> Status<Option<hir::ExprId>> {
		let Some(resolve::ScopeKind::Ast(resolve::ScopeKindAst::ExprParam(block, idx, _))) =
			Self::named_kind(ctx, id)
		else {
			return Status::Success(None);
		};
		let generic = ItemLow::generic_header(ctx, sum, block)?;
		let hir::Thing::NamedType(_, ety) = Specialization::params(ctx, generic)[idx as usize] else {
			unreachable!()
		};
		let expr = hir::Expr {
			kind: hir::ExprKind::GenericExpr { generic, idx },
			category: hir::ExprCategory::RValue,
			pos: ctx.src.get(id).pos,
			ety,
		}
		.push(ctx.cre);
		Status::Success(Some(expr))
	}

	pub(crate) fn missing_args<T>(
		ctx: &Ctx,
		sum: &mut Summary,
		id: ast::TypeId,
		args: &str,
	) -> Status<T> {
		let pos = ctx.src.get(id).pos;
		let text = pos.str(ctx.far);
		ret_err!(
			sum,
			Message::error(
				GENERIC_X_REQUIRES_TYPE_ARGUMENTS.args(&[text]),
				Label::new_pos(pos)
			) + Suggestion::new(
				WRITE_TYPE_ARGUMENTS,
				Applicability::MaybeIncorrect,
				format!("{text}<{args}>"),
				Label::new_pos(pos)
			)
		)
	}

	/// An impl names the parameters it is generic over, also for the types of its own block.
	pub(crate) fn check_impl_header(
		ctx: &mut Ctx,
		sum: &mut Summary,
		type_ty: ast::TypeId,
		trait_ty: Option<ast::TypeId>,
	) -> Status<()> {
		Self::check_header_type(ctx, sum, type_ty)?;
		match trait_ty {
			Some(trait_ty) => Self::check_header_type(ctx, sum, trait_ty),
			None => Status::Success(()),
		}
	}

	fn check_header_type(ctx: &mut Ctx, sum: &mut Summary, id: ast::TypeId) -> Status<()> {
		use ast::TypeKind as K;

		match ctx.src.get(id).kind {
			K::Nick(_) | K::Path(_) => {
				let Some(block) = Self::own_block(ctx, id) else {
					return Status::Success(());
				};
				let generic = ItemLow::generic_header(ctx, sum, block)?;
				let names = Specialization::params(ctx, generic)
					.iter()
					.map(|param| match *param {
						hir::Thing::Name(name)
						| hir::Thing::NamedType(name, _)
						| hir::Thing::DefaultType(name, _) => ctx.sin.str(name),
						_ => unreachable!(),
					})
					.join(", ");
				Self::missing_args(ctx, sum, id, &names)
			}
			K::Ptr { kind, .. }
			| K::Ref { kind, .. }
			| K::Vector(kind, _)
			| K::VScale(kind)
			| K::Array(kind, _)
			| K::Slice(kind)
			| K::Range(kind)
			| K::Option(kind) => Self::check_header_type(ctx, sum, kind),
			K::TupleAnon(items) => {
				for item in ctx.src.extra_get(items) {
					Self::check_header_type(ctx, sum, item)?;
				}
				Status::Success(())
			}
			K::Spec { args, .. } => {
				for arg in ctx.src.extra_any_get(args) {
					if arg.kind() == ast::id::NodeKind::Type {
						Self::check_header_type(ctx, sum, ast::TypeId::from_any(arg))?;
					}
				}
				Status::Success(())
			}
			_ => Status::Success(()),
		}
	}

	/// The components of a vector or matrix are scalars.
	pub fn check_elements(
		ctx: &mut Ctx,
		sum: &mut Summary,
		spec: hir::TypeId,
		args: &[hir::AnyId],
		pos: hir::Span,
	) -> Status<()> {
		let Some(key) = ctx.lang_type_of(spec) else {
			return Status::Success(());
		};
		let Some(&elem) = args.first() else {
			return Status::Success(());
		};
		let elem = hir::TypeId::from_any(elem);
		if key.is_resource() {
			let format = ctx.lang_type_of(elem).is_some_and(|k| k.is_format())
				|| matches!(ctx.get(elem).kind, hir::TypeKind::GenericType { .. });
			if !format {
				ret_err!(
					sum,
					Message::error(
						X_NEEDS_A_TEXEL_FORMAT_FOUND_X.args(&[key.name(), &ctx.type_name(sum, elem)]),
						Label::new_pos(pos)
					)
				);
			}
			return Status::Success(());
		}
		let needs = match (key, ctx.get(ctx.resolve_infer(elem)).kind) {
			(_, hir::TypeKind::GenericType { .. }) => None,
			(LangKey::TypeNonZero, kind) => {
				let fits = matches!(kind, hir::TypeKind::Int(..) | hir::TypeKind::ArchInt(_));
				(!fits).then_some("an integer")
			}
			(LangKey::TypeAtomic, kind) => {
				let fits = matches!(
					kind,
					hir::TypeKind::Int(8 | 16 | 32 | 64, _)
						| hir::TypeKind::ArchInt(_)
						| hir::TypeKind::Bool
						| hir::TypeKind::Ptr { .. }
				);
				(!fits).then_some("an 8-, 16-, 32- or 64-bit integer, `bool` or a raw pointer")
			}
			_ => None,
		};
		if let Some(needs) = needs {
			ret_err!(
				sum,
				Message::error(
					X_NEEDS_X_FOUND_X.args(&[key.name(), needs, &ctx.type_name(sum, elem)]),
					Label::new_pos(pos)
				)
			);
		}
		if key.vec_len().is_none() && key.mat_len().is_none() {
			return Status::Success(());
		}
		let scalar = matches!(
			ctx.get(elem).kind,
			hir::TypeKind::Int(..)
				| hir::TypeKind::ArchInt(_)
				| hir::TypeKind::Float(_)
				| hir::TypeKind::Bool
				| hir::TypeKind::GenericType { .. }
		);
		if !scalar {
			ret_err!(
				sum,
				Message::error(
					X_NEEDS_A_SCALAR_ELEMENT_FOUND_X.args(&[key.name(), &ctx.type_name(sum, elem)]),
					Label::new_pos(pos)
				)
			);
		}
		Status::Success(())
	}
}
