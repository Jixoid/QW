// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{Label, Message, Span, Status, Summary, msg::*, ret_err};
use qwc_ast::{self as ast};
use qwc_hir::{self as hir, ExprCategory, ExprKind, PushOkApi};

use super::{Coerce, let_p::LetPattern};
use crate::{Bounds, Ctx, ExprLow, FunCtx, GenericImpl, Specialization, TypeLow, ctx};


/// What a closure is expected to take and to return, as far as it is known.
#[derive(Clone, Default)]
pub struct Want {
	pub params: Vec<Option<hir::TypeId>>,
	pub ret: Option<hir::TypeId>,
	/// It has to be a `fun(..)` value.
	pub is_fun: bool,
}

impl Want {
	/// As a function of the type `ty`.
	pub fn of_fun(ctx: &Ctx, ty: hir::TypeId) -> Option<Self> {
		let (params, ret) = ctx.sign_of(ty)?;
		Some(Self {
			params: params.into_iter().map(Some).collect(),
			ret: Some(ret),
			is_fun: true,
		})
	}

	/// As the parameter type `pat` of a function in `generic` asks for, whose other parameters got
	/// `known`; the closure has `count` parameters.
	pub fn of_param(
		ctx: &mut Ctx,
		generic: hir::ItemId,
		pat: hir::TypeId,
		known: &[(hir::TypeId, hir::ExprId)],
		count: usize,
	) -> Option<Self> {
		let sum = &mut Summary::new();
		let binds = Specialization::infer_binds(ctx, sum, generic, known, None);
		if let Some((params, ret)) = ctx.sign_of(pat) {
			let mut part = |ty| GenericImpl::with_binds(ctx, sum, generic, ty, &binds);
			return Some(Self {
				params: params.into_iter().map(&mut part).collect(),
				ret: part(ret),
				is_fun: true,
			});
		}

		let call = ctx
			.lang_trait(sum, hir::LangKey::TraitCall, Span::BUILTIN)
			.ok()?;
		let hir::ItemKind::GenericNS { reqs, .. } = ctx.get(generic).kind else {
			return None;
		};
		let (args, types) = ctx.extra_get(reqs).find_map(|req| match *ctx.get(req) {
			hir::Thing::Require {
				ty,
				trait_ty,
				types,
			} if ty == pat => {
				let spec = ctx.spec_of_type(trait_ty)?;
				(spec.origin == hir::SpecOrigin::Type(call))
					.then(|| (hir::TypeId::from_any(spec.args[1]), types))
			}
			_ => None,
		})?;
		let args = GenericImpl::with_binds(ctx, sum, generic, args, &binds).unwrap_or(args);
		let items = match ctx.get(args).kind {
			hir::TypeKind::Unit => vec![],
			hir::TypeKind::Tuple(items) if count != 1 => ctx.extra_get(items).collect(),
			hir::TypeKind::GenericType { generic: of, .. } if of == generic => vec![args; count],
			_ => vec![args],
		};
		let ret = ctx.extra_get(types).find_map(|id| match *ctx.get(id) {
			hir::Thing::NamedType(_, ty) => Some(ty),
			_ => None,
		});
		let mut part = |ty| GenericImpl::with_binds(ctx, sum, generic, ty, &binds);
		Some(Self {
			params: items.into_iter().map(&mut part).collect(),
			ret: ret.and_then(part),
			is_fun: false,
		})
	}
}


/// How a closure uses a variable of the function around it, the least first.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Use {
	Read,
	/// Writes what the variable, a `&uniq`, refers to.
	Reborrow,
	Write,
	/// Takes its value, which is not `Copy`.
	Take,
}

/// What is done with a place.
#[derive(Copy, Clone, PartialEq, Eq)]
enum Access {
	Value,
	Shared,
	Uniq,
	/// `&uniq` of what a reference in it refers to.
	Through,
}


/// The variables of the function around a closure, which its body sees as locals of its own from
/// `first` on.
struct Captures {
	first: u32,
	by_move: bool,
	outer: Vec<u32>,
	uses: Vec<Option<Use>>,
	/// The places in the body that name one.
	refs: Vec<(hir::ExprId, usize)>,
}

impl Captures {
	fn visit(&mut self, ctx: &mut Ctx, id: hir::ExprId, access: Access) {
		let it = *ctx.cre.get(id);
		// What is `Copy` stays where it is.
		let part = |ctx: &mut Ctx| match access {
			Access::Value if Self::is_copy(ctx, it.ety) => Access::Shared,
			_ => access,
		};

		match it.kind {
			ExprKind::LocalRef(local) => {
				let Some(at) = local.checked_sub(self.first).map(|at| at as usize) else {
					return;
				};
				if at >= self.outer.len() {
					return;
				}
				let is_uniq = matches!(ctx.get(it.ety).kind, hir::TypeKind::Ref { ism: true, .. });
				let used = match part(ctx) {
					Access::Shared => Use::Read,
					Access::Through => Use::Reborrow,
					Access::Value if is_uniq => Use::Reborrow,
					Access::Uniq => Use::Write,
					Access::Value => Use::Take,
				};
				self.uses[at] = self.uses[at].max(Some(used));
				self.refs.push((id, at));
			}

			ExprKind::Field { target, .. } | ExprKind::VariantPayload { val: target, .. } => {
				let access = part(ctx);
				self.visit(ctx, target, access);
			}
			ExprKind::Index { target, index, .. } => {
				self.visit(ctx, index, Access::Value);
				let access = match ctx.get(ctx.cre.get(target).ety).kind {
					hir::TypeKind::Array(..) => part(ctx),
					_ => Self::through(access),
				};
				self.visit(ctx, target, access);
			}
			ExprKind::Deref(target, _) => self.visit(ctx, target, Self::through(access)),
			ExprKind::Ref(target, ism) => {
				let access = if ism { Access::Uniq } else { Access::Shared };
				self.visit(ctx, target, access);
			}
			ExprKind::VariantIs { val, .. } => self.visit(ctx, val, Access::Shared),

			ExprKind::Assign { lhs, rhs }
			| ExprKind::AssignIntArithmetic { lhs, rhs, .. }
			| ExprKind::AssignIntLogic { lhs, rhs, .. }
			| ExprKind::AssignFloatArithmetic { lhs, rhs, .. } => {
				self.visit(ctx, lhs, Access::Uniq);
				self.visit(ctx, rhs, Access::Value);
			}

			kind => {
				let mut children = vec![];
				kind.for_each_child(ctx.cre, |child| children.push(child));
				for child in children {
					self.visit(ctx, child, Access::Value);
				}
			}
		}
	}

	fn through(access: Access) -> Access {
		match access {
			Access::Uniq | Access::Through => Access::Through,
			_ => Access::Shared,
		}
	}

	fn is_copy(ctx: &mut Ctx, ty: hir::TypeId) -> bool {
		let ty = ctx.resolve_infer(ty);
		let copy = ctx.lang_trait(&mut Summary::new(), hir::LangKey::TraitCopy, Span::BUILTIN);
		copy
			.ok()
			.is_some_and(|copy| Bounds::implements(ctx, &mut Summary::new(), ty, copy))
	}
}


/// `|x| x + n`: a struct of what the body uses of the function around it, and its impl of `Call`.
pub struct ClosureLow;

impl ClosureLow {
	/// The number of parameters of the closure `id`, if it is one.
	pub fn params(ctx: &Ctx, id: ast::ExprId) -> Option<usize> {
		match ctx.src.get(id).kind {
			ast::ExprKind::Closure { params, .. } => Some(params.count() as usize),
			_ => None,
		}
	}

	/// Puts the items of all closures into the generic block they were written in, or into `root`.
	pub fn attach(ctx: &mut Ctx, root: hir::ItemId) {
		for (generic, items) in std::mem::take(&mut ctx.cmap.closure_items) {
			let into = generic.unwrap_or(root);
			let mut kind = ctx.cre.get(into).kind;
			if let hir::ItemKind::GenericNS { rng, .. } | hir::ItemKind::RootNS { rng } = &mut kind {
				let mut ids: Vec<_> = ctx.cre.extra_get(*rng).collect();
				ids.extend(items);
				*rng = ctx.cre.extra(&ids);
			}
			ctx.cre.get_mut(into).kind = kind;
		}
	}

	pub fn low(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		id: ast::ExprId,
		want: Option<Want>,
	) -> Status<hir::ExprId> {
		let it = ctx.src.get(id);
		let ast::ExprKind::Closure {
			params,
			ret,
			body,
			by_move,
		} = it.kind
		else {
			unreachable!()
		};
		let sid = ctx.sin.sid_core();

		// Signature
		if let Some(want) = &want
			&& want.params.len() != params.count() as usize
		{
			ret_err!(
				sum,
				Message::error(
					FUNCTION_TAKES_X_ARGUMENTS_BUT_X_WERE_SUPPLIED
						.args(&[&params.count().to_string(), &want.params.len().to_string()]),
					Label::new_pos(it.pos)
				)
			);
		}
		let want = want.unwrap_or_default();
		let mut tys = vec![];
		let mut patts = vec![];
		for (at, param) in ctx.src.extra_get(params).enumerate() {
			let param = ctx.src.get(param);
			let ast::ExprKind::Let { item, kind, .. } = param.kind else {
				unreachable!()
			};
			let ty = match (kind, want.params.get(at)) {
				(Some(kind), _) => TypeLow::low(ctx, sum, kind)?,
				(None, Some(&Some(ty))) => ty,
				_ => ret_err!(
					sum,
					Message::error(
						TYPE_OF_CLOSURE_PARAMETER_IS_NOT_KNOWN,
						Label::new_pos(param.pos)
					)
				),
			};
			tys.push(ty);
			patts.push((item, param.pos));
		}
		let args_ty = match tys[..] {
			[] => ctx.prims.ty_unit,
			[ty] => ty,
			_ => hir::Type {
				kind: hir::TypeKind::Tuple(ctx.cre.extra(&tys)),
				attr: hir::TypeAttr::empty(),
				layout: hir::Layout::STATIC,
			}
			.push(ctx.cre),
		};
		let ret = match ret {
			Some(ret) => Some(TypeLow::low(ctx, sum, ret)?),
			None => want.ret,
		};

		// The closure and its arguments come first, as in every function; then what is around it.
		let mut loc = qwc_resolve::LocalScopeManager::new(it.pos);
		if want.is_fun {
			for &ty in &tys {
				loc.insert_hidden(sid, ty, it.pos);
			}
		} else {
			loc.insert_hidden_as(sid, ctx.prims.ty_unit, true, it.pos);
			loc.insert_hidden(sid, args_ty, it.pos);
		}
		let mut captures = Captures {
			first: loc.locals().len() as u32,
			by_move,
			outer: vec![],
			uses: vec![],
			refs: vec![],
		};
		for (name, local) in ctx.loc.visible() {
			let var = ctx.loc.get_local(local).clone();
			loc.insert(name, var.ty, var.ism, var.span);
			captures.outer.push(local);
			captures.uses.push(None);
		}

		// Body
		loc.push_scope(it.pos);
		let fctx = FunCtx {
			ret_ty: ret,
			generic: fctx.generic,
			is_closure: true,
			..FunCtx::new_fun(ctx.prims.ty_unit, it.pos)
		};
		let body = Self::low_body(
			ctx!(loc loc -> ctx),
			&fctx,
			sum,
			((!want.is_fun).then_some(args_ty), &tys, &patts),
			(body, ret),
		)?;
		let ret = ctx.cre.get(body).ety;

		captures.visit(ctx, body, Access::Value);
		if want.is_fun {
			if let Some(at) = captures.uses.iter().position(Option::is_some) {
				let name = ctx.loc.get_local(captures.outer[at]).name;
				ret_err!(
					sum,
					Message::error(
						CLOSURE_USING_X_IS_NOT_A_FUN.args(&[ctx.sin.str(name)]),
						Label::new_pos(it.pos)
					)
				);
			}
			return Self::build_fun(ctx, it.pos, (&tys, ret, body), fctx.generic, loc);
		}
		Self::build(
			ctx,
			sum,
			it.pos,
			(args_ty, ret, body),
			fctx.generic,
			captures,
			loc,
		)
	}

	#[allow(clippy::type_complexity)]
	fn low_body(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		(packed, tys, patts): (Option<hir::TypeId>, &[hir::TypeId], &[(ast::ExprId, Span)]),
		(body, ret): (ast::ExprId, Option<hir::TypeId>),
	) -> Status<hir::ExprId> {
		let mut stmts = vec![];
		for (idx, (&ty, &(patt, pos))) in tys.iter().zip(patts).enumerate() {
			let (local, ety) = match packed {
				Some(args_ty) => (1, args_ty),
				None => (idx as u32, ty),
			};
			let target = hir::Expr {
				kind: ExprKind::LocalRef(local),
				category: ExprCategory::LValueImm,
				pos,
				ety,
			}
			.push(ctx.cre);
			let value = if tys.len() == 1 || packed.is_none() {
				target
			} else {
				hir::Expr {
					kind: ExprKind::Field {
						target,
						idx: idx as u32,
					},
					category: ExprCategory::LValueImm,
					pos,
					ety: ty,
				}
				.push(ctx.cre)
			};
			stmts.extend(LetPattern::low(
				ctx,
				fctx,
				sum,
				patt,
				(value, ty),
				None,
				false,
				pos,
			)?);
		}

		let pos = ctx.src.get(body).pos;
		let mut value = ExprLow::low_as(ctx, fctx, sum, body, ret)?;
		match ret {
			Some(ret) => value = Coerce::to(ctx, sum, ret, value, pos)?,
			None => {
				Coerce::settled_ty(ctx, value);
			}
		}
		let ety = match ret {
			Some(ret) => ret,
			None => ctx.resolve_infer(ctx.cre.get(value).ety),
		};
		hir::Expr {
			kind: ExprKind::Block {
				stmt: ctx.cre.extra(&stmts),
				expr: Some(value),
			},
			category: ExprCategory::RValue,
			pos,
			ety,
		}
		.push_ok(ctx.cre)
	}

	/// The function a closure is that uses nothing of the function around it.
	fn build_fun(
		ctx: &mut Ctx,
		pos: Span,
		(tys, ret, body): (&[hir::TypeId], hir::TypeId, hir::ExprId),
		generic: Option<hir::ItemId>,
		loc: qwc_resolve::LocalScopeManager,
	) -> Status<hir::ExprId> {
		let sid = ctx.sin.sid_core();
		let args: Vec<_> = tys
			.iter()
			.map(|&ty| hir::Thing::NamedType(sid, ty).push(ctx.cre))
			.collect();
		let kind = hir::Type {
			kind: hir::TypeKind::Fun {
				self_kind: None,
				args: ctx.cre.extra(&args),
				ret,
				named: 0,
			},
			layout: hir::Layout::STATIC,
			attr: hir::TypeAttr::empty(),
		}
		.push(ctx.cre);
		let path = Self::path(ctx);
		let item = hir::Item {
			name: None,
			kind: hir::ItemKind::Function {
				kind,
				expr: Some(body),
			},
			path,
			vis: hir::ItemVis::Private,
			attr: hir::ItemAttr::empty(),
		}
		.push(ctx.cre);
		ctx.cre.set_locals(item, loc.finish());
		ctx.cre.set_pos(item.to_any(), pos);
		ctx.cmap.closures.insert(item);
		if let Some(generic) = generic {
			ctx.cmap.generic_items.insert(item, generic);
		}
		ctx
			.cmap
			.closure_items
			.entry(generic)
			.or_default()
			.push(item);

		hir::Expr {
			kind: ExprKind::GlobalRef(item),
			category: ExprCategory::LValueImm,
			pos,
			ety: kind,
		}
		.push_ok(ctx.cre)
	}

	fn path(ctx: &mut Ctx) -> hir::DefPathId {
		hir::DefPath::Closure {
			base: ctx.path,
			idx: ctx.cmap.closures.len() as u32,
		}
		.push(ctx.cre)
	}

	/// The struct, its impl of `Call` and the value of the closure.
	fn build(
		ctx: &mut Ctx,
		sum: &mut Summary,
		pos: Span,
		(args_ty, ret, body): (hir::TypeId, hir::TypeId, hir::ExprId),
		generic: Option<hir::ItemId>,
		captures: Captures,
		loc: qwc_resolve::LocalScopeManager,
	) -> Status<hir::ExprId> {
		// A shader reaches memory only through references that name its address space.
		if ctx
			.dialect
			.contains(qwc_target::DialectOption::SPECIFIED_ADDRESS_SPACES)
		{
			ret_err!(
				sum,
				Message::error(
					X_IS_NOT_AVAILABLE_IN_X_SHADERS.args(&["a closure that is not a `fun` value", "GPU"]),
					Label::new_pos(pos)
				)
			);
		}

		let sid = ctx.sin.sid_core();
		let mut table = loc.finish();
		let this_use = captures.uses.iter().flatten().max().copied();

		// Fields
		let mut fields = vec![];
		let mut values = vec![];
		let mut slots = vec![None; captures.outer.len()];
		for (at, used) in captures.uses.iter().enumerate() {
			let var = &table.vars[captures.first as usize + at];
			let Some(used) = *used else {
				continue;
			};
			let (name, ism) = (var.name, var.ism);
			let mut outer = hir::Expr {
				kind: ExprKind::LocalRef(captures.outer[at]),
				category: ExprCategory::lvalue(ism),
				pos,
				ety: var.ty,
			}
			.push(ctx.cre);
			let ty = Coerce::settled_ty(ctx, outer);

			// A variable that cannot change is copied: nobody can tell.
			let by_value = captures.by_move
				|| used == Use::Take
				|| used == Use::Read && !ism && Captures::is_copy(ctx, ty);
			let uniq = used >= Use::Reborrow;
			let mut kind = ty;
			if used == Use::Reborrow
				&& !by_value
				&& let hir::TypeKind::Ref { kind, ism, .. } = ctx.get(ty).kind
			{
				outer = hir::Expr {
					kind: ExprKind::Deref(outer, false),
					category: ExprCategory::lvalue(ism),
					pos,
					ety: kind,
				}
				.push(ctx.cre);
			} else if !by_value {
				kind = ctx.tin.ty_ref(ctx.cre, ty, uniq, None);
			}
			if !by_value {
				outer = hir::Expr {
					kind: ExprKind::Ref(outer, uniq),
					category: ExprCategory::RValue,
					pos,
					ety: kind,
				}
				.push(ctx.cre);
			}
			let deref = !by_value && used != Use::Reborrow;
			slots[at] = Some((fields.len() as u32, kind, deref));
			fields.push(hir::Thing::NamedType(name, kind).push(ctx.cre));
			values.push(outer);
		}

		// A default method of a generic trait has the parameters of two blocks.
		let types = fields.iter().map(|&id| match *ctx.cre.get(id) {
			hir::Thing::NamedType(_, ty) => ty,
			_ => unreachable!(),
		});
		let is_foreign = |ty| GenericImpl::generic_in(ctx, ty).is_some_and(|of| Some(of) != generic);
		if types.chain([args_ty, ret]).any(is_foreign) {
			ret_err!(
				sum,
				Message::error(CLOSURE_CANNOT_USE_SELF_HERE, Label::new_pos(pos))
			);
		}

		// Type
		let path = Self::path(ctx);
		let template = hir::Type {
			kind: hir::TypeKind::ItemStruct {
				fields: ctx.cre.extra(&fields),
				path,
			},
			layout: hir::Layout::STATIC,
			attr: hir::TypeAttr::empty(),
		}
		.push(ctx.cre);
		// What a block calls its own type is the instance over its own parameters.
		let ty = match generic {
			Some(generic) => {
				ctx.cmap.generic_types.insert(template, generic);
				let args = ctx.cmap.own_args[&generic].clone();
				Specialization::spec_type(ctx, sum, generic, &args, template)
			}
			None => template,
		};
		let recv_of = |ctx: &mut Ctx, this: hir::TypeId| match this_use {
			Some(Use::Take) => this,
			Some(Use::Write | Use::Reborrow) => ctx.tin.ty_ref(ctx.cre, this, true, None),
			_ => ctx.tin.ty_ref(ctx.cre, this, false, None),
		};
		let recv = recv_of(ctx, ty);
		table.vars[0].ty = recv;
		table.vars[0].ism = this_use == Some(Use::Take);

		// Body
		for (id, at) in captures.refs {
			let (idx, kind, deref) = slots[at].unwrap();
			let it = *ctx.cre.get(id);
			let mut target = hir::Expr {
				kind: ExprKind::LocalRef(0),
				category: it.category,
				pos: it.pos,
				ety: recv,
			}
			.push(ctx.cre);
			if recv != ty {
				target = hir::Expr {
					kind: ExprKind::Deref(target, false),
					category: it.category,
					pos: it.pos,
					ety: ty,
				}
				.push(ctx.cre);
			}
			let field = ExprKind::Field { target, idx };
			ctx.cre.get_mut(id).kind = if deref {
				let field = hir::Expr {
					kind: field,
					category: it.category,
					pos: it.pos,
					ety: kind,
				}
				.push(ctx.cre);
				ExprKind::Deref(field, false)
			} else {
				field
			};
		}

		// Impl
		let trait_ty = {
			let call = ctx.lang_trait(sum, hir::LangKey::TraitCall, pos)?;
			let this = ctx.prims.ty_generic_self_type;
			let args = [recv_of(ctx, this).to_any(), args_ty.to_any()];
			let generic = Bounds::block_of(ctx, call).expect("`Call` has type parameters");
			Specialization::spec_type(ctx, sum, generic, &args, call)
		};
		let impl_path = hir::DefPath::Impl {
			base: ctx.type_path(trait_ty).unwrap(),
			spec: path,
		}
		.push(ctx.cre);
		let args = [hir::Thing::NamedType(sid, args_ty).push(ctx.cre)];
		let kind = hir::Type {
			kind: hir::TypeKind::Fun {
				self_kind: Some(recv),
				args: ctx.cre.extra(&args),
				ret,
				named: 0,
			},
			layout: hir::Layout::STATIC,
			attr: hir::TypeAttr::empty(),
		}
		.push(ctx.cre);
		let name = ctx.sin.sid_call();
		let method = hir::Item {
			name: Some(name),
			kind: hir::ItemKind::Function {
				kind,
				expr: Some(body),
			},
			path: hir::DefPath::Path {
				base: impl_path,
				name,
			}
			.push(ctx.cre),
			vis: hir::ItemVis::Private,
			attr: hir::ItemAttr::ReturnsHeld,
		}
		.push(ctx.cre);
		ctx.cre.set_locals(method, table);
		ctx.cre.set_pos(method.to_any(), pos);

		let output = Bounds::assoc_names(ctx, trait_ty)
			.into_iter()
			.map(|name| hir::Thing::NamedType(name, ret).push(ctx.cre))
			.collect::<Vec<_>>();
		let item = |ctx: &mut Ctx, kind, path| {
			hir::Item {
				name: None,
				kind,
				path,
				vis: hir::ItemVis::Private,
				attr: hir::ItemAttr::empty(),
			}
			.push(ctx.cre)
		};
		let impl_kind = hir::ItemKind::Impl {
			type_ty: ty,
			trait_ty: Some(trait_ty),
			methods: ctx.cre.extra(&[method]),
			types: ctx.cre.extra(&output),
		};
		let impl_item = item(ctx, impl_kind, impl_path);
		let using = item(ctx, hir::ItemKind::Using { kind: template }, path);
		ctx.cmap.derived_impls.push(impl_item);
		ctx.cmap.closures.insert(impl_item);

		if let Some(generic) = generic {
			ctx.cmap.generic_items.insert(method, generic);
		}
		ctx
			.cmap
			.closure_items
			.entry(generic)
			.or_default()
			.extend([using, impl_item]);

		// Value
		hir::Expr {
			kind: ExprKind::CombinatedInit {
				kind: ty,
				fields: ctx.cre.extra(&values),
			},
			category: ExprCategory::RValue,
			pos,
			ety: ty,
		}
		.push_ok(ctx.cre)
	}
}
