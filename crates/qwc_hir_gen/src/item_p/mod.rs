// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{Label, Message, Status, StatusApi, Summary, msg::*, ret_err};
use qwc_ast::{self as ast, Attribute, PropAccessor};
use qwc_hir::{self as hir, ItemAttr, PushOkApi};

use crate::{Ctx, ExprLow, HiddenSpace, Specialization, TypeLow, ctx, FunCtx, expr_p::Coerce};

mod default_p;
mod derive_p;
mod impl_p;
pub(crate) mod lang_p;
mod ns_p;
pub(crate) mod shader_p;

pub use default_p::{DefaultBody, DefaultMethods};
pub use derive_p::Derive;


pub struct ItemLow;

impl ItemLow {
	pub fn traits_first(ctx: &mut Ctx, sum: &mut Summary, rng: ast::ItemRng) {
		lang_p::LangBind::traits_first(ctx, sum, rng)
	}

	pub fn generic_header(ctx: &mut Ctx, sum: &mut Summary, id: ast::ItemId) -> Status<hir::ItemId> {
		ns_p::generic_header(ctx, sum, id)
	}

	pub fn low(ctx: &mut Ctx, sum: &mut Summary, id: ast::ItemId) -> Status<Option<hir::ItemId>> {
		if let Some(&id) = ctx.cmap.cache_item.get(&id) {
			return Status::Success(id);
		}

		// A use elsewhere may come first; the path and names are those of where it is written.
		let scope = ctx.cmap.item_scopes.get(&id).copied();
		let path = scope
			.and_then(|scope| ctx.scope_path(scope))
			.unwrap_or(ctx.path);
		let lscp = scope
			.and_then(|scope| ctx.scp.get(&scope))
			.unwrap_or(ctx.lscp);
		let ctx = ctx!(lscp, path -> ctx);

		let src_it = ctx.src.get(id);
		let it = src_it;

		let it = match it.kind {
			// Scope
			ast::ItemKind::Krate(rng) => Some(ns_p::low_krate(ctx, sum, id, it, rng)?),

			ast::ItemKind::Module(rng) | ast::ItemKind::ModuleFile(rng, ..) => {
				Some(ns_p::low_module(ctx, sum, id, it, rng)?)
			}

			ast::ItemKind::Generic { ctn: rng, .. } => Some(ns_p::low_generic(ctx, sum, id, rng)?),

			// Symbols
			ast::ItemKind::Fun { kind, blok } => Some(Self::low_fun(ctx, sum, id, it, kind, blok)?),

			ast::ItemKind::Task { kind, blok } => Some(Self::low_task(ctx, sum, id, it, kind, blok)?),

			ast::ItemKind::Let { kind, value, ism } => {
				Some(Self::low_let(ctx, sum, id, it, kind, value, ism)?)
			}

			ast::ItemKind::Impl {
				type_ty,
				trait_ty,
				ctn,
			} => {
				let container = ctx.cmap.impl_containers.get(&id).copied();
				match container.and_then(|c| Some((ctx.scp.get(&c)?, ctx.scope_path(c)?))) {
					Some((lscp, path)) => Some(impl_p::low_impl(
						ctx!(lscp, path -> ctx),
						sum,
						id,
						it,
						type_ty,
						trait_ty,
						ctn,
					)?),
					None => Some(impl_p::low_impl(ctx, sum, id, it, type_ty, trait_ty, ctn)?),
				}
			}

			// Using
			ast::ItemKind::Using(kind) => Some(Self::low_using(ctx, sum, id, it, kind)?),
			ast::ItemKind::ItemTy(kind) => Some(Self::low_itemty(ctx, sum, id, it, kind)?),

			// Unexpected
			ast::ItemKind::ModuleUnloaded => panic!("ast object that should not be present"),

			// Impl
			ast::ItemKind::Import(..) => None,
		};

		ctx.cmap.cache_item.insert(id, it);

		if let Some(item) = it {
			let pos = src_it.name.map_or(src_it.pos, Into::into);
			ctx.cre.set_pos(item.to_any(), pos);
			if let hir::ItemKind::Using { kind } = ctx.cre.get(item).kind
				&& let ast::ItemKind::ItemTy(_) = src_it.kind
			{
				ctx.cre.set_pos(kind.to_any(), pos);
			}

			lang_p::LangBind::bind(ctx, sum, ctx.src.get_attached(id), item)?;
			// The type is there, even if one of its traits is not.
			let _ = derive_p::Derive::apply(ctx, sum, ctx.src.get_attached(id), item);
		}

		Status::Success(it)
	}


	fn low_using(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: ast::ItemId,
		it: &ast::Item,
		kind: Option<ast::TypeId>,
	) -> Status<hir::ItemId> {
		let kind = match kind {
			Some(kind) => TypeLow::low(ctx, sum, kind)?,
			None => Self::low_builtin_type(ctx, sum, id, it)?,
		};

		let (vis, attr) = read_attrs(ctx, sum, it.vis, ctx.src.get_attached(id))?;

		let name = it.name.unwrap().sid();
		let path = ctx.cre.push(hir::DefPath::Path {
			base: ctx.path,
			name,
		});

		// Post
		hir::Item {
			name: Some(name),
			kind: hir::ItemKind::Using { kind },
			path,
			vis,
			attr,
		}
		.push_ok(ctx.cre)
	}

	/// `![lang = "type::i32"] using i32;`: the compiler defines the type of a `using` without one.
	fn low_builtin_type(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: ast::ItemId,
		it: &ast::Item,
	) -> Status<hir::TypeId> {
		let name = it.name.unwrap();
		let Some((key, pos)) = lang_p::LangBind::key_of(ctx, sum, ctx.src.get_attached(id))? else {
			ret_err!(
				sum,
				Message::error(
					USING_X_NEEDS_A_TYPE.args(&[name.str(ctx.far)]),
					Label::new_pos(it.pos)
				)
			);
		};
		let Some(ty) = ctx.prims.by_key(key) else {
			ret_err!(
				sum,
				Message::error(
					LANG_ITEM_X_HAS_NO_BUILTIN_TYPE.args(&[key.name()]),
					Label::new_pos(pos)
				)
			);
		};
		Status::Success(ty)
	}

	fn low_itemty(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: ast::ItemId,
		it: &ast::Item,
		kind: ast::TypeId,
	) -> Status<hir::ItemId> {
		let name = it.name.unwrap().sid();
		let path = ctx.cre.push(hir::DefPath::Path {
			base: ctx.path,
			name,
		});

		let lscp = ctx.scp.get(&id.to_any()).unwrap_or(ctx.lscp);
		let ast_kind = ctx.src.get(kind).kind;
		let kind = TypeLow::low(ctx!(lscp, path -> ctx), sum, kind)?;
		if let ast::TypeKind::Trait { fields, .. } = ast_kind {
			DefaultMethods::declare(ctx!(lscp, path -> ctx), sum, id, fields, kind)?;
		}

		let (vis, attr) = read_attrs(ctx, sum, it.vis, ctx.src.get_attached(id))?;

		if attr.contains(ItemAttr::C) {
			ctx.cre.get_mut(kind).attr |= hir::TypeAttr::C;
		}
		let layout = TypeLow::read_layout(ctx, sum, ctx.src.get_attached(id))?;
		ctx.cre.get_mut(kind).attr |= layout;

		// Post
		hir::Item {
			name: Some(name),
			kind: hir::ItemKind::Using { kind },
			path,
			vis,
			attr,
		}
		.push_ok(ctx.cre)
	}


	fn low_let(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: ast::ItemId,
		it: &ast::Item,
		kind: Option<ast::TypeId>,
		expr: Option<ast::ExprId>,
		ism: bool,
	) -> Status<hir::ItemId> {
		let workgroup = ctx
			.src
			.get_attached(id)
			.is_some_and(|attrs: &Vec<ast::Attribute>| {
				attrs
					.iter()
					.any(|a| ctx.sin.str(a.ident.sid()) == "workgroup")
			});
		if workgroup {
			let fault = if !ctx
				.dialect
				.contains(qwc_target::DialectOption::SPECIFIED_ADDRESS_SPACES)
			{
				Some("exists only in shaders")
			} else if !ism {
				Some("must be `var`")
			} else if expr.is_some() {
				Some("has no value; each workgroup starts with it undefined")
			} else if kind.is_none() {
				Some("needs a type")
			} else {
				None
			};
			if let Some(fault) = fault {
				ret_err!(
					sum,
					Message::error(WORKGROUP_MEMORY_X.args(&[fault]), Label::new_pos(it.pos))
				);
			}
		}
		let Some(expr) = expr else {
			if !workgroup {
				ret_err!(
					sum,
					Message::error(MODULE_VARIABLE_NEEDS_A_VALUE, Label::new_pos(it.pos))
				);
			}
			return Self::low_workgroup(ctx, sum, id, it, kind.unwrap());
		};
		if ctx
			.dialect
			.contains(qwc_target::DialectOption::DENY_MUTABLE_VARS)
			&& ism
		{
			ret_err!(
				sum,
				Message::error(
					MUTABLE_VARIABLES_NOT_ALLOWED_IN_DIALECT,
					Label::new_pos(it.pos)
				)
			);
		}

		let name = it.name.unwrap().sid();
		let path = ctx.cre.push(hir::DefPath::Path {
			base: ctx.path,
			name,
		});

		let kind = kind.map(|id| TypeLow::low(ctx, sum, id)).transpose()?;
		if let Some(kty) = kind
			&& TypeLow::contains_vscale(ctx, kty)
		{
			ret_err!(
				sum,
				Message::error(
					VSCALE_CANNOT_EXIST_IN_X.args(&["a global variable"]),
					Label::new_pos(it.pos)
				)
			);
		}

		if ctx.cmap.open_lets.contains(&id) {
			ret_err!(
				sum,
				Message::error(FIXED_VALUE_CANNOT_BE_EVALUATED, Label::new_pos(it.pos))
			);
		}
		ctx.cmap.open_lets.push(id);
		let fctx = FunCtx::new_const(ctx.src.get(expr).pos);
		let expr = ExprLow::low_as(ctx, &fctx, sum, expr, kind);
		ctx.cmap.open_lets.pop();
		let mut expr = expr?;

		let expr_ty = ctx.cre.get(expr).ety;


		let kind = if let Some(kind) = kind {
			expr = Coerce::to(ctx, sum, kind, expr, it.pos)?;
			kind
		} else {
			expr_ty
		};


		let (vis, attr) = read_attrs(ctx, sum, it.vis, ctx.src.get_attached(id))?;


		// Post
		hir::Item {
			name: Some(name),
			kind: hir::ItemKind::Variable {
				kind,
				expr: Some(expr),
				ism,
			},
			path,
			vis,
			attr,
		}
		.push_ok(ctx.cre)
	}


	/// `![workgroup] var name: T;`
	fn low_workgroup(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: ast::ItemId,
		it: &ast::Item,
		kind: ast::TypeId,
	) -> Status<hir::ItemId> {
		let name = it.name.unwrap().sid();
		let path = ctx.cre.push(hir::DefPath::Path {
			base: ctx.path,
			name,
		});
		let kind = TypeLow::low(ctx, sum, kind)?;
		let (vis, attr) = read_attrs(ctx, sum, it.vis, ctx.src.get_attached(id))?;

		hir::Item {
			name: Some(name),
			kind: hir::ItemKind::Variable {
				kind,
				expr: None,
				ism: true,
			},
			path,
			vis,
			attr: attr | ItemAttr::Workgroup,
		}
		.push_ok(ctx.cre)
	}


	fn low_fun(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: ast::ItemId,
		it: &ast::Item,
		kind: ast::TypeId,
		expr: Option<ast::ExprId>,
	) -> Status<hir::ItemId> {
		let name = it.name.unwrap().sid();
		let path = ctx.cre.push(hir::DefPath::Path {
			base: ctx.path,
			name,
		});

		let (vis, attr) = read_attrs(ctx, sum, it.vis, ctx.src.get_attached(id))?;

		if expr.is_none()
			&& !attr.contains(hir::ItemAttr::C)
			&& lang_p::LangBind::key_of(ctx, sum, ctx.src.get_attached(id))?.is_none()
		{
			ret_err!(
				sum,
				Message::error(
					FUNCTION_WITHOUT_BODY_MUST_BE_C_OR_LANG,
					Label::new_pos(it.pos)
				)
			);
		}

		HiddenSpace::begin(ctx, attr);
		let hir_kind = TypeLow::low(ctx!(path path -> ctx), sum, kind);
		let hidden = HiddenSpace::end(ctx);
		let hir_kind = hir_kind?;

		let item_id = hir::Item {
			name: Some(name),
			kind: hir::ItemKind::Function {
				expr: None,
				kind: hir_kind,
			},
			path,
			vis,
			attr,
		}
		.push(ctx.cre);
		ctx.cmap.cache_item.insert(id, Some(item_id));
		HiddenSpace::bind(ctx, hidden, item_id);
		shader_p::ShaderIo::entry(ctx, sum, id, kind, item_id)?;
		check_entry(ctx, sum, item_id, ctx.src.get(kind).pos)?;

		if attr.contains(hir::ItemAttr::SimdDispatch) {
			let hir::TypeKind::Fun {
				self_kind,
				args,
				ret,
				..
			} = ctx.cre.get(hir_kind).kind
			else {
				unreachable!()
			};
			let mut sig_tys: Vec<hir::TypeId> = self_kind.into_iter().collect();
			for aid in ctx.cre.extra_get(args) {
				if let hir::Thing::NamedType(_, pty) = *ctx.cre.get(aid) {
					sig_tys.push(pty);
				}
			}
			sig_tys.push(ret);
			if sig_tys
				.into_iter()
				.any(|t| TypeLow::contains_vscale(ctx, t))
			{
				ret_err!(
					sum,
					Message::error(
						VSCALE_CANNOT_EXIST_IN_X.args(&["a `![simd_dispatch]` function signature"]),
						Label::new_pos(ctx.src.get(kind).pos)
					)
				);
			}
		}

		if let Some(expr) = expr {
			ctx.cmap.open_fns.insert(item_id);
			let mut loc = qwc_resolve::LocalScopeManager::new(it.pos);

			// Args
			let ast::TypeKind::Fun {
				self_kind: self_ast,
				args: args_ast,
				..
			} = ctx.src.get(kind).kind
			else {
				unreachable!()
			};
			let hir::TypeKind::Fun {
				self_kind,
				args,
				ret,
				named,
			} = ctx.cre.get(hir_kind).kind
			else {
				unreachable!()
			};

			if let Some(ty) = self_kind {
				let self_pos = ctx.src.get(self_ast.unwrap()).pos;

				loc.insert(ctx.sin.sid_self(), ty, false, self_pos);
			}

			for (id, id_pos) in ctx.cre.extra_get(args).zip(ctx.src.extra_get(args_ast)) {
				let hir::Thing::NamedType(name, kind) = *ctx.cre.get(id) else {
					unreachable!()
				};
				let ast::ThingKind::NamedType(name_pos, ..) = ctx.src.get(id_pos).kind else {
					unreachable!()
				};

				loc.insert(name, kind, false, name_pos);
			}

			let mut fctx = FunCtx::new_fun(ret, ctx.src.get(kind).pos);
			if let Some(&around) = ctx.cmap.generic_blocks.get(&id) {
				fctx.generic = Some(Self::generic_header(ctx, sum, around)?);
			}

			let expr_hir = ExprLow::low_as(ctx!(loc loc -> ctx), &fctx, sum, expr, Some(ret));
			ctx.cre.set_locals(item_id, loc.finish());
			let expr_hir = expr_hir?;

			let expr_ty = ctx.cre.get(expr_hir).ety;

			// Trait Patch
			let ret = if let hir::TypeKind::ItemTrait { .. } = ctx.get(ret).kind
				&& let hir::TypeKind::TraitFrom { .. } = ctx.get(expr_ty).kind
			{
				let fun_sign = ctx.cre.get_mut(hir_kind);

				if let hir::TypeKind::Fun {
					self_kind, args, ..
				} = fun_sign.kind
				{
					fun_sign.kind = hir::TypeKind::Fun {
						self_kind,
						args,
						ret: expr_ty,
						named,
					};
				}

				expr_ty
			} else {
				ret
			};

			let expr_hir = Coerce::to(ctx, sum, ret, expr_hir, it.pos)?;

			// Post
			ctx.cre.get_mut(item_id).kind = hir::ItemKind::Function {
				expr: Some(expr_hir),
				kind: hir_kind,
			};
			Specialization::close_fn(ctx, sum, item_id);
		} else {
			// Import function (no body)
			ctx.cre.get_mut(item_id).vis = hir::ItemVis::Public(hir::SymVis::Import);
		}

		Status::Success(item_id)
	}

	fn low_task(
		_ctx: &mut Ctx,
		sum: &mut Summary,
		_id: ast::ItemId,
		it: &ast::Item,
		_kind: ast::TypeId,
		_expr: Option<ast::ExprId>,
	) -> Status<hir::ItemId> {
		ret_err!(
			sum,
			Message::error(
				X_IS_NOT_SUPPORTED_YET.args(&["`task`"]),
				Label::new_pos(it.pos)
			)
		)
	}

	pub(crate) fn prep_fun_field(
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: ast::FieldId,
		it: &ast::Field,
		kind: ast::TypeId,
		expr: Option<ast::ExprId>,
	) -> Status<(
		hir::ItemId,
		hir::TypeId,
		qwc_resolve::LocalScopeManager,
		FunCtx,
	)> {
		let lang = lang_p::LangBind::key_of(ctx, sum, ctx.src.get_attached(id))?;
		if expr.is_none() && lang.is_none() {
			ret_err!(
				sum,
				Message::error(
					ASSOCIATED_FUNCTION_IN_X_WITHOUT_BODY.args(&["impl"]),
					Label::new_pos(it.pos)
				)
			)
		}

		let name = it.name.unwrap().sid();
		let path = ctx.cre.push(hir::DefPath::Path {
			base: ctx.path,
			name,
		});

		let (vis, mut attr) = read_attrs(ctx, sum, it.vis, ctx.src.get_attached(id))?;
		if matches!(
			PropAccessor::of(ctx.sin.str(name)),
			Some(PropAccessor::Const | PropAccessor::Default)
		) {
			attr |= ItemAttr::Constant;
		}

		HiddenSpace::begin(ctx, attr);
		let hir_kind = TypeLow::low(ctx!(path path -> ctx), sum, kind);
		let hidden = HiddenSpace::end(ctx);
		let hir_kind = hir_kind?;

		let mut loc = qwc_resolve::LocalScopeManager::new(it.pos);

		// Args
		let ast::TypeKind::Fun {
			self_kind: self_ast,
			args: args_ast,
			..
		} = ctx.src.get(kind).kind
		else {
			unreachable!()
		};
		let hir::TypeKind::Fun {
			self_kind,
			args,
			ret,
			..
		} = ctx.cre.get(hir_kind).kind
		else {
			unreachable!()
		};

		if let Some(ty) = self_kind {
			let self_pos = ctx.src.get(self_ast.unwrap()).pos;

			loc.insert(ctx.sin.sid_self(), ty, false, self_pos);
		}

		for (id, id_pos) in ctx.cre.extra_get(args).zip(ctx.src.extra_get(args_ast)) {
			let hir::Thing::NamedType(name, kind) = *ctx.cre.get(id) else {
				unreachable!()
			};
			let ast::ThingKind::NamedType(name_pos, ..) = ctx.src.get(id_pos).kind else {
				unreachable!()
			};

			loc.insert(name, kind, false, name_pos);
		}

		let fctx = FunCtx::new_fun(ret, ctx.src.get(kind).pos);

		let dummy_expr = hir::Expr {
			kind: hir::ExprKind::Const(hir::Const::Unit),
			category: hir::ExprCategory::RValue,
			pos: it.pos,
			ety: ctx.prims.ty_unit,
		}
		.push(ctx.cre);

		let method_item = hir::Item {
			name: Some(name),
			kind: hir::ItemKind::Function {
				expr: expr.map(|_| dummy_expr),
				kind: hir_kind,
			},
			path,
			vis,
			attr,
		}
		.push(ctx.cre);
		if expr.is_some() {
			ctx.cmap.open_fns.insert(method_item);
		}
		ctx
			.cre
			.set_pos(method_item.to_any(), it.name.unwrap().into());
		HiddenSpace::bind(ctx, hidden, method_item);
		lang_p::LangBind::bind(ctx, sum, ctx.src.get_attached(id), method_item)?;

		Status::Success((method_item, hir_kind, loc, fctx))
	}

	#[allow(clippy::too_many_arguments)]
	pub(crate) fn finish_fun_field(
		ctx: &mut Ctx,
		sum: &mut Summary,
		it: &ast::Field,
		expr: ast::ExprId,
		method_item: hir::ItemId,
		hir_kind: hir::TypeId,
		mut loc: qwc_resolve::LocalScopeManager,
		mut fctx: FunCtx,
	) -> Status<()> {
		if fctx.generic.is_none() {
			fctx.generic = ctx.cmap.generic_items.get(&method_item).copied();
		}
		let hir::TypeKind::Fun { ret, .. } = ctx.cre.get(hir_kind).kind else {
			unreachable!()
		};
		let expr_hir = ExprLow::low_as(ctx!(loc loc -> ctx), &fctx, sum, expr, Some(ret));
		ctx.cre.set_locals(method_item, loc.finish());
		let expr_hir = expr_hir?;
		let expr_ty = ctx.cre.get(expr_hir).ety;

		// Trait Patch
		let ret = if let hir::TypeKind::ItemTrait { .. } = ctx.get(ret).kind
			&& let hir::TypeKind::TraitFrom { .. } = ctx.get(expr_ty).kind
		{
			let fun_sign = ctx.cre.get_mut(hir_kind);

			if let hir::TypeKind::Fun {
				self_kind,
				args,
				named,
				..
			} = fun_sign.kind
			{
				fun_sign.kind = hir::TypeKind::Fun {
					self_kind,
					args,
					ret: expr_ty,
					named,
				};
			}

			expr_ty
		} else {
			ret
		};

		let expr_hir = Coerce::to(ctx, sum, ret, expr_hir, it.pos)?;

		if let hir::ItemKind::Function {
			expr: ref mut e, ..
		} = ctx.cre.get_mut(method_item).kind
		{
			*e = Some(expr_hir);
		}
		Specialization::close_fn(ctx, sum, method_item);

		Status::Success(())
	}
}


/// The runtime starts the `![entry]` function with nothing and takes an exit code.
fn check_entry(ctx: &Ctx, sum: &mut Summary, item: hir::ItemId, pos: hir::Span) -> Status<()> {
	let it = ctx.get(item);
	let hir::ItemKind::Function { kind, .. } = it.kind else {
		return Status::Success(());
	};
	let hir::TypeKind::Fun { args, ret, .. } = ctx.get(kind).kind else {
		return Status::Success(());
	};
	let plain = ctx.extra_get(args).next().is_none()
		&& (ret == ctx.prims.ty_i32
			|| matches!(
				ctx.get(ret).kind,
				hir::TypeKind::Unit | hir::TypeKind::Never | hir::TypeKind::Error
			));
	if it.attr.contains(ItemAttr::Entry) && !plain {
		ret_err!(
			sum,
			Message::error(ENTRY_TAKES_NOTHING_AND_GIVES_A_CODE, Label::new_pos(pos))
		);
	}
	Status::Success(())
}

fn read_attrs(
	ctx: &Ctx,
	sum: &mut Summary,
	vis: ast::Visibility,
	attrs: Option<&Vec<Attribute>>,
) -> Status<(hir::ItemVis, ItemAttr)> {
	let mut ivis: Option<(ast::Ident, hir::SymVis)> = None;
	let mut attr = ItemAttr::empty();

	if let Some(attrs) = attrs {
		for a in attrs {
			let key = a.ident;

			match () {
				_ if key.sid() == ctx.sin.sid_lang() => {}
				_ if key.sid() == ctx.sin.sid_derive() => {}
				_ if matches!(
					ctx.sin.str(key.sid()),
					"layout" | "matrix" | "workgroup" | "linear" | "test"
				) => {}

				// C
				_ if key.sid() == ctx.sin.sid_c() => {
					if attr.contains(ItemAttr::C) {
						ret_err!(
							sum,
							Message::error(DUPLICATE_ATTRIBUTE, Label::new(key, DEFINED_HERE))
              //+ Label::new(pos, FIRST_DEFINITION_HERE)
               + ONLY_ONE_DEFINITION_REMAIN
						);
					};
					if attr.contains(ItemAttr::ManglingQW) {
						ret_err!(
							sum,
							Message::error(
								MUTUALLY_CONTRADICTORY_DEFINITIONS,
								Label::new(key, CONFLICTING_DEFINITION)
							) + ONLY_ONE_DEFINITION_REMAIN
						);
					}
					attr |= ItemAttr::C;
					attr |= ItemAttr::ManglingBare;
				}

				// mangling: {bare, qw}
				_ if key.sid() == ctx.sin.sid_mangling() => {
					if (attr.contains(ItemAttr::ManglingBare) && !attr.contains(ItemAttr::C))
						|| attr.contains(ItemAttr::ManglingQW)
					{
						ret_err!(
							sum,
							Message::error(DUPLICATE_ATTRIBUTE, Label::new(key, DEFINED_HERE))
								+ ONLY_ONE_DEFINITION_REMAIN
						);
					};
					if let ast::AttrKind::Bin(val) = a.kind {
						if val.sid() == ctx.sin.sid_bare() {
							attr |= ItemAttr::ManglingBare;
						} else if val.sid() == ctx.sin.sid_qw() {
							if attr.contains(ItemAttr::C) {
								ret_err!(
									sum,
									Message::error(
										MUTUALLY_CONTRADICTORY_DEFINITIONS,
										Label::new(val, CONFLICTING_DEFINITION)
									) + ONLY_ONE_DEFINITION_REMAIN
								);
							}
							attr |= ItemAttr::ManglingQW;
						} else {
							ret_err!(
								sum,
								Message::error(
									UNKNOWN_ATTRIBUTE.args(&[&format!("mangling: {}", val.str(ctx.far))]),
									Label::new_pos(val)
								)
							);
						}
					} else {
						ret_err!(
							sum,
							Message::error(
								UNKNOWN_ATTRIBUTE.args(&[key.str(ctx.far)]),
								Label::new_pos(key)
							)
						);
					}
				}

				// Import
				_ if key.sid() == ctx.sin.sid_import() => {
					if let Some((pos, _)) = ivis {
						ret_err!(
							sum,
							Message::error(
								MUTUALLY_CONTRADICTORY_DEFINITIONS,
								Label::new(key, CONFLICTING_DEFINITION)
							) + Label::new(pos, FIRST_DEFINITION_HERE)
								+ ONLY_ONE_DEFINITION_REMAIN
						);
					};
					ivis = Some((key, hir::SymVis::Import))
				}

				// Export
				_ if key.sid() == ctx.sin.sid_export() => {
					if let Some((pos, _)) = ivis {
						ret_err!(
							sum,
							Message::error(
								MUTUALLY_CONTRADICTORY_DEFINITIONS,
								Label::new(key, CONFLICTING_DEFINITION)
							) + Label::new(pos, FIRST_DEFINITION_HERE)
								+ ONLY_ONE_DEFINITION_REMAIN
						);
					};
					ivis = Some((key, hir::SymVis::Export))
				}

				// Entry
				_ if key.sid() == ctx.sin.sid_entry() => {
					if let Some((pos, _)) = ivis {
						ret_err!(
							sum,
							Message::error(
								MUTUALLY_CONTRADICTORY_DEFINITIONS,
								Label::new(key, CONFLICTING_DEFINITION)
							) + Label::new(pos, FIRST_DEFINITION_HERE)
								+ ONLY_ONE_DEFINITION_REMAIN
						);
					};
					if attr.contains(ItemAttr::Entry) {
						ret_err!(
							sum,
							Message::error(DUPLICATE_ATTRIBUTE, Label::new(key, DEFINED_HERE))
              //+ Label::new(pos, FIRST_DEFINITION_HERE)
              + ONLY_ONE_DEFINITION_REMAIN
						);
					};
					if vis != ast::Visibility::Public {
						ret_err!(
							sum,
							Message::error(ENTRY_FUNCTION_MUST_BE_PUBLIC, Label::new_pos(key))
						);
					}
					ivis = Some((key, hir::SymVis::Export));
					attr |= ItemAttr::Entry;
				}

				_ if ctx.sin.str(key.sid()) == "simd_dispatch" => {
					attr |= ItemAttr::SimdDispatch;
				}

				// Shader: ![shader: vertex], ![shader: fragment], ![shader: compute]
				_ if key.sid() == ctx.sin.sid_shader() => {
					if attr.is_shader() {
						ret_err!(
							sum,
							Message::error(DUPLICATE_ATTRIBUTE, Label::new(key, DEFINED_HERE))
								+ ONLY_ONE_DEFINITION_REMAIN
						);
					}
					if let ast::AttrKind::Bin(val) = a.kind {
						if val.sid() == ctx.sin.sid_vertex() {
							attr |= ItemAttr::ShaderVertex;
						} else if val.sid() == ctx.sin.sid_fragment() {
							attr |= ItemAttr::ShaderFragment;
						} else if val.sid() == ctx.sin.sid_compute() {
							attr |= ItemAttr::ShaderCompute;
						} else {
							ret_err!(
								sum,
								Message::error(
									UNKNOWN_ATTRIBUTE.args(&[&format!("shader: {}", val.str(ctx.far))]),
									Label::new_pos(val)
								)
							);
						}
					} else {
						ret_err!(
							sum,
							Message::error(
								UNKNOWN_ATTRIBUTE.args(&[key.str(ctx.far)]),
								Label::new_pos(key)
							)
						);
					}
					ivis = Some((key, hir::SymVis::Export));
				}

				// Shorthand shader attributes: ![vertex], ![fragment], ![pixel], ![compute]
				_ if key.sid() == ctx.sin.sid_vertex() => {
					if attr.is_shader() {
						ret_err!(
							sum,
							Message::error(DUPLICATE_ATTRIBUTE, Label::new(key, DEFINED_HERE))
								+ ONLY_ONE_DEFINITION_REMAIN
						);
					}
					attr |= ItemAttr::ShaderVertex;
					ivis = Some((key, hir::SymVis::Export));
				}
				_ if key.sid() == ctx.sin.sid_fragment() => {
					if attr.is_shader() {
						ret_err!(
							sum,
							Message::error(DUPLICATE_ATTRIBUTE, Label::new(key, DEFINED_HERE))
								+ ONLY_ONE_DEFINITION_REMAIN
						);
					}
					attr |= ItemAttr::ShaderFragment;
					ivis = Some((key, hir::SymVis::Export));
				}
				_ if key.sid() == ctx.sin.sid_compute() => {
					if attr.is_shader() {
						ret_err!(
							sum,
							Message::error(DUPLICATE_ATTRIBUTE, Label::new(key, DEFINED_HERE))
								+ ONLY_ONE_DEFINITION_REMAIN
						);
					}
					attr |= ItemAttr::ShaderCompute;
					ivis = Some((key, hir::SymVis::Export));
				}

				_ => ret_err!(
					sum,
					Message::error(
						UNKNOWN_ATTRIBUTE.args(&[key.str(ctx.far)]),
						Label::new_pos(key)
					)
				),
			}
		}
	}


	let vis = match vis {
		ast::Visibility::Inherited => {
			if attr.is_shader() {
				hir::ItemVis::Public(hir::SymVis::Export)
			} else {
				hir::ItemVis::Private
			}
		}
		ast::Visibility::Public => {
			hir::ItemVis::Public(ivis.map(|v| v.1).unwrap_or(hir::SymVis::Internal))
		}
		// Where in the crate it can be used is kept by the scopes.
		ast::Visibility::Private
		| ast::Visibility::Protected
		| ast::Visibility::Crate
		| ast::Visibility::Super
		| ast::Visibility::Group => hir::ItemVis::Private,
	};

	Status::Success((vis, attr))
}
