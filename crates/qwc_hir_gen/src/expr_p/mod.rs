// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::{
	Applicability, Label, Message, Span, Status, Suggestion, Summary,
	msg::{
		GENERIC_X_REQUIRES_TYPE_ARGUMENTS, LET_ONLY_BETWEEN_AND, PROPERTY_IS_NOT_A_PLACE,
		USE_TURBOFISH_FOR_TYPE_ARGUMENTS, REST_ONLY_ONCE_INSIDE_A_LIST, WILDCARD_OUTSIDE_PATTERN,
		X_IS_NOT_A_VALUE_HERE, X_IS_NOT_SUPPORTED_YET,
	},
	ret_err,
};
use qwc_ast as ast;
use qwc_hir::{self as hir, PushOkApi};

use crate::{Ctx, FunCtx, Specialization};

macro_rules! err_bypass {
  ($ctx:expr, $pos:expr, $($id:expr),+) => {
    $(
      if $ctx.cre.get($id).ety == $ctx.prims.ty_error {
        return Success(hir::Expr {
          kind: hir::ExprKind::Error,
          category: hir::ExprCategory::RValue,
          pos: $pos,
          ety: $ctx.prims.ty_error,
        }.push($ctx.cre));
      }
    )+
  };
}

mod block_p;
mod cast_p;
mod closure_p;
mod coerce_p;
mod cond_p;
mod condition_p;
mod const_p;
mod cover_p;
mod helper;
mod let_p;
mod list_p;
mod loop_p;
mod match_p;
mod named_p;
mod op_unary_p;
pub(crate) mod operator_p;
mod pattern_p;
mod prop_p;
mod resolve_p;
mod route_p;
mod scope_p;
mod spec_p;
mod try_p;
mod variant_p;

pub use coerce_p::Coerce;
pub use closure_p::{ClosureLow, Want};
pub use variant_p::VariantLow;


/// How a place read through a trait was built; see `CacheMap::imm_places`.
#[derive(Clone)]
pub enum ImmPlace {
	Index {
		target: hir::ExprId,
		args: Vec<hir::ExprId>,
		pos: Span,
	},
	Deref {
		val: hir::ExprId,
		pos: Span,
	},
}

impl ImmPlace {
	/// `place` as a mutable place: built again through `IndexMut` or `DerefMut` over a mutable
	/// base, or a field or element of one; `None` if it cannot be.
	pub fn to_mut(
		ctx: &mut Ctx,
		sum: &mut Summary,
		place: hir::ExprId,
	) -> Status<Option<hir::ExprId>> {
		let it = *ctx.cre.get(place);
		if it.category == hir::ExprCategory::LValueMut {
			return Status::Success(Some(place));
		}
		if let Some(imm) = ctx.cmap.imm_places.get(&place).cloned() {
			return match imm {
				ImmPlace::Index { target, args, pos } => {
					let target = Self::base_mut(ctx, sum, target)?;
					operator_p::index_place(ctx, sum, target, &args, true, pos).map(Some)
				}
				ImmPlace::Deref { val, pos } => {
					let val = Self::base_mut(ctx, sum, val)?;
					op_unary_p::deref_place(ctx, sum, val, true, pos).map(Some)
				}
			};
		}
		let rebuilt = match it.kind {
			hir::ExprKind::Field { target, idx } => {
				Self::to_mut(ctx, sum, target)?.map(|target| hir::ExprKind::Field { target, idx })
			}
			hir::ExprKind::Index {
				target,
				index,
				volatile,
				checked,
			} => {
				let target_ty = ctx.resolve_infer(ctx.cre.get(target).ety);
				if matches!(ctx.get(target_ty).kind, hir::TypeKind::Array(..)) {
					Self::to_mut(ctx, sum, target)?.map(|target| hir::ExprKind::Index {
						target,
						index,
						volatile,
						checked,
					})
				} else {
					None
				}
			}
			_ => None,
		};
		Status::Success(rebuilt.map(|kind| {
			hir::Expr {
				kind,
				category: hir::ExprCategory::LValueMut,
				..it
			}
			.push(ctx.cre)
		}))
	}

	/// The base of a rebuilt place: mutable when it is a place, else as it is.
	fn base_mut(ctx: &mut Ctx, sum: &mut Summary, base: hir::ExprId) -> Status<hir::ExprId> {
		if ctx.cre.get(base).category == hir::ExprCategory::RValue {
			return Status::Success(base);
		}
		Status::Success(Self::to_mut(ctx, sum, base)?.unwrap_or(base))
	}
}


pub struct ExprLow;

impl ExprLow {
	pub fn low(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		id: ast::ExprId,
	) -> Status<hir::ExprId> {
		Self::low_as(ctx, fctx, sum, id, None)
	}

	/// Reports a function without an address used as a value: a built-in one, or any on a target
	/// without function pointers.
	fn check_fun_value(ctx: &Ctx, sum: &mut Summary, id: hir::ExprId) -> Status<()> {
		let it = ctx.cre.get(id);
		if !matches!(ctx.get(it.ety).kind, hir::TypeKind::Fun { .. }) {
			return Status::Success(());
		}
		let built_in = match it.kind {
			hir::ExprKind::GlobalRef(item) => {
				matches!(
					ctx.get(item).kind,
					hir::ItemKind::Function { expr: None, .. }
				) && !ctx.get(item).attr.is_bare_mangling()
			}
			_ => false,
		};
		if built_in
			|| ctx
				.dialect
				.contains(qwc_target::DialectOption::DENY_FN_POINTERS)
		{
			ret_err!(
				sum,
				Message::error(
					X_IS_NOT_A_VALUE_HERE.args(&[it.pos.str(ctx.far)]),
					Label::new_pos(it.pos)
				)
			);
		}
		Status::Success(())
	}

	/// `id` where a value of the type `want` is expected. That fixes what `id` leaves open: the
	/// parameters of a closure, the type arguments of a generic. The caller matches the types.
	pub fn low_as(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		id: ast::ExprId,
		want: Option<hir::TypeId>,
	) -> Status<hir::ExprId> {
		if ClosureLow::params(ctx, id).is_some()
			&& let Some(want) = want.and_then(|want| Want::of_fun(ctx, want))
		{
			return ClosureLow::low(ctx, fctx, sum, id, Some(want));
		}
		let mut ret = Self::low_open(ctx, fctx, sum, id, want)?;
		if let hir::ExprKind::GenericRaw { generic, kind } = ctx.cre.get(ret).kind {
			let hir::Expr { ety, pos, .. } = *ctx.cre.get(kind);
			let want = want.map(|want| (ety, want));
			let Some(args) = Specialization::infer_args(ctx, sum, generic, &[], want, pos) else {
				return Self::needs_args(ctx, sum, ret);
			};
			ret = Specialization::spec_expr(ctx, sum, generic, &args, kind);
		}
		Self::check_fun_value(ctx, sum, ret)?;
		Status::Success(ret)
	}

	/// `id` as one of several values, each turned into what `want` takes.
	pub fn low_branch(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		id: ast::ExprId,
		want: Option<hir::TypeId>,
	) -> Status<hir::ExprId> {
		let it = Self::low_as(ctx, fctx, sum, id, want)?;
		let Some(want) = want else {
			return Status::Success(it);
		};
		// A branch without a value is an absent one.
		let is_unit = ctx.cre.get(it).ety == ctx.prims.ty_unit;
		Status::Success(match VariantLow::option_inner(ctx, want) {
			Some(inner) if is_unit && inner != ctx.prims.ty_unit => VariantLow::none_after(ctx, want, it),
			_ => Coerce::toward_param(ctx, want, it),
		})
	}

	/// `id`, which may be a generic function whose arguments are not given.
	pub fn low_open(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		id: ast::ExprId,
		want: Option<hir::TypeId>,
	) -> Status<hir::ExprId> {
		let ret = Self::low_allow_generic(ctx, fctx, sum, id, want, false)?;
		Status::Success(Self::apply_defaults(ctx, fctx, sum, ret))
	}

	/// `id` in front of the arguments of a call, open like `low_open`.
	pub fn low_callee(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		id: ast::ExprId,
	) -> Status<hir::ExprId> {
		let ret = Self::low_allow_generic(ctx, fctx, sum, id, None, true)?;
		Status::Success(Self::apply_defaults(ctx, fctx, sum, ret))
	}

	/// Reports the generic function `id` whose arguments are not known.
	pub fn needs_args<T>(ctx: &Ctx, sum: &mut Summary, id: hir::ExprId) -> Status<T> {
		let pos = ctx.cre.get(id).pos;
		let text = pos.str(ctx.far);

		// `f<T>()` parses as a comparison; there only `::` is missing.
		let followed_by_lt = !pos.is_builtin() && {
			let (off, len, fid) = pos.to();
			let src = ctx.far.get(fid).map();
			src[(off as usize) + (len.get() as usize)..]
				.iter()
				.find(|c| !c.is_ascii_whitespace())
				== Some(&b'<')
		};
		// The arguments of `Vec::new` and `Option::None` are those of the type.
		let member = match ctx.cre.get(id).kind {
			hir::ExprKind::GenericRaw { generic, kind } => {
				let hir::ItemKind::GenericNS { rng, .. } = ctx.get(generic).kind else {
					unreachable!()
				};
				let of = hir::ExprKind::GlobalRef;
				let kind = ctx.cre.get(kind).kind;
				!ctx.extra_get(rng).any(|item| kind == of(item))
			}
			_ => false,
		};
		let replacement = if let Some((ty, name)) = text.rsplit_once("::")
			&& member
		{
			format!("{ty}::<...>::{name}")
		} else if followed_by_lt {
			format!("{text}::")
		} else {
			format!("{text}::<...>")
		};
		ret_err!(
			sum,
			Message::error(
				GENERIC_X_REQUIRES_TYPE_ARGUMENTS.args(&[text]),
				Label::new_pos(pos)
			) + Suggestion::new(
				USE_TURBOFISH_FOR_TYPE_ARGUMENTS,
				Applicability::MaybeIncorrect,
				replacement,
				Label::new_pos(pos)
			)
		)
	}

	fn apply_defaults(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		id: hir::ExprId,
	) -> hir::ExprId {
		let it = *ctx.cre.get(id);
		let (generic, target) = match it.kind {
			hir::ExprKind::GenericRaw { generic, kind } => (generic, Ok(kind)),
			hir::ExprKind::TypeOf { kind } => match ctx.get(kind).kind {
				hir::TypeKind::GenericRaw { generic, kind } => (generic, Err(kind)),
				_ => return id,
			},
			_ => return id,
		};
		if !Specialization::all_defaulted(ctx, generic) {
			return id;
		}
		let Status::Success(args) = Specialization::low_args(ctx, sum, fctx, generic, &[], it.pos)
		else {
			return id;
		};

		match target {
			Ok(expr) => Specialization::spec_expr(ctx, sum, generic, &args, expr),
			Err(kind) => {
				let kind = Specialization::spec_type(ctx, sum, generic, &args, kind);
				hir::Expr {
					kind: hir::ExprKind::TypeOf { kind },
					category: hir::ExprCategory::RValue,
					pos: it.pos,
					ety: ctx.tin.ty_meta(ctx.cre, kind),
				}
				.push(ctx.cre)
			}
		}
	}

	pub fn low_allow_generic(
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		id: ast::ExprId,
		want: Option<hir::TypeId>,
		called: bool,
	) -> Status<hir::ExprId> {
		if let Some(&id) = ctx.cmap.cache_expr.get(&id) {
			return Status::Success(id);
		}

		let it = ctx.src.get(id);

		use ast::ExprKind::*;

		let it = match it.kind {
			// Resolve
			Nick(ident) => resolve_p::low_nick(ctx, sum, it, ident)?,
			Path(rng) => resolve_p::low_path(ctx, fctx, sum, it, rng)?,
			SelfS() => resolve_p::low_self(ctx, sum, it)?,
			SelfB() => resolve_p::low_self_big(ctx, sum, it)?,
			TypeExpr(ty_id) => {
				let kind = crate::TypeLow::low(ctx, sum, ty_id)?;
				let ety = ctx.tin.ty_meta(ctx.cre, kind);
				ctx.cre.push(hir::Expr {
					kind: hir::ExprKind::TypeOf { kind },
					category: hir::ExprCategory::RValue,
					pos: it.pos,
					ety,
				})
			}

			// Const
			Unit => const_p::low_unit(ctx, it)?,
			Bool(.., v) => const_p::low_bool(ctx, it, v)?,
			Number(span) => const_p::low_number(ctx, sum, it, span, false)?,
			Float(span) => const_p::low_float(ctx, sum, it, span)?,
			String(_, sid) => const_p::low_string(ctx, it, sid)?,
			Char(span, sid) => const_p::low_char(ctx, sum, it, span, sid)?,

			Array(args) => const_p::low_array(ctx, sum, fctx, it, args, want)?,
			Tuple(args) => const_p::low_tuple(ctx, sum, fctx, it, args, want)?,
			Propagate(args, count) => const_p::low_propagate(ctx, sum, fctx, it, args, count, want)?,

			// Block
			Block { rng, expr, .. } => block_p::low_block(ctx, fctx, sum, it, rng, expr, want)?,
			Let {
				item,
				kind,
				init,
				ism,
			} => block_p::low_let(ctx, fctx, sum, it, item, kind, init, ism)?,

			// Condition
			If { cond, then, elsb } => condition_p::low_if(ctx, fctx, sum, it, cond, then, elsb, want)?,

			// Loop
			Loop { blok, elsb } => loop_p::low_loop(ctx, fctx, sum, it, blok, elsb)?,
			While { cond, blok, elsb } => loop_p::low_while(ctx, fctx, sum, it, cond, blok, elsb)?,
			ForIn {
				vars,
				iter,
				blok,
				elsb,
			} => loop_p::low_for(ctx, fctx, sum, it, vars, iter, blok, elsb)?,

			// Route
			Return { label, val } => route_p::low_return(ctx, fctx, sum, it, label, val)?,
			Break { label, val } => route_p::low_break(ctx, fctx, sum, it, label, val)?,
			Continue { label } => route_p::low_continue(ctx, fctx, sum, it, label)?,

			// Operator
			Unary {
				op: ast::UnaryOp::Ref { .. },
				val,
			} if matches!(ctx.src.get(val).kind, Prop { .. }) => ret_err!(
				sum,
				Message::error(PROPERTY_IS_NOT_A_PLACE, Label::new_pos(it.pos))
			),
			Unary { op, val } => op_unary_p::low_unary(ctx, fctx, sum, op, it, val, want)?,
			Binary { op, lhs, rhs } => operator_p::low_binary(ctx, fctx, sum, it, op, lhs, rhs, want)?,

			Assign { lhs, rhs, op_span } => match ctx.src.get(lhs).kind {
				Prop { target, name } => prop_p::PropLow::set(ctx, fctx, sum, it, target, name, rhs)?,
				_ => operator_p::low_assign(ctx, fctx, sum, it, lhs, rhs, op_span)?,
			},
			AssignOp {
				op,
				lhs,
				rhs,
				op_span,
			} => match ctx.src.get(lhs).kind {
				Prop { .. } => ret_err!(
					sum,
					Message::error(PROPERTY_IS_NOT_A_PLACE, Label::new_pos(op_span))
				),
				_ => operator_p::low_assign_op(ctx, fctx, sum, it, op, lhs, rhs, op_span)?,
			},
			Prop { target, name } => prop_p::PropLow::get(ctx, fctx, sum, it, target, name)?,
			Match { cond, arms } => match_p::MatchLow::low(ctx, fctx, sum, it, cond, arms, want)?,
			Else { lhs, rhs } => try_p::TryLow::or_else(ctx, fctx, sum, it, lhs, rhs)?,
			LetCond { .. } => ret_err!(
				sum,
				Message::error(LET_ONLY_BETWEEN_AND, Label::new_pos(it.pos))
			),
			Wildcard => ret_err!(
				sum,
				Message::error(WILDCARD_OUTSIDE_PATTERN, Label::new_pos(it.pos))
			),
			Rest => ret_err!(
				sum,
				Message::error(REST_ONLY_ONCE_INSIDE_A_LIST, Label::new_pos(it.pos))
			),

			Call { callee, args } => operator_p::low_call(ctx, fctx, sum, it, callee, args, want)?,
			Closure { .. } => ClosureLow::low(ctx, fctx, sum, id, None)?,
			NamedArg { .. } => unreachable!("the parser makes these only among call arguments"),
			Index { callee, args } => operator_p::low_index(ctx, fctx, sum, it, callee, args, false)?,

			FieldCreate {
				lhs,
				fields,
				rest,
				brace_span,
			} => operator_p::low_field_create(ctx, fctx, sum, it, lhs, (fields, rest), brace_span, want)?,
			Member(rng) => operator_p::low_member(ctx, fctx, sum, it, rng, called)?,

			Cast { expr, kind } => cast_p::low_cast(ctx, fctx, sum, it, expr, kind)?,

			Spec { callee, args } => spec_p::low_specialize(ctx, fctx, sum, it, callee, args)?,

			// Scope
			Unsafe(blok) => scope_p::low_unsafe(ctx, fctx, sum, blok, want)?,
			Relaxed(blok) => scope_p::low_relaxed(ctx, fctx, sum, blok, want)?,
			Volatile(blok) => scope_p::low_volatile(ctx, fctx, sum, it, blok, want)?,

			_ => {
				let what = match it.kind {
					Exchange { .. } => "`<-`",
					_ => "this expression",
				};
				ret_err!(
					sum,
					Message::error(X_IS_NOT_SUPPORTED_YET.args(&[what]), Label::new_pos(it.pos))
				)
			}
		};

		ctx.cmap.cache_expr.insert(id, it);

		Status::Success(it)
	}
}
