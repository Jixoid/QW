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
	AggregateKind, BasicBlock, Body, BorrowKind, Callee, CastOp, Const, Constant, Krate, LocalId,
	MergeInfo, Operand, Place, Projection, Rvalue, StatementKind, SymId, SymbolKind, TerminatorKind,
	TypeId, ViewMask,
};


pub struct Dump<'a> {
	pub cre: &'a Krate,
	pub sin: &'a StrInterner,
}

impl fmt::Display for Dump<'_> {
	fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
		for symbol in &self.cre.symbols {
			if let SymbolKind::Var { ty, value, .. } = &symbol.kind {
				write!(
					f,
					"{} {}: {}",
					kw("mir var"),
					name(&symbol.name),
					self.ty(*ty)
				)?;
				if let Some(value) = value {
					write!(f, " {} {}", punct("="), self.constant(value))?;
				}
				writeln!(f, ";")?;
			}
		}
		for body in &self.cre.bodies {
			self.body(body, f)?;
			writeln!(f)?;
		}
		Ok(())
	}
}

fn local(id: LocalId) -> String {
	tmpval(format!("_{}", id.0)).to_string()
}

fn borrow(kind: BorrowKind, view: ViewMask) -> String {
	if view.is_partial() {
		return format!("&{{r:{:#x},u:{:#x}}} ", view.read, view.uniq);
	}
	match kind {
		BorrowKind::Shared => "&".to_string(),
		BorrowKind::Unique => format!("&{} ", kw("uniq")),
		BorrowKind::UniqueTwoPhase => format!("&{}(2p) ", kw("uniq")),
	}
}

fn list(items: impl Iterator<Item = String>) -> String {
	items.collect::<Vec<_>>().join(", ")
}

impl Dump<'_> {
	fn ty(&self, id: TypeId) -> String {
		self.cre.types.show(self.sin, id)
	}

	fn sym(&self, id: SymId) -> String {
		name(&self.cre.symbol(id).name).to_string()
	}

	fn constant(&self, it: &Constant) -> String {
		let all = |parts: &[Constant]| list(parts.iter().map(|part| self.constant(part)));
		match &it.val {
			Const::Unit => "()".to_string(),
			Const::Bool(val) => val.to_string(),
			Const::Int { val, .. } => format!("{val}{}", self.ty(it.ty)),
			Const::Float(bits) => format!("{bits:#x}{}", self.ty(it.ty)),
			Const::Str(sid) => format!("{:?}", self.sin.str(*sid)),
			Const::Fun(id) => self.sym(*id),
			Const::SizeOf(ty) => format!("size_of({})", self.ty(*ty)),
			Const::AlignOf(ty) => format!("align_of({})", self.ty(*ty)),
			Const::Aggregate(kind, parts) => format!("{kind:?}({})", all(parts)),
			Const::Repeat(parts) => format!("repeat({})", all(parts)),
			Const::Open => "?".to_string(),
		}
	}

	fn place(&self, p: &Place) -> String {
		let mut out = local(p.local);
		for proj in &p.proj {
			out += &match proj {
				Projection::Deref => ".^".to_string(),
				Projection::Field(idx) => format!(".{idx}"),
				Projection::Index(idx) => format!("[{}]", local(*idx)),
				Projection::ConstIndex(idx) => format!("[{idx}]"),
				Projection::VariantPayload(case) => format!(".payload({case})"),
			};
		}
		if p.volatile {
			out += &format!(" {}", kw("volatile"));
		}
		out
	}

	fn operand(&self, op: &Operand) -> String {
		match op {
			Operand::Copy(p) => format!("{} {}", kw("copy"), self.place(p)),
			Operand::Move(p) => format!("{} {}", kw("move"), self.place(p)),
			Operand::Const(val) => self.constant(val),
		}
	}

	fn operands<'a>(&self, ops: impl IntoIterator<Item = &'a Operand>) -> String {
		list(ops.into_iter().map(|op| self.operand(op)))
	}

	fn rvalue(&self, rv: &Rvalue) -> String {
		match rv {
			Rvalue::Use(op) => self.operand(op),
			Rvalue::Ref { kind, place, view } => borrow(*kind, *view) + &self.place(place),
			Rvalue::Reborrow { kind, place, view } => {
				format!("reborrow({}{})", borrow(*kind, *view), self.place(place))
			}
			Rvalue::Aggregate { kind, operands } => {
				let ops = self.operands(operands);
				match kind {
					AggregateKind::Struct => format!("{{{ops}}}"),
					AggregateKind::Array => format!("[{ops}]"),
					AggregateKind::Variant(case) => format!("case({case}, {ops})"),
				}
			}
			Rvalue::Repeat { items } => {
				format!("repeat({})", self.operands(items.iter().map(|(op, _)| op)))
			}
			Rvalue::Unary { op, val } => format!("{op:?}({})", self.operand(val)),
			Rvalue::Binary { op, lhs, rhs } => format!("{op:?}({})", self.operands([lhs, rhs])),
			Rvalue::Cast { op, val } => match op {
				CastOp::ToDyn(table) => format!("ToDyn({}, {})", self.operand(val), self.sym(*table)),
				_ => format!("Cast{op:?}({})", self.operand(val)),
			},
			Rvalue::Atomic {
				op,
				order,
				place,
				args,
				..
			} => {
				let args = self.operands(args);
				format!("Atomic{op:?}({order:?}; {}; {args})", self.place(place))
			}
			Rvalue::Op { op, args } => format!("{op:?}({})", self.operands(args)),
		}
	}

	fn block(&self, idx: usize, bb: &BasicBlock, f: &mut fmt::Formatter) -> fmt::Result {
		writeln!(f, "  {}:", format!("bb{idx}").cyan())?;
		for stmt in &bb.stmts {
			let text = match &stmt.kind {
				StatementKind::Assign { place, rvalue } => {
					format!(
						"{} {} {}",
						self.place(place),
						punct("="),
						self.rvalue(rvalue)
					)
				}
				StatementKind::CheckIndex { place, index } => {
					format!(
						"check_index({}, {})",
						self.place(place),
						self.operand(index)
					)
				}
				StatementKind::StorageLive(l) => format!("StorageLive({})", local(*l)),
				StatementKind::StorageDead(l) => format!("StorageDead({})", local(*l)),
				StatementKind::Drop { place, conditional } => {
					let name = if *conditional { "drop_if_live" } else { "drop" };
					format!("{name}({})", self.place(place))
				}
				StatementKind::Nop => "nop".to_string(),
			};
			writeln!(f, "    {text};")?;
		}
		match bb.merge {
			Some(MergeInfo::Selection { merge_bb }) => writeln!(f, "    merge bb{};", merge_bb.0)?,
			Some(MergeInfo::Loop {
				merge_bb,
				continue_bb,
			}) => writeln!(f, "    loop bb{}, bb{};", merge_bb.0, continue_bb.0)?,
			None => {}
		}
		let text = match &bb.term.kind {
			TerminatorKind::Goto(target) => format!("{} bb{}", kw("goto"), target.0),
			TerminatorKind::Switch {
				discr,
				then_bb,
				else_bb,
			} => format!(
				"{} {} -> [then: bb{}, else: bb{}]",
				kw("switch"),
				self.operand(discr),
				then_bb.0,
				else_bb.0
			),
			TerminatorKind::Call {
				callee,
				args,
				dest,
				target,
				..
			} => {
				let dest = dest
					.as_ref()
					.map(|d| format!("{} {} ", self.place(d), punct("=")));
				let callee = match callee {
					Callee::Fun(op) => self.operand(op),
					Callee::Method { slot, .. } => format!("method {slot}"),
				};
				let to = target.map_or("!".to_string(), |bb| format!("bb{}", bb.0));
				format!(
					"{}call {callee}({}) -> {to}",
					dest.unwrap_or_default(),
					self.operands(args)
				)
			}
			TerminatorKind::Return(None) => kw("ret").to_string(),
			TerminatorKind::Return(Some(op)) => format!("{} {}", kw("ret"), self.operand(op)),
			TerminatorKind::Trap => kw("trap").to_string(),
			TerminatorKind::Unreachable => kw("unreachable").to_string(),
		};
		writeln!(f, "    {text};")
	}

	fn body(&self, body: &Body, f: &mut fmt::Formatter) -> fmt::Result {
		let fn_name = body.name.map(|s| self.sin.str(s)).unwrap_or("<anon>");
		writeln!(f, "{} {} {{", kw("mir fun"), name(fn_name))?;
		for (idx, loc) in body.locals.iter().enumerate() {
			let kind = if (idx as u32) < body.param_count {
				"param"
			} else if loc.is_temp {
				"temp"
			} else if loc.ism {
				"var"
			} else {
				"let"
			};
			let lname = loc.name.map(|s| self.sin.str(s)).unwrap_or("_");
			writeln!(
				f,
				"  {} _{idx}: {} /* {lname} */;",
				kw(kind),
				self.ty(loc.ty)
			)?;
		}
		for (idx, bb) in body.blocks.iter().enumerate() {
			self.block(idx, bb, f)?;
		}
		writeln!(f, "}}")
	}
}
