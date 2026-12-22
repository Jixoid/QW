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
use qwc_hir::{self as hir, LangKey};
use qwc_diagnostic::{Label, Message, Status, Summary, msg::*, ret_err};

use crate::{Ctx, FunCtx, Specialization, TypeLow};


pub fn low_specialize(
	ctx: &mut Ctx,
	sum: &mut Summary,
	it: &ast::Type,
	base: ast::TypeId,
	args: ast::AnyRng,
) -> Status<hir::TypeId> {
	let base = TypeLow::low_allow_generic(ctx, sum, base)?;

	let hir::TypeKind::GenericRaw { generic, kind } = ctx.get(base).kind else {
		ret_err!(
			sum,
			Message::error(
				TYPE_X_DOES_NOT_HAVE_A_GENERIC.args(&[&ctx.type_name(sum, base)]),
				Label::new_pos(it.pos)
			)
		)
	};

	let received = ctx.src.extra_any_get(args).collect_vec();
	let fctx = FunCtx::new_const(it.pos);
	let args = Specialization::low_args(ctx, sum, &fctx, generic, &received, it.pos)?;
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

	// Validate optional receiver against the SAM method's `self_kind`.
	if receiver != ast::SamReceiver::None {
		let ok = matches!(
			(receiver, self_kind.map(|st| ctx.get(st).kind)),
			(ast::SamReceiver::ByValue, Some(hir::TypeKind::GenericSelfType))
				| (ast::SamReceiver::Ref, Some(hir::TypeKind::Ref { ism: false, .. }))
				| (
					ast::SamReceiver::RefUniq,
					Some(hir::TypeKind::Ref { ism: true, .. })
						| Some(hir::TypeKind::Ref { poly_mut: true, .. }),
				)
				| (
					ast::SamReceiver::RefPoly,
					Some(hir::TypeKind::Ref { poly_mut: true, .. }),
				)
		);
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
		for (&mty, &sty) in method_param_tys.iter().zip(&supplied_args) {
			crate::TypeMatch::matches(ctx, sum, mty, sty, it.pos, None)?;
		}
		crate::TypeMatch::matches(ctx, sum, method_ret_ty, supplied_ret, it.pos, None)?;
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
						FUNCTION_TAKES_X_ARGUMENTS_BUT_X_WERE_SUPPLIED.args(&[
							&gen_count.to_string(),
							&spec_args.len().to_string(),
						]),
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
