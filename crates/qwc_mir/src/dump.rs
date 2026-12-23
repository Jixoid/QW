// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::fmt;

use owo_colors::OwoColorize;
use qwc_dump::{kw, name, punct, tmpval};
use qwc_string_interner::StrInterner;

use crate::{
	BasicBlock, Body, BorrowKind, Krate, Operand, Place, Projection, Rvalue, StatementKind,
	TerminatorKind,
};


pub struct Dump<'a> {
	pub cre: &'a Krate,
	pub sin: &'a StrInterner,
}

impl<'a> fmt::Display for Dump<'a> {
	fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
		for body in &self.cre.bodies {
			dump_body(body, self.sin, f)?;
			writeln!(f)?;
		}
		Ok(())
	}
}

fn dump_place(p: &Place, f: &mut fmt::Formatter) -> fmt::Result {
	write!(f, "{}", tmpval(format!("_{}", p.local.0)))?;
	for proj in &p.proj {
		match proj {
			Projection::Deref => write!(f, ".^")?,
			Projection::Field(idx) => write!(f, ".{idx}")?,
			Projection::Index(idx) => write!(f, "[_{}]", idx.0)?,
			Projection::ConstIndex(idx) => write!(f, "[{idx}]")?,
			Projection::VariantPayload(case) => write!(f, ".payload({case})")?,
		}
	}
	if p.volatile {
		write!(f, " {}", kw("volatile"))?;
	}
	Ok(())
}

fn dump_operand(op: &Operand, f: &mut fmt::Formatter) -> fmt::Result {
	match op {
		Operand::Copy(p) => {
			write!(f, "{} ", kw("copy"))?;
			dump_place(p, f)
		}
		Operand::Move(p) => {
			write!(f, "{} ", kw("move"))?;
			dump_place(p, f)
		}
		Operand::Const(_) => write!(f, "{}", "const".bright_black()),
	}
}

fn dump_rvalue(rv: &Rvalue, f: &mut fmt::Formatter) -> fmt::Result {
	match rv {
		Rvalue::Use(op) => dump_operand(op, f),
		Rvalue::Ref { kind, place, view } => {
			if view.is_partial() {
				write!(f, "&{{r:{:#x},u:{:#x}}} ", view.read, view.uniq)?;
			} else {
				match kind {
					BorrowKind::Shared => write!(f, "&")?,
					BorrowKind::Unique => write!(f, "&{} ", kw("uniq"))?,
					BorrowKind::UniqueTwoPhase => write!(f, "&{}(2p) ", kw("uniq"))?,
				}
			}
			dump_place(place, f)
		}
		Rvalue::Reborrow { kind, place, view } => {
			if view.is_partial() {
				write!(f, "reborrow(&{{r:{:#x},u:{:#x}}} ", view.read, view.uniq)?;
			} else {
				match kind {
					BorrowKind::Shared => write!(f, "reborrow(&")?,
					BorrowKind::Unique => write!(f, "reborrow(&{} ", kw("uniq"))?,
					BorrowKind::UniqueTwoPhase => write!(f, "reborrow(&{}(2p) ", kw("uniq"))?,
				}
			}
			dump_place(place, f)?;
			write!(f, ")")
		}
		Rvalue::Aggregate { operands, .. } => {
			write!(f, "aggregate(")?;
			for (i, op) in operands.iter().enumerate() {
				if i > 0 {
					write!(f, ", ")?;
				}
				dump_operand(op, f)?;
			}
			write!(f, ")")
		}
		Rvalue::Unary { op, .. } => {
			write!(f, "unary(")?;
			dump_operand(op, f)?;
			write!(f, ")")
		}
		Rvalue::Binary { lhs, rhs, .. } => {
			write!(f, "binary(")?;
			dump_operand(lhs, f)?;
			write!(f, ", ")?;
			dump_operand(rhs, f)?;
			write!(f, ")")
		}
		Rvalue::Cast { op, .. } => {
			write!(f, "cast(")?;
			dump_operand(op, f)?;
			write!(f, ")")
		}
		Rvalue::Op { ops, .. } => {
			write!(f, "op(")?;
			for (i, op) in ops.iter().enumerate() {
				if i > 0 {
					write!(f, ", ")?;
				}
				dump_operand(op, f)?;
			}
			write!(f, ")")
		}
	}
}

fn dump_block(idx: usize, bb: &BasicBlock, f: &mut fmt::Formatter) -> fmt::Result {
	writeln!(f, "  {}:", format!("bb{idx}").cyan())?;
	for stmt in &bb.stmts {
		write!(f, "    ")?;
		match &stmt.kind {
			StatementKind::Assign { place, rvalue } => {
				dump_place(place, f)?;
				write!(f, " {} ", punct("="))?;
				dump_rvalue(rvalue, f)?;
				writeln!(f, ";")?;
			}
			StatementKind::CheckIndex { place, index } => {
				write!(f, "check_index(")?;
				dump_place(place, f)?;
				write!(f, ", ")?;
				dump_operand(index, f)?;
				writeln!(f, ");")?;
			}
			StatementKind::StorageLive(l) => writeln!(f, "StorageLive(_{});", l.0)?,
			StatementKind::StorageDead(l) => writeln!(f, "StorageDead(_{});", l.0)?,
			StatementKind::Drop { place, conditional } => {
				if *conditional {
					write!(f, "drop_if_live(")?;
				} else {
					write!(f, "drop(")?;
				}
				dump_place(place, f)?;
				writeln!(f, ");")?;
			}
			StatementKind::Nop => writeln!(f, "nop;")?,
		}
	}
	write!(f, "    ")?;
	match &bb.term.kind {
		TerminatorKind::Goto(target) => writeln!(f, "{} bb{};", kw("goto"), target.0),
		TerminatorKind::Switch {
			discr,
			then_bb,
			else_bb,
		} => {
			write!(f, "{} ", kw("switch"))?;
			dump_operand(discr, f)?;
			writeln!(f, " -> [then: bb{}, else: bb{}];", then_bb.0, else_bb.0)
		}
		TerminatorKind::Call {
			callee,
			args,
			dest,
			target,
			..
		} => {
			if let Some(d) = dest {
				dump_place(d, f)?;
				write!(f, " {} ", punct("="))?;
			}
			write!(f, "call ")?;
			dump_operand(callee, f)?;
			write!(f, "(")?;
			for (i, arg) in args.iter().enumerate() {
				if i > 0 {
					write!(f, ", ")?;
				}
				dump_operand(arg, f)?;
			}
			write!(f, ")")?;
			if let Some(t) = target {
				writeln!(f, " -> bb{};", t.0)
			} else {
				writeln!(f, " -> !;")
			}
		}
		TerminatorKind::Return(val) => {
			write!(f, "{}", kw("ret"))?;
			if let Some(op) = val {
				write!(f, " ")?;
				dump_operand(op, f)?;
			}
			writeln!(f, ";")
		}
		TerminatorKind::Trap => writeln!(f, "{};", kw("trap")),
		TerminatorKind::GpuDiscard => writeln!(f, "{};", kw("discard")),
		TerminatorKind::Unreachable => writeln!(f, "{};", kw("unreachable")),
	}
}

fn dump_body(body: &Body, sin: &StrInterner, f: &mut fmt::Formatter) -> fmt::Result {
	let fn_name = body.name.map(|s| sin.str(s)).unwrap_or("<anon>");
	writeln!(f, "{} {} {{", kw("mir fun"), name(fn_name))?;
	for (idx, loc) in body.locals.iter().enumerate() {
		let kind = if loc.is_param {
			"param"
		} else if loc.is_temp {
			"temp"
		} else if loc.ism {
			"var"
		} else {
			"let"
		};
		let lname = loc.name.map(|s| sin.str(s)).unwrap_or("_");
		writeln!(f, "  {} _{idx}: /* {lname} */;", kw(kind))?;
	}
	for (idx, bb) in body.blocks.iter().enumerate() {
		dump_block(idx, bb, f)?;
	}
	writeln!(f, "}}")
}
