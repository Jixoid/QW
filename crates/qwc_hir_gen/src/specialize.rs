// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use itertools::{Itertools, izip};
use qwc_diagnostic::{Label, Message, Status, Summary, msg::*, ret_err};
use qwc_comptime::Evaluator;
use qwc_hir::{self as hir, Layout, PushOkApi, TypeAttr};
use qwc_ast as ast;

use crate::{
	Ctx, ExprLow, FunCtx, TypeLow,
	infer_lit::{PendingFloatLit, PendingIntLit},
	type_p::TypeMatch,
};


macro_rules! convert {
	($ctx:ident, $rng:ident, $i:expr, $o:expr $(,)?) => {{
		let vec = $ctx.extra_get($rng).map($i).collect_vec();

		let vec = vec.iter().map($o).collect_vec();

		$ctx.cre.extra(&vec)
	}};
}


pub struct Specialization<'a> {
	generic: hir::ItemId,
	args: &'a [hir::AnyId],
}

impl<'a> Specialization<'a> {
	pub fn spec_type(
		ctx: &mut Ctx,
		sum: &mut Summary,
		expected: &[hir::ThingId],
		received: &[ast::AnyId],
		generic: hir::ItemId,
		kind: hir::TypeId,
	) -> Status<hir::TypeId> {
		assert_eq!(expected.len(), received.len());

		let mut args = vec![];

		for (&exp_id, &rec_id) in izip!(expected, received) {
			let expected_thing = *ctx.get(exp_id);
			let is_expected_type = match expected_thing {
				hir::Thing::Name(_) => true,
				hir::Thing::NamedType(_, ty) => ty == ctx.prims.ty_type,
				_ => unreachable!(),
			};

			match (is_expected_type, rec_id.kind()) {
				(true, ast::id::NodeKind::Type) => {
					let id = ast::TypeId::from_any(rec_id);
					let id = TypeLow::low(ctx, sum, id)?;
					args.push(id.to_any());
				}

				(true, ast::id::NodeKind::Expr) => {
					let id = ast::ExprId::from_any(rec_id);
					ret_err!(
						sum,
						Message::error(
							EXPECTED_BUT_FOUND.args(&["type", "expr"]),
							Label::new_pos(ctx.src.get(id).pos)
						)
					);
				}

				(false, ast::id::NodeKind::Type) => {
					let id = ast::TypeId::from_any(rec_id);
					ret_err!(
						sum,
						Message::error(
							EXPECTED_BUT_FOUND.args(&["expr", "type"]),
							Label::new_pos(ctx.src.get(id).pos)
						)
					);
				}

				(false, ast::id::NodeKind::Expr) => {
					let hir::Thing::NamedType(_, expected_ty) = expected_thing else {
						unreachable!()
					};
					let id = ast::ExprId::from_any(rec_id);
					let pos = ctx.src.get(id).pos;
					let fctx = FunCtx::new_const(pos);
					let expr = ExprLow::low(ctx, &fctx, sum, id)?;
					let expr_ty = ctx.cre.get(expr).ety;
					TypeMatch::matches(ctx, sum, expected_ty, expr_ty, ctx.cre.get(expr).pos, None)?;
					args.push(expr.to_any());
				}

				_ => unreachable!(),
			}
		}

		let id = Specialization {
			generic,
			args: &args,
		}
		.sub_spec_type(ctx, sum, kind);

		Status::Success(id)
	}

	pub fn spec_expr(
		ctx: &mut Ctx,
		sum: &mut Summary,
		fctx: &FunCtx,
		expected: &[hir::ThingId],
		received: &[ast::AnyId],
		generic: hir::ItemId,
		expr: hir::ExprId,
	) -> Status<hir::ExprId> {
		assert_eq!(expected.len(), received.len());

		let mut args = vec![];

		for (&exp_id, &rec_id) in izip!(expected, received) {
			let expected_thing = *ctx.get(exp_id);
			let is_expected_type = match expected_thing {
				hir::Thing::Name(_) => true,
				hir::Thing::NamedType(_, ty) => ty == ctx.prims.ty_type,
				_ => unreachable!(),
			};

			match (is_expected_type, rec_id.kind()) {
				(true, ast::id::NodeKind::Type) => {
					let id = ast::TypeId::from_any(rec_id);
					let ty = TypeLow::low(ctx, sum, id)?;
					args.push(ty.to_any());
				}

				(true, ast::id::NodeKind::Expr) => {
					let id = ast::ExprId::from_any(rec_id);
					let pos = ctx.src.get(id).pos;
					ret_err!(
						sum,
						Message::error(
							EXPECTED_BUT_FOUND.args(&["type", "expr"]),
							Label::new_pos(pos)
						)
					);
				}

				(false, ast::id::NodeKind::Type) => {
					let id = ast::TypeId::from_any(rec_id);
					let pos = ctx.src.get(id).pos;
					ret_err!(
						sum,
						Message::error(
							EXPECTED_BUT_FOUND.args(&["expr", "type"]),
							Label::new_pos(pos)
						)
					);
				}

				(false, ast::id::NodeKind::Expr) => {
					let hir::Thing::NamedType(_, expected_ty) = expected_thing else {
						unreachable!()
					};
					let id = ast::ExprId::from_any(rec_id);
					let expr = ExprLow::low(ctx, fctx, sum, id)?;
					let expr_ty = ctx.cre.get(expr).ety;
					TypeMatch::matches(ctx, sum, expected_ty, expr_ty, ctx.cre.get(expr).pos, None)?;
					args.push(expr.to_any());
				}

				_ => unreachable!(),
			}
		}

		let id = Specialization {
			generic,
			args: &args,
		}
		.sub_spec_expr(ctx, sum, expr);

		Status::Success(id)
	}


	fn sub_spec_type(&self, ctx: &mut Ctx, sum: &mut Summary, id: hir::TypeId) -> hir::TypeId {
		// Literal types resolved so far are used directly; unresolved ones stay shared with the
		// generic body and are fixed in place by zonking.
		let id = ctx.resolve_infer(id);
		let it = *ctx.get(id);

		match it.kind {
			hir::TypeKind::GenericType { generic, idx } => {
				if generic == self.generic {
					return hir::TypeId::from_any(self.args[idx as usize]);
				} else {
					return id;
				}
			}

			hir::TypeKind::GenericSelfType
			| hir::TypeKind::Unit
			| hir::TypeKind::Never
			| hir::TypeKind::Bool
			| hir::TypeKind::Char
			| hir::TypeKind::Str
			| hir::TypeKind::Int(..)
			| hir::TypeKind::ArchInt(..)
			| hir::TypeKind::Float(..)
			| hir::TypeKind::InferInt(..)
			| hir::TypeKind::InferFloat(..)
			| hir::TypeKind::GenericRaw { .. }
			| hir::TypeKind::ItemIface { .. }
			| hir::TypeKind::Error => return id,

			_ => {}
		}

		let key = (id, self.args.to_vec());
		if let Some(&cached) = ctx.cmap.cache_generic_type.get(&key) {
			return cached;
		}

		// Nominal types are identified by their declaration, not their structure.
		if let Some(path) = it.kind.path() {
			let res = self.sub_spec_nominal(ctx, sum, id, path);
			ctx.cmap.cache_generic_type.insert(key, res);
			return res;
		}

		let id = match it.kind {
			hir::TypeKind::Struct(rng) => {
				let rng = convert!(
					ctx,
					rng,
					|id| {
						if let hir::Thing::NamedType(name, kind) = *ctx.get(id) {
							(name, kind)
						} else {
							unreachable!()
						}
					},
					|&(name, kind)| {
						hir::Thing::NamedType(name, self.sub_spec_type(ctx, sum, kind)).push(ctx.cre)
					},
				);

				hir::Type {
					kind: hir::TypeKind::Struct(rng),
					layout: hir::Layout::STATIC,
					attr: TypeAttr::empty(),
				}
				.push(ctx.cre)
			}

			hir::TypeKind::Tuple(rng) => {
				let rng = convert!(ctx, rng, |id| id, |&id| self.sub_spec_type(ctx, sum, id));

				hir::Type {
					kind: hir::TypeKind::Tuple(rng),
					layout: hir::Layout::STATIC,
					attr: TypeAttr::empty(),
				}
				.push(ctx.cre)
			}

			hir::TypeKind::Ref {
				kind,
				ism,
				addrspace,
			} => {
				let kind = self.sub_spec_type(ctx, sum, kind);
				let addr = addrspace.map(|id| self.sub_spec_expr(ctx, sum, id));

				ctx.tin.ty_ref(ctx.cre, kind, ism, addr)
			}

			hir::TypeKind::Ptr {
				kind,
				ism,
				addrspace,
			} => {
				let kind = self.sub_spec_type(ctx, sum, kind);
				let addr = addrspace.map(|id| self.sub_spec_expr(ctx, sum, id));

				ctx.tin.ty_ptr(ctx.cre, kind, ism, addr)
			}

			hir::TypeKind::Meta(kind) => {
				let kind = self.sub_spec_type(ctx, sum, kind);

				ctx.tin.ty_meta(ctx.cre, kind)
			}

			hir::TypeKind::Vector(kind, ext) => {
				let kind = self.sub_spec_type(ctx, sum, kind);
				let ext = self.sub_spec_expr(ctx, sum, ext);

				hir::Type {
					kind: hir::TypeKind::Vector(kind, ext),
					layout: it.layout,
					attr: it.attr,
				}
				.push(ctx.cre)
			}

			hir::TypeKind::VScale(kind) => {
				let kind = self.sub_spec_type(ctx, sum, kind);

				ctx.tin.ty_vscale(ctx.cre, kind)
			}

			hir::TypeKind::Range(kind) => {
				let kind = self.sub_spec_type(ctx, sum, kind);

				ctx.tin.ty_range(ctx.cre, kind)
			}

			hir::TypeKind::TraitFrom { trait_ty, hidden } => {
				let trait_ty = self.sub_spec_type(ctx, sum, trait_ty);
				let hidden = self.sub_spec_type(ctx, sum, hidden);

				ctx.tin.ty_trait_from(ctx.cre, hidden, trait_ty)
			}

			hir::TypeKind::Option(kind) => {
				let kind = self.sub_spec_type(ctx, sum, kind);

				ctx.tin.ty_option(ctx.cre, ctx.ideps, kind)
			}

			hir::TypeKind::Result { sub, err } => {
				let sub = self.sub_spec_type(ctx, sum, sub);
				let err = self.sub_spec_type(ctx, sum, err);

				ctx.tin.ty_result(ctx.cre, ctx.ideps, sub, err)
			}

			hir::TypeKind::Slice(kind) => {
				let kind = self.sub_spec_type(ctx, sum, kind);

				ctx.tin.ty_slice(ctx.cre, kind)
			}

			hir::TypeKind::Array(kind, ext) => {
				let kind = self.sub_spec_type(ctx, sum, kind);
				let ext = self.sub_spec_expr(ctx, sum, ext);

				hir::Type {
					kind: hir::TypeKind::Array(kind, ext),
					layout: Layout::STATIC,
					attr: TypeAttr::empty(),
				}
				.push(ctx.cre)
			}

			hir::TypeKind::Fun {
				self_kind,
				args,
				ret,
			} => {
				let args = convert!(
					ctx,
					args,
					|id| {
						if let hir::Thing::NamedType(name, kind) = *ctx.get(id) {
							(name, kind)
						} else {
							unreachable!()
						}
					},
					|&(name, kind)| {
						hir::Thing::NamedType(name, self.sub_spec_type(ctx, sum, kind)).push(ctx.cre)
					},
				);

				let self_kind = self_kind.map(|ty| self.sub_spec_type(ctx, sum, ty));
				hir::Type {
					kind: hir::TypeKind::Fun {
						self_kind,
						args,
						ret: self.sub_spec_type(ctx, sum, ret),
					},
					layout: Layout::DSAT,
					attr: TypeAttr::empty(),
				}
				.push(ctx.cre)
			}

			hir::TypeKind::AssociatedType { trait_ty, idx } => {
				let trait_ty = self.sub_spec_type(ctx, sum, trait_ty);
				hir::Type {
					kind: hir::TypeKind::AssociatedType { trait_ty, idx },
					layout: it.layout,
					attr: it.attr,
				}
				.push(ctx.cre)
			}

			_ => todo!("{it:#?}"),
		};

		ctx.cmap.cache_generic_type.insert(key, id);
		id
	}

	fn sub_spec_nominal(
		&self,
		ctx: &mut Ctx,
		sum: &mut Summary,
		id: hir::TypeId,
		path: hir::DefPathId,
	) -> hir::TypeId {
		if let Some(spec) = ctx.spec_of_path(path) {
			let hir::SpecOrigin::Type(template) = spec.origin else {
				unreachable!("a type's specialization path must originate from a type")
			};

			let args = self.sub_spec_args(ctx, sum, &spec.args);
			if args == spec.args {
				return id;
			}

			return Specialization {
				generic: spec.generic,
				args: &args,
			}
			.sub_spec_type(ctx, sum, template);
		}

		if self.owns_type(ctx, id) {
			return self.instantiate_nominal(ctx, sum, id, path);
		}

		id
	}

	fn owns_type(&self, ctx: &Ctx, ty: hir::TypeId) -> bool {
		let hir::ItemKind::GenericNS { rng, .. } = ctx.get(self.generic).kind else {
			return false;
		};

		ctx.extra_get(rng).any(|item| {
			let hir::ItemKind::Using { kind } = ctx.get(item).kind else {
				return false;
			};
			match ctx.get(kind).kind {
				hir::TypeKind::GenericRaw { kind, .. } => kind == ty,
				_ => kind == ty,
			}
		})
	}

	fn instantiate_nominal(
		&self,
		ctx: &mut Ctx,
		sum: &mut Summary,
		template: hir::TypeId,
		path: hir::DefPathId,
	) -> hir::TypeId {
		let it = *ctx.get(template);

		let inst = hir::Type {
			kind: hir::TypeKind::Error,
			layout: it.layout,
			attr: it.attr,
		}
		.push(ctx.cre);
		ctx
			.cmap
			.cache_generic_type
			.insert((template, self.args.to_vec()), inst);

		let things = |this: &Self, ctx: &mut Ctx, sum: &mut Summary, rng: hir::ThingRng| {
			let ids = ctx.extra_get(rng).collect_vec();
			let ids = ids
				.into_iter()
				.map(|id| {
					match *ctx.get(id) {
						hir::Thing::NamedType(name, kind) => {
							hir::Thing::NamedType(name, this.sub_spec_type(ctx, sum, kind))
						}
						thing => thing,
					}
					.push(ctx.cre)
				})
				.collect_vec();
			ctx.cre.extra(&ids)
		};

		use hir::TypeKind as K;
		let kind = match it.kind {
			K::ItemStruct { fields, path } => K::ItemStruct {
				fields: things(self, ctx, sum, fields),
				path,
			},
			K::ItemTuple { fields, path } => K::ItemTuple {
				fields: convert!(ctx, fields, |id| id, |&id| self.sub_spec_type(ctx, sum, id)),
				path,
			},
			K::ItemTrait {
				methods,
				types,
				reqs,
				path,
			} => K::ItemTrait {
				methods: things(self, ctx, sum, methods),
				types: things(self, ctx, sum, types),
				reqs: convert!(ctx, reqs, |id| id, |&id| self.sub_spec_type(ctx, sum, id)),
				path,
			},
			K::ItemIface { methods, path } => K::ItemIface {
				methods: things(self, ctx, sum, methods),
				path,
			},
			K::ItemEnum { repr, values, path } => K::ItemEnum {
				repr: self.sub_spec_type(ctx, sum, repr),
				values,
				path,
			},
			K::ItemFlag { repr, values, path } => K::ItemFlag {
				repr: self.sub_spec_type(ctx, sum, repr),
				values,
				path,
			},
			_ => unreachable!("not a nominal type: {it:#?}"),
		};

		let spec_path = self.spec_path(ctx, sum, path, hir::SpecOrigin::Type(template));
		ctx.cre.get_mut(inst).kind = kind.with_path(spec_path).unwrap();

		inst
	}

	fn spec_path(
		&self,
		ctx: &mut Ctx,
		sum: &mut Summary,
		base: hir::DefPathId,
		origin: hir::SpecOrigin,
	) -> hir::DefPathId {
		let key = self.args_hash(ctx, sum);
		let args = ctx.cre.extra_any(self.args);
		hir::DefPath::Spec {
			base,
			generic: self.generic,
			origin,
			args,
			key,
		}
		.push(ctx.cre)
	}

	fn sub_spec_exprs(&self, ctx: &mut Ctx, sum: &mut Summary, rng: hir::ExprRng) -> hir::ExprRng {
		let ids = ctx.extra_get(rng).collect_vec();
		let ids = ids
			.into_iter()
			.map(|id| self.sub_spec_expr(ctx, sum, id))
			.collect_vec();
		ctx.cre.extra(&ids)
	}

	fn sub_spec_expr(&self, ctx: &mut Ctx, sum: &mut Summary, id: hir::ExprId) -> hir::ExprId {
		let key = (id, self.args.to_vec());
		if let Some(&cached) = ctx.cmap.cache_generic_expr.get(&key) {
			return cached;
		}

		let it = *ctx.get(id);

		if let hir::ExprKind::GenericExpr { generic, idx } = it.kind
			&& generic == self.generic
		{
			return hir::ExprId::from_any(self.args[idx as usize]);
		}

		macro_rules! e {
			($id:expr) => {
				self.sub_spec_expr(ctx, sum, $id)
			};
		}
		macro_rules! t {
			($id:expr) => {
				self.sub_spec_type(ctx, sum, $id)
			};
		}
		macro_rules! r {
			($rng:expr) => {
				self.sub_spec_exprs(ctx, sum, $rng)
			};
		}

		use hir::ExprKind as K;

		let kind = match it.kind {
			K::GenericExpr { generic, idx } => K::GenericExpr { generic, idx },
			K::GenericRaw { generic, kind } => K::GenericRaw {
				generic,
				kind: e!(kind),
			},
			K::Error => K::Error,

			K::Const(hir::Const::Array(ty, rng)) => K::Const(hir::Const::Array(t!(ty), r!(rng))),
			K::Const(c) => K::Const(c),

			K::Ref(x, ism) => K::Ref(e!(x), ism),
			K::Deref(x) => K::Deref(e!(x)),

			K::GlobalRef(item) => K::GlobalRef(self.sub_spec_item(ctx, sum, item)),
			K::LocalRef(idx) => K::LocalRef(idx),

			K::Let { local, init } => K::Let {
				local,
				init: e!(init),
			},
			K::Block { stmt, expr } => K::Block {
				stmt: r!(stmt),
				expr: expr.map(|x| e!(x)),
			},

			K::TypeOf { kind } => K::TypeOf { kind: t!(kind) },
			K::SizeOf(ty) => K::SizeOf(t!(ty)),
			K::AlignOf(ty) => K::AlignOf(t!(ty)),

			K::Assign { lhs, rhs } => K::Assign {
				lhs: e!(lhs),
				rhs: e!(rhs),
			},

			K::Loop { blok, elsb } => K::Loop {
				blok: e!(blok),
				elsb: elsb.map(|x| e!(x)),
			},
			K::Return(x) => K::Return(e!(x)),
			K::Break(x) => K::Break(x.map(|x| e!(x))),
			K::Continue => K::Continue,

			K::If { cond, then, elsb } => K::If {
				cond: e!(cond),
				then: e!(then),
				elsb: elsb.map(|x| e!(x)),
			},

			K::Call { callee, args } => K::Call {
				callee: e!(callee),
				args: r!(args),
			},
			K::BoundSelfMethod { callee, this } => K::BoundSelfMethod {
				callee: e!(callee),
				this: e!(this),
			},
			K::BoundIfaceMethod {
				this,
				iface_ty,
				method_idx,
				fn_ty,
			} => K::BoundIfaceMethod {
				this: e!(this),
				iface_ty: t!(iface_ty),
				method_idx,
				fn_ty: t!(fn_ty),
			},
			K::IfaceCall {
				this,
				iface_ty,
				method_idx,
				fn_ty,
				args,
			} => K::IfaceCall {
				this: e!(this),
				iface_ty: t!(iface_ty),
				method_idx,
				fn_ty: t!(fn_ty),
				args: r!(args),
			},
			K::BoundBuiltinMethod {
				this,
				method,
				ret_ty,
			} => K::BoundBuiltinMethod {
				this: e!(this),
				method,
				ret_ty: t!(ret_ty),
			},
			K::FatPtrLen(x) => K::FatPtrLen(e!(x)),
			K::FatPtrData(x) => K::FatPtrData(e!(x)),
			K::StrAsBytes(x) => K::StrAsBytes(e!(x)),
			K::BoundBuiltinStatic {
				ret_ty,
				elem_ty,
				ism,
			} => K::BoundBuiltinStatic {
				ret_ty: t!(ret_ty),
				elem_ty: t!(elem_ty),
				ism,
			},
			K::SliceFromRaw { ptr, len } => K::SliceFromRaw {
				ptr: e!(ptr),
				len: e!(len),
			},

			K::Field { target, idx } => K::Field {
				target: e!(target),
				idx,
			},
			K::Index { target, index } => K::Index {
				target: e!(target),
				index: e!(index),
			},
			K::CombinatedInit { kind, fields } => K::CombinatedInit {
				kind: t!(kind),
				fields: r!(fields),
			},

			K::IntArithmetic { op, flg, lhs, rhs } => K::IntArithmetic {
				op,
				flg,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::AssignIntArithmetic { op, flg, lhs, rhs } => K::AssignIntArithmetic {
				op,
				flg,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::IntCondition { op, lhs, rhs } => K::IntCondition {
				op,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::IntLogic { op, lhs, rhs } => K::IntLogic {
				op,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::AssignIntLogic { op, lhs, rhs } => K::AssignIntLogic {
				op,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::IntNeg(x) => K::IntNeg(e!(x)),
			K::IntNot(x) => K::IntNot(e!(x)),
			K::IntAbs(x) => K::IntAbs(e!(x)),
			K::IntMin(a, b) => K::IntMin(e!(a), e!(b)),
			K::IntMax(a, b) => K::IntMax(e!(a), e!(b)),

			K::FloatArithmetic { op, lhs, rhs } => K::FloatArithmetic {
				op,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::AssignFloatArithmetic { op, lhs, rhs } => K::AssignFloatArithmetic {
				op,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::FloatCondition { op, lhs, rhs } => K::FloatCondition {
				op,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::FloatNeg(x) => K::FloatNeg(e!(x)),
			K::FloatAbs(x) => K::FloatAbs(e!(x)),
			K::FloatSqrt(x) => K::FloatSqrt(e!(x)),
			K::FloatMin(a, b) => K::FloatMin(e!(a), e!(b)),
			K::FloatMax(a, b) => K::FloatMax(e!(a), e!(b)),

			K::BoolCondition { op, lhs, rhs } => K::BoolCondition {
				op,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::BoolLogic { op, lhs, rhs } => K::BoolLogic {
				op,
				lhs: e!(lhs),
				rhs: e!(rhs),
			},
			K::BoolNot(x) => K::BoolNot(e!(x)),

			K::IntCast(x) => K::IntCast(e!(x)),
			K::FloatCast(x) => K::FloatCast(e!(x)),
			K::IntToFloatCast(x) => K::IntToFloatCast(e!(x)),
			K::FloatToIntCast(x) => K::FloatToIntCast(e!(x)),

			K::CastToIfaceRef {
				ref_of_expr,
				ref_of_type,
				target_iface,
			} => K::CastToIfaceRef {
				ref_of_expr: e!(ref_of_expr),
				ref_of_type: t!(ref_of_type),
				target_iface: t!(target_iface),
			},
			K::CastToTrait { expr, target_trait } => K::CastToTrait {
				expr: e!(expr),
				target_trait: t!(target_trait),
			},
			K::CastToPtr { expr } => K::CastToPtr { expr: e!(expr) },
		};

		let new_id = hir::Expr {
			kind,
			category: it.category,
			pos: it.pos,
			ety: t!(it.ety),
		}
		.push(ctx.cre);

		if let hir::ExprKind::Const(_) = it.kind {
			match ctx.get(it.ety).kind {
				hir::TypeKind::InferInt(_) => {
					ctx
						.cmap
						.lit_infer
						.borrow_mut()
						.int_lits
						.push(PendingIntLit {
							expr_id: new_id,
							span: it.pos,
						})
				}
				hir::TypeKind::InferFloat(_) => {
					ctx
						.cmap
						.lit_infer
						.borrow_mut()
						.float_lits
						.push(PendingFloatLit {
							expr_id: new_id,
							span: it.pos,
						})
				}
				_ => {}
			}
		}

		ctx.cmap.cache_generic_expr.insert(key, new_id);
		new_id
	}

	fn owns(&self, ctx: &Ctx, item: hir::ItemId) -> bool {
		let hir::ItemKind::GenericNS { rng, .. } = ctx.get(self.generic).kind else {
			return false;
		};
		ctx.extra_get(rng).any(|id| id == item)
	}

	fn sub_spec_item(&self, ctx: &mut Ctx, sum: &mut Summary, id: hir::ItemId) -> hir::ItemId {
		let key = (id, self.args.to_vec());
		if let Some(&cached) = ctx.cmap.cache_generic_item.get(&key) {
			return cached;
		}

		if !self.owns(ctx, id) {
			if let Some(spec) = ctx.spec_of_path(ctx.get(id).path) {
				let hir::SpecOrigin::Item(origin) = spec.origin else {
					unreachable!("an item's specialization path must originate from an item")
				};

				let args = self.sub_spec_args(ctx, sum, &spec.args);
				if args != spec.args {
					return Specialization {
						generic: spec.generic,
						args: &args,
					}
					.sub_spec_item(ctx, sum, origin);
				}
			}

			return id;
		}

		let it = *ctx.get(id);

		let new_id = match it.kind {
			hir::ItemKind::Function { kind, expr } => {
				let path = self.spec_path(ctx, sum, it.path, hir::SpecOrigin::Item(id));

				let kind = self.sub_spec_type(ctx, sum, kind);

				// Every crate emits its own private copy of an instance.
				let mut attr = it.attr;
				attr.remove(hir::ItemAttr::Entry);

				let new_id = hir::Item {
					kind: hir::ItemKind::Function { kind, expr: None },
					name: it.name,
					path,
					vis: hir::ItemVis::Private,
					attr,
				}
				.push(ctx.cre);
				ctx
					.cmap
					.cache_generic_item
					.insert((id, self.args.to_vec()), new_id);

				let expr = expr.map(|x| self.sub_spec_expr(ctx, sum, x));
				if let hir::ItemKind::Function { expr: slot, .. } = &mut ctx.cre.get_mut(new_id).kind {
					*slot = expr;
				}

				return new_id;
			}

			_ => todo!("{it:#?}"),
		};

		#[allow(unreachable_code)]
		{
			ctx.cmap.cache_generic_item.insert(key, new_id);
			new_id
		}
	}

	fn sub_spec_args(
		&self,
		ctx: &mut Ctx,
		sum: &mut Summary,
		args: &[hir::AnyId],
	) -> Vec<hir::AnyId> {
		args
			.iter()
			.map(|&arg| match arg.kind() {
				hir::id::NodeKind::Type => self
					.sub_spec_type(ctx, sum, hir::TypeId::from_any(arg))
					.to_any(),
				hir::id::NodeKind::Expr => self
					.sub_spec_expr(ctx, sum, hir::ExprId::from_any(arg))
					.to_any(),
				_ => arg,
			})
			.collect()
	}

	fn args_hash(&self, ctx: &mut Ctx, sum: &mut Summary) -> u64 {
		let key = args_key(ctx, sum, self.args);

		key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
			(h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3)
		})
	}
}


fn type_key(ctx: &mut Ctx, sum: &mut Summary, ty: hir::TypeId) -> String {
	let ty = ctx.resolve_infer(ty);

	if let Some(spec) = ctx.spec_of_type(ty) {
		let path = ctx.get(ty).kind.path().unwrap();
		let base = ctx.base_path(path);
		return format!(
			"{}<{}>",
			ctx.poit_path(base),
			args_key(ctx, sum, &spec.args)
		);
	}

	use hir::TypeKind as K;
	match ctx.get(ty).kind {
		K::Ref { kind, ism, .. } => {
			format!(
				"&{}{}",
				if ism { "mut " } else { "" },
				type_key(ctx, sum, kind)
			)
		}
		K::Ptr { kind, ism, .. } => {
			format!(
				"^{}{}",
				if ism { "mut " } else { "" },
				type_key(ctx, sum, kind)
			)
		}
		K::Slice(kind) => format!("[{}]", type_key(ctx, sum, kind)),
		K::Array(kind, ext) => format!("[{};{}]", type_key(ctx, sum, kind), expr_key(ctx, ext)),
		K::Vector(kind, ext) => format!("[{}*{}]", type_key(ctx, sum, kind), expr_key(ctx, ext)),
		K::VScale(kind) => format!("[{}*]", type_key(ctx, sum, kind)),
		K::Option(kind) => format!("?{}", type_key(ctx, sum, kind)),
		K::Result { sub, err } => {
			format!("<{}!{}>", type_key(ctx, sum, sub), type_key(ctx, sum, err))
		}
		K::Tuple(rng) => {
			let parts = ctx.extra_get(rng).collect_vec();
			let parts = parts.into_iter().map(|t| type_key(ctx, sum, t)).join(",");
			format!("({parts})")
		}
		kind => match kind.path() {
			Some(path) => ctx.poit_path(path).to_string(),
			None => ctx.type_name(sum, ty),
		},
	}
}

fn args_key(ctx: &mut Ctx, sum: &mut Summary, args: &[hir::AnyId]) -> String {
	args
		.iter()
		.map(|&arg| match arg.kind() {
			hir::id::NodeKind::Type => type_key(ctx, sum, hir::TypeId::from_any(arg)),
			hir::id::NodeKind::Expr => expr_key(ctx, hir::ExprId::from_any(arg)),
			_ => unreachable!(),
		})
		.join(",")
}

fn expr_key(ctx: &Ctx, id: hir::ExprId) -> String {
	match const_arg(ctx, id) {
		Some(c) => format!("{c:?}"),
		None => format!("{id:?}"),
	}
}

pub(crate) fn const_arg(ctx: &Ctx, id: hir::ExprId) -> Option<hir::Const> {
	let mut scratch = Summary::new();
	match Evaluator::new(ctx.get_krate(id.cid())).eval(&mut scratch, id) {
		Status::Success(c) => Some(c),
		Status::Fail => None,
	}
}
