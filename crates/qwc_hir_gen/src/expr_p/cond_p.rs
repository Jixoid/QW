// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast as ast;
use qwc_diagnostic::{
	Label, Message, Span,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};
use qwc_hir as hir;
use qwc_target::DialectOption;

use super::pattern_p::{Pat, PatLow, Place, Root};
use crate::{Ctx, ExprLow, FunCtx};


/// One part of a condition, looked at once the ones before it hold.
pub enum Step {
	Test(hir::ExprId),
	/// `let pattern = value`: the names are there for the parts that follow and for the block.
	Let {
		/// Keeps the value, if it is not a place already.
		keep: Option<hir::ExprId>,
		test: Option<hir::ExprId>,
		lets: Vec<hir::ExprId>,
	},
}

impl Step {
	fn can_fail(&self) -> bool {
		!matches!(self, Step::Let { test: None, .. })
	}
}

/// Conditions with `let`, for `if`, `while` and the arms of a `match`.
pub struct Cond {
	pub steps: Vec<Step>,
}

impl Cond {
	/// Declares the names of the condition in the current scope.
	pub fn read(ctx: &mut Ctx, fctx: &FunCtx, sum: &mut Summary, id: ast::ExprId) -> Status<Self> {
		let mut this = Self { steps: vec![] };
		this.add(ctx, fctx, sum, id)?;
		Success(this)
	}

	pub fn add(
		&mut self,
		ctx: &mut Ctx,
		fctx: &FunCtx,
		sum: &mut Summary,
		id: ast::ExprId,
	) -> Status<()> {
		let it = ctx.src.get(id);
		match it.kind {
			ast::ExprKind::Binary {
				op: ast::BinaryOp::And,
				lhs,
				rhs,
			} if Self::has_let(ctx, id) => {
				self.add(ctx, fctx, sum, lhs)?;
				self.add(ctx, fctx, sum, rhs)
			}

			ast::ExprKind::LetCond { patt, init } => {
				let val = ExprLow::low(ctx, fctx, sum, init)?;
				let ty = ctx.resolve_infer(ctx.cre.get(val).ety);
				let pos = ctx.src.get(init).pos;
				let (root, keep) = PatLow::keep(ctx, val, ty, pos);
				let pat = PatLow::read(ctx, fctx, sum, patt, ty)?;
				let step = Self::matching(ctx, sum, &Place::of(root), ty, &pat, keep, pos)?;
				self.steps.push(step);
				Success(())
			}

			_ => {
				let cond = ExprLow::low(ctx, fctx, sum, id)?;
				let ty = ctx.cre.get(cond).ety;
				if ty != ctx.prims.ty_bool && ty != ctx.prims.ty_never {
					let found = ctx.type_name(sum, ty);
					ret_err!(
						sum,
						Message::error(
							EXPECTED_BUT_FOUND.args(&["bool", &found]),
							Label::new(it.pos, EXPECTED_X.args(&["bool"])),
						)
					);
				}
				self.steps.push(Step::Test(cond));
				Success(())
			}
		}
	}

	/// The step that `pat` fits what is at `place`.
	pub fn matching(
		ctx: &mut Ctx,
		sum: &mut Summary,
		place: &Place,
		ty: hir::TypeId,
		pat: &Pat,
		keep: Option<hir::ExprId>,
		pos: Span,
	) -> Status<Step> {
		let test = PatLow::test(ctx, sum, place, ty, pat, pos)?;
		let mut binds = vec![];
		PatLow::binds(ctx, sum, place, ty, pat, None, &mut binds)?;
		let lets = PatLow::lets(ctx, binds, false);
		Success(Step::Let { keep, test, lets })
	}

	fn has_let(ctx: &Ctx, id: ast::ExprId) -> bool {
		match ctx.src.get(id).kind {
			ast::ExprKind::LetCond { .. } => true,
			ast::ExprKind::Binary {
				op: ast::BinaryOp::And,
				lhs,
				rhs,
			} => Self::has_let(ctx, lhs) || Self::has_let(ctx, rhs),
			_ => false,
		}
	}

	/// The condition is known to hold; only its names are needed.
	pub fn always(&mut self) {
		for step in &mut self.steps {
			if let Step::Let { test, .. } = step {
				*test = None;
			}
		}
	}

	/// In how many places the condition can fail.
	fn exits(&self) -> usize {
		self.steps.iter().filter(|step| step.can_fail()).count()
	}

	/// `then` where the condition holds and what `miss` gives in each place where it fails.
	pub fn choose(
		self,
		ctx: &mut Ctx,
		then: hir::ExprId,
		miss: &mut dyn FnMut(&mut Ctx) -> Option<hir::ExprId>,
		ety: hir::TypeId,
		pos: Span,
	) -> hir::ExprId {
		let mut acc = then;
		for step in self.steps.into_iter().rev() {
			let (keep, test, lets) = match step {
				Step::Test(cond) => (None, Some(cond), vec![]),
				Step::Let { keep, test, lets } => (keep, test, lets),
			};
			if !lets.is_empty() {
				acc = PatLow::block(ctx, &lets, Some(acc), pos);
			}
			if let Some(cond) = test {
				let elsb = miss(ctx);
				let kind = hir::ExprKind::If {
					cond,
					then: acc,
					elsb,
				};
				acc = PatLow::expr(ctx, kind, pos, ety);
			}
			if let Some(keep) = keep {
				acc = PatLow::block(ctx, &[keep], Some(acc), pos);
			}
		}
		acc
	}

	/// The value of the first of `arms` whose condition holds, all of the type `ety`. One of them
	/// always holds.
	pub fn first_of(
		ctx: &mut Ctx,
		arms: Vec<(Cond, hir::ExprId)>,
		ety: hir::TypeId,
		pos: Span,
	) -> hir::ExprId {
		let last = arms.len() - 1;
		let copies = arms[..last].iter().fold(1_usize, |all, (cond, _)| {
			all.saturating_mul(cond.exits().max(1))
		});
		// Hardware has no jumps, and a shader leaves one loop at a time, which a `break` in an arm
		// may need. There the same expression can stand in more places.
		let limit = match () {
			_ if ctx.dialect.contains(DialectOption::DENY_STACK) => usize::MAX,
			_ if ctx
				.dialect
				.contains(DialectOption::SPECIFIED_ADDRESS_SPACES) =>
			{
				64
			}
			_ => 1,
		};
		if copies <= limit {
			let mut rest = None;
			for (cond, then) in arms.into_iter().rev() {
				let mut miss = |_: &mut Ctx| rest;
				rest = Some(cond.choose(ctx, then, &mut miss, ety, pos));
			}
			return rest.unwrap();
		}

		// A loop that every way through leaves: what follows a failed condition stands once.
		let id = super::loop_p::new_loop_id(ctx);
		let ty_never = ctx.prims.ty_never;
		let ty_unit = ctx.prims.ty_unit;
		let mut stmts = vec![];
		let mut end = None;
		for (at, (cond, then)) in arms.into_iter().enumerate() {
			let leave = if ctx.cre.get(then).ety == ty_never {
				then
			} else if ety == ty_unit {
				let brk = hir::ExprKind::Break {
					target: id,
					val: None,
				};
				let brk = PatLow::expr(ctx, brk, pos, ty_never);
				PatLow::block(ctx, &[then], Some(brk), pos)
			} else {
				let brk = hir::ExprKind::Break {
					target: id,
					val: Some(then),
				};
				PatLow::expr(ctx, brk, pos, ty_never)
			};
			let arm = cond.choose(ctx, leave, &mut |_| None, ty_unit, pos);
			match at == last {
				true => end = Some(arm),
				false => stmts.push(arm),
			}
		}
		let blok = PatLow::block(ctx, &stmts, end, pos);
		let kind = hir::ExprKind::Loop {
			id,
			blok,
			elsb: None,
		};
		PatLow::expr(ctx, kind, pos, ety)
	}
}


impl PatLow {
	/// Where the value `val` is looked at, with the statement that puts it there. Looking at a
	/// place does not move out of it; only a name does.
	pub fn keep(
		ctx: &mut Ctx,
		val: hir::ExprId,
		ty: hir::TypeId,
		pos: Span,
	) -> (Root, Option<hir::ExprId>) {
		if Self::is_path(ctx, val) {
			return (Root::Expr(val), None);
		}
		let local = ctx.loc.insert_hidden(ctx.sin.sid_core(), ty, pos);
		let kind = hir::ExprKind::Let { local, init: val };
		let keep = Self::expr(ctx, kind, pos, ctx.prims.ty_unit);
		(Root::Local(local), Some(keep))
	}

	/// `{ stmts; expr }`
	pub fn block(
		ctx: &mut Ctx,
		stmts: &[hir::ExprId],
		expr: Option<hir::ExprId>,
		pos: Span,
	) -> hir::ExprId {
		let ety = expr.map_or(ctx.prims.ty_unit, |expr| ctx.cre.get(expr).ety);
		let stmt = ctx.cre.extra(stmts);
		Self::expr(ctx, hir::ExprKind::Block { stmt, expr }, pos, ety)
	}
}
