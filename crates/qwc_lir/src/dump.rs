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
use qwc_dump::{attr, kw, lit_bool, lit_num, name, op, punct, tmpval, ty, write_indent};
use qwc_string_interner::StrInterner;

use crate::{
	AnyId, Block, BlokId, Const, Expr, Inst, Krate, Layout, Merge, SymbId, Symbol, SymbolKind,
	SymbolStat, Terminator, Type, TypeId, TypeKind, Value, ValueId,
	id::{InstId, LirId, NodeKind, SpecAny},
	types::FloatKind,
};


pub trait DumpHandler {
	fn dump(
		&self,
		cre: &Krate,
		sin: &StrInterner,
		f: &mut fmt::Formatter,
		indent: usize,
	) -> fmt::Result;
}

pub struct Dump<'a> {
	pub cre: &'a Krate,
	pub sin: &'a StrInterner,
}

impl<'a> fmt::Display for Dump<'a> {
	fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
		writeln!(f, "{}", "LIR Crate Dump".cyan().bold())?;

		if self.cre.symbols_len() == 0 && self.cre.types_len() == 0 {
			writeln!(f, "  {}", punct("<empty crate>"))?;
			return Ok(());
		}

		for id in self.cre.type_ids() {
			let it: &Type = self.cre.get(id);
			if let TypeKind::Struct(..) = it.kind {
				id.dump(self.cre, self.sin, f, 0)?;
				write!(f, " {} ", op("="))?;
				it.dump(self.cre, self.sin, f, 0)?;
				writeln!(f)?;
			}
		}
		writeln!(f)?;

		for symb in self.cre.symbols() {
			symb.dump(self.cre, self.sin, f, 0)?;
			writeln!(f, "\n")?;
		}

		Ok(())
	}
}


// Object
impl DumpHandler for Symbol {
	fn dump(
		&self,
		cre: &Krate,
		sin: &StrInterner,
		f: &mut fmt::Formatter,
		indent: usize,
	) -> fmt::Result {
		write_indent(f, indent)?;
		self.stat.dump(cre, sin, f, indent)?;

		match self.kind {
			SymbolKind::Function { entry, blocks } => {
				write!(
					f,
					"{} {}{} ",
					kw("fun"),
					name(cre.sym_str(self.name)),
					punct(":")
				)?;
				self.ety.dump(cre, sin, f, indent)?;
				writeln!(f, " {{")?;

				for id in cre.extra_get(blocks) {
					let is_entry = id == entry;
					write_indent(f, indent + 1)?;
					write!(
						f,
						"{}{}{} ",
						format!("#{}", id.idx()).purple().bold(),
						punct(if is_entry { " (entry)" } else { "" }),
						punct(":")
					)?;
					id.dump(cre, sin, f, indent + 1)?;
					writeln!(f)?;
				}

				write_indent(f, indent)?;
				write!(f, "}}")?;
			}

			SymbolKind::Variable { value, ism, space } => {
				let kw_sym = if ism { kw("var") } else { kw("let") };
				write!(
					f,
					"{} {}{} ",
					kw_sym,
					name(cre.sym_str(self.name)),
					punct(":")
				)?;
				self.ety.dump(cre, sin, f, indent)?;
				if space != 0 {
					write!(f, " {}{}", punct(":"), space)?;
				}
				if let Some(value) = value {
					write!(f, " {} ", op("="))?;
					value.dump(cre, sin, f, indent)?;
				}
				write!(f, "{}", op(";"))?;
			}

			SymbolKind::Dropped => {}

			SymbolKind::Vmt { size, align, table } => {
				write!(
					f,
					"{} {}{} ",
					kw("vmt"),
					name(cre.sym_str(self.name)),
					punct(":")
				)?;
				self.ety.dump(cre, sin, f, indent)?;
				write!(f, " {} {}", op("="), punct("{"))?;
				write!(
					f,
					" {}: {}, {}: {}, {}: {}",
					name("size"),
					lit_num(size),
					name("align"),
					lit_num(align),
					name("fini"),
					kw("null")
				)?;
				for id in cre.extra_get(table) {
					let it = cre.get(id);
					write!(
						f,
						"{}{}",
						punct(", "),
						name(format!("@{}", cre.sym_str(it.name)))
					)?;
				}
				write!(f, " {}", punct("}"))?;
			}
		}

		Ok(())
	}
}

impl DumpHandler for Type {
	fn dump(
		&self,
		cre: &Krate,
		sin: &StrInterner,
		f: &mut fmt::Formatter,
		indent: usize,
	) -> fmt::Result {
		match self.kind {
			TypeKind::Unit => write!(f, "{}", punct("()"))?,

			TypeKind::Bool => write!(f, "{}", ty("bool"))?,

			TypeKind::Ptr {
				space,
				pointee,
				rule,
			} => {
				write!(f, "{}{}{}", ty("ptr"), punct("("), space)?;
				if let Some(pointee) = pointee {
					write!(f, "{} ", punct(","))?;
					pointee.dump(cre, sin, f, indent)?;
				}
				if rule != crate::StructRule::NATURAL {
					let major = if rule.row_major { " row_major" } else { "" };
					let name = format!("{:?}{major}", rule.rule).to_lowercase();
					write!(f, "{} {}", punct(","), kw(name))?;
				}
				write!(f, "{}", punct(")"))?;
			}

			TypeKind::Int(bits, signed) => {
				let prefix = if signed { "i" } else { "u" };
				write!(f, "{}{}", ty(prefix), ty(bits))?;
			}

			TypeKind::Float(kind) => kind.dump(cre, sin, f, indent)?,

			TypeKind::Array(elem, count) => {
				write!(f, "{}", punct("["))?;
				elem.dump(cre, sin, f, indent)?;
				write!(f, "{} {}{}", punct(";"), lit_num(count), punct("]"))?;
			}

			TypeKind::Slice(elem) | TypeKind::RuntimeArray(elem) => {
				write!(f, "{}", punct("["))?;
				elem.dump(cre, sin, f, indent)?;
				write!(f, "{}", punct("]"))?;
			}

			TypeKind::Vector(elem, count) => {
				write!(f, "{}", punct("<"))?;
				elem.dump(cre, sin, f, indent)?;
				write!(f, " {} {}{}", punct("x"), lit_num(count), punct(">"))?;
			}

			TypeKind::Matrix { col, cols } => {
				write!(f, "{}{}", ty("mat"), punct("["))?;
				col.dump(cre, sin, f, indent)?;
				write!(f, "{} {}{}", punct(";"), lit_num(cols), punct("]"))?;
			}

			TypeKind::Image(desc) => {
				write!(f, "{}{}", ty("image"), punct("<"))?;
				desc.texel.dump(cre, sin, f, indent)?;
				write!(f, "{} {:?}", punct(","), desc.dim)?;
				if let Some(format) = desc.format {
					write!(f, "{} {format:?}", punct(","))?;
				}
				write!(f, "{}", punct(">"))?;
			}
			TypeKind::Sampler => write!(f, "{}", ty("sampler"))?,

			TypeKind::Fun { args, ret } => {
				write!(f, "{}{}", ty("fun"), punct("("))?;
				let mut first = true;
				for id in cre.extra_get(args) {
					if !first {
						write!(f, "{} ", punct(","))?
					}
					first = false;

					id.dump(cre, sin, f, indent)?;
				}
				write!(f, "{} {} ", punct(")"), op("->"))?;
				ret.dump(cre, sin, f, indent)?;
			}

			TypeKind::Struct(rng, _) => {
				write!(f, "{} {{ ", kw("struct"))?;
				let mut first = true;
				for id in cre.extra_get(rng) {
					if !first {
						write!(f, "{} ", punct(","))?
					}
					first = false;

					id.dump(cre, sin, f, indent)?;
				}
				write!(f, " }}")?;
			}
		};

		Ok(())
	}
}

impl DumpHandler for Block {
	fn dump(
		&self,
		cre: &Krate,
		sin: &StrInterner,
		f: &mut fmt::Formatter,
		indent: usize,
	) -> fmt::Result {
		write!(f, "{}", punct("{"))?;
		match self.merge {
			Some(Merge::Selection { merge_bb }) => write!(
				f,
				" {} {}",
				attr("merge"),
				format!("#{}", merge_bb.idx()).purple().bold()
			)?,
			Some(Merge::Loop {
				merge_bb,
				continue_bb,
			}) => write!(
				f,
				" {} {}{} {} {}",
				attr("loop_merge"),
				format!("#{}", merge_bb.idx()).purple().bold(),
				punct(","),
				attr("continue"),
				format!("#{}", continue_bb.idx()).purple().bold()
			)?,
			None => {}
		}
		writeln!(f)?;

		for id in cre.extra_get(self.insts) {
			let it: &Inst = cre.get(id);

			write_indent(f, indent + 1)?;
			it.dump(cre, sin, f, indent + 1)?;
			writeln!(f)?;
		}

		write_indent(f, indent + 1)?;
		self.term.dump(cre, sin, f, indent + 1)?;
		writeln!(f)?;

		write_indent(f, indent)?;
		write!(f, "{}", punct("}"))?;

		Ok(())
	}
}

impl DumpHandler for Terminator {
	fn dump(
		&self,
		cre: &Krate,
		sin: &StrInterner,
		f: &mut fmt::Formatter,
		indent: usize,
	) -> fmt::Result {
		match self {
			Terminator::Jump(target) => {
				write!(
					f,
					"{} {}",
					kw("jump"),
					format!("#{}", target.idx()).purple().bold()
				)
			}
			Terminator::Branch {
				cond,
				then_bb,
				else_bb,
			} => {
				write!(f, "{} ", kw("branch"))?;
				cond.dump(cre, sin, f, indent)?;
				write!(
					f,
					"{} {}, {}",
					punct(","),
					format!("#{}", then_bb.idx()).purple().bold(),
					format!("#{}", else_bb.idx()).purple().bold()
				)
			}
			Terminator::Return(val) => {
				write!(f, "{}", kw("ret"))?;
				if let Some(val) = val {
					write!(f, " ")?;
					val.dump(cre, sin, f, indent)?;
				}
				Ok(())
			}
			Terminator::Unreachable => {
				write!(f, "{}", "unreachable".red().bold())
			}
			Terminator::Trap => {
				write!(f, "{}", "trap".red().bold())
			}
		}
	}
}

impl DumpHandler for Inst {
	fn dump(
		&self,
		cre: &Krate,
		sin: &StrInterner,
		f: &mut fmt::Formatter,
		indent: usize,
	) -> fmt::Result {
		if let Some(dest) = self.dest {
			write!(f, "{} {} ", tmpval(format!("%{}", dest.0)), op("="))?;
		}
		self.kind.dump(cre, sin, f, indent)
	}
}

impl DumpHandler for Expr {
	fn dump(
		&self,
		cre: &Krate,
		sin: &StrInterner,
		f: &mut fmt::Formatter,
		indent: usize,
	) -> fmt::Result {
		match *self {
			Expr::Phi { kind, from, args } => {
				write!(f, "{} ", kw("phi"))?;
				kind.dump(cre, sin, f, indent)?;
				for (blk, arg) in cre.extra_get(from).zip(cre.extra_get(args)) {
					write!(f, " #{}{} ", blk.idx(), punct(":"))?;
					arg.dump(cre, sin, f, indent)?;
				}
			}

			Expr::StackAlloca { kind } => {
				write!(f, "{} ", kw("alloca"))?;
				kind.dump(cre, sin, f, indent)?;
			}

			Expr::HeapStore {
				target,
				kind,
				value,
				volatile,
			} => {
				write!(f, "{} ", kw("store"))?;
				if volatile {
					write!(f, "{} ", kw("volatile"))?;
				}
				kind.dump(cre, sin, f, indent)?;

				write!(f, " ")?;
				value.dump(cre, sin, f, indent)?;

				write!(f, "{} ", op(","))?;
				target.dump(cre, sin, f, indent)?;
			}

			Expr::HeapLoad {
				target,
				kind,
				volatile,
			} => {
				write!(f, "{} ", kw("load"))?;
				if volatile {
					write!(f, "{} ", kw("volatile"))?;
				}
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;

				target.dump(cre, sin, f, indent)?;
			}

			Expr::Construct { kind, args } => {
				write!(f, "{} ", kw("construct"))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " {}", punct("("))?;
				for id in cre.extra_get(args) {
					id.dump(cre, sin, f, indent)?;
					write!(f, "{}", punct(","))?;
				}
				write!(f, "{}", punct(")"))?;
			}

			Expr::Extract { kind, val, idx } => {
				write!(f, "{} ", kw("extract"))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;
				val.dump(cre, sin, f, indent)?;
				write!(f, "{} {}", punct(","), lit_num(idx))?;
			}

			Expr::Shuffle {
				kind,
				lhs,
				rhs,
				mask,
				len,
			} => {
				write!(f, "{} ", kw("shuffle"))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;
				lhs.dump(cre, sin, f, indent)?;
				write!(f, "{} ", punct(","))?;
				rhs.dump(cre, sin, f, indent)?;
				write!(f, "{} {:?}", punct(","), &mask[..len as usize])?;
			}

			Expr::Math { op, kind, args } => {
				write!(f, "{} ", kw(format!("{op:?}").to_lowercase()))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " {}", punct("("))?;
				for id in cre.extra_get(args) {
					id.dump(cre, sin, f, indent)?;
					write!(f, "{}", punct(","))?;
				}
				write!(f, "{}", punct(")"))?;
			}

			Expr::Texture { op, kind, args } => {
				write!(f, "{}{} ", kw("tex."), kw(format!("{op:?}").to_lowercase()))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " {}", punct("("))?;
				for id in cre.extra_get(args) {
					id.dump(cre, sin, f, indent)?;
					write!(f, "{}", punct(","))?;
				}
				write!(f, "{}", punct(")"))?;
			}

			Expr::Call { callee, args } => {
				write!(f, "{} ", kw("call"))?;
				callee.dump(cre, sin, f, indent)?;

				write!(f, " {}", punct("("))?;
				for id in cre.extra_get(args) {
					id.dump(cre, sin, f, indent)?;

					write!(f, "{}", punct(","))?;
				}
				write!(f, "{}", punct(")"))?;
			}

			Expr::CallIndirect { callee, args, .. } => {
				write!(f, "{} ", kw("call_indirect"))?;
				callee.dump(cre, sin, f, indent)?;

				write!(f, " {}", punct("("))?;
				for id in cre.extra_get(args) {
					id.dump(cre, sin, f, indent)?;

					write!(f, "{}", punct(","))?;
				}
				write!(f, "{}", punct(")"))?;
			}

			Expr::Syscall { nr, args, .. } => {
				write!(f, "{} ", kw("syscall"))?;
				nr.dump(cre, sin, f, indent)?;

				write!(f, " {}", punct("("))?;
				for id in cre.extra_get(args) {
					id.dump(cre, sin, f, indent)?;

					write!(f, "{}", punct(","))?;
				}
				write!(f, "{}", punct(")"))?;
			}

			Expr::ReadBuiltin { builtin, kind } => {
				write!(f, "{} {builtin:?} ", kw("builtin"))?;
				kind.dump(cre, sin, f, indent)?;
			}

			Expr::Demote => write!(f, "{}", kw("demote"))?,
			Expr::Barrier(barrier) => {
				write!(
					f,
					"{}{}",
					kw("barrier."),
					kw(format!("{barrier:?}").to_lowercase())
				)?;
			}

			Expr::AtomicFence(order) => write!(f, "{}{order:?}", kw("atomic.fence."))?,
			Expr::Simd {
				op, vec_ty, args, ..
			} => {
				write!(f, "simd.{op:?} ")?;
				vec_ty.dump(cre, sin, f, indent)?;
				write!(f, "(")?;
				for (i, a) in cre.extra_get(args).enumerate() {
					if i > 0 {
						write!(f, ", ")?;
					}
					a.dump(cre, sin, f, indent)?;
				}
				write!(f, ")")?;
			}

			Expr::Atomic {
				op,
				order,
				kind,
				ptr,
				args,
				..
			} => {
				write!(
					f,
					"{}{}.{order:?} ",
					kw("atomic."),
					kw(format!("{op:?}").to_lowercase())
				)?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;
				ptr.dump(cre, sin, f, indent)?;
				write!(f, " {}", punct("("))?;
				for id in cre.extra_get(args) {
					id.dump(cre, sin, f, indent)?;
					write!(f, "{}", punct(","))?;
				}
				write!(f, "{}", punct(")"))?;
			}

			Expr::Subgroup { op, kind, args } => {
				write!(
					f,
					"{}{} ",
					kw("subgroup."),
					kw(format!("{op:?}").to_lowercase())
				)?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " {}", punct("("))?;
				for id in cre.extra_get(args) {
					id.dump(cre, sin, f, indent)?;
					write!(f, "{}", punct(","))?;
				}
				write!(f, "{}", punct(")"))?;
			}

			Expr::NonUniform { kind, val } => {
				write!(f, "{} ", kw("nonuniform"))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;
				val.dump(cre, sin, f, indent)?;
			}

			Expr::ArrayLength { target, kind } => {
				write!(f, "{} ", kw("array_len"))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;
				target.dump(cre, sin, f, indent)?;
			}

			Expr::Gep { target, kind, idx } => {
				write!(f, "{} ", kw("gep"))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;
				target.dump(cre, sin, f, indent)?;
				write!(f, ", {}", idx)?;
			}

			Expr::GepDyn { target, kind, idx } => {
				write!(f, "{} ", kw("gep.dyn"))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;
				target.dump(cre, sin, f, indent)?;
				write!(f, ", ")?;
				idx.dump(cre, sin, f, indent)?;
			}

			Expr::Select {
				cond,
				then_val,
				else_val,
				kind,
			} => {
				write!(f, "{} ", kw("select"))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;
				cond.dump(cre, sin, f, indent)?;
				write!(f, "{} ", punct(","))?;
				then_val.dump(cre, sin, f, indent)?;
				write!(f, "{} ", punct(","))?;
				else_val.dump(cre, sin, f, indent)?;
			}

			Expr::IntArithmetic {
				op,
				flg,
				flg2,
				kind,
				lhs,
				rhs,
			} => {
				use crate::IntArithmeticOp::*;
				use crate::IntArithmeticFlg::*;
				use crate::IntArithmeticFlg2::*;

				let op = match op {
					Add => "add",
					Sub => "sub",
					Mul => "mul",
					Div => "div",
					Rem => "rem",
				};
				let flg = match flg {
					Overflow => "",
					Checked => ".checked",
					Saturating => ".saturating",
				};
				let flg2 = match flg2 {
					Signed => ".i",
					Unsigned => ".u",
				};
				write!(f, "{}{}{} ", kw(op), kw(flg2), kw(flg))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;

				lhs.dump(cre, sin, f, indent)?;
				write!(f, "{} ", punct(","))?;
				rhs.dump(cre, sin, f, indent)?;
			}

			Expr::IntCondition {
				op,
				flg2,
				kind,
				lhs,
				rhs,
			} => {
				use crate::IntConditionOp::*;
				use crate::IntConditionFlg2::*;

				let op = match op {
					GtEq => ".ge",
					LtEq => ".le",
					Gt => ".gt",
					Lt => ".ls",
					Eq => ".eq",
					Ne => ".ne",
				};
				let flg2 = match flg2 {
					Signed => ".i",
					Unsigned => ".u",
				};
				write!(f, "{}{}{} ", kw("cmp"), kw(flg2), kw(op))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;

				lhs.dump(cre, sin, f, indent)?;
				write!(f, "{} ", punct(","))?;
				rhs.dump(cre, sin, f, indent)?;
			}

			Expr::IntLogic { op, kind, lhs, rhs } => {
				use crate::IntLogicOp::*;

				let op = match op {
					And => "and",
					Or => "or",
					Xor => "xor",
					Shl => "shl",
					Shr => "shr",
				};
				write!(f, "{} ", kw(op))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;

				lhs.dump(cre, sin, f, indent)?;
				write!(f, "{} ", punct(","))?;
				rhs.dump(cre, sin, f, indent)?;
			}

			Expr::IntUnary { op, kind, val } => {
				use crate::IntUnaryOp::*;

				let op = match op {
					Not => "not",
					Neg => "neg",
					SwapBytes => "swap_bytes",
				};
				write!(f, "{} ", kw(op))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;

				val.dump(cre, sin, f, indent)?;
			}

			Expr::IntCast { kind, val, signed } => {
				write!(f, "{} ", kw(if signed { "cast.i" } else { "cast.u" }))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;
				val.dump(cre, sin, f, indent)?;
			}

			Expr::IntToPtr { kind, val } => {
				write!(f, "{} ", kw("inttoptr"))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;
				val.dump(cre, sin, f, indent)?;
			}

			Expr::FloatArithmetic { op, kind, lhs, rhs } => {
				use crate::FloatArithmeticOp::*;

				let op = match op {
					Add => "add",
					Sub => "sub",
					Mul => "mul",
					Div => "div",
					Rem => "rem",
					Min => "min",
					Max => "max",
				};
				write!(f, "{}{} ", kw(op), kw(".f"))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;

				lhs.dump(cre, sin, f, indent)?;
				write!(f, "{} ", punct(","))?;
				rhs.dump(cre, sin, f, indent)?;
			}

			Expr::FloatCondition {
				op,
				flg,
				kind,
				lhs,
				rhs,
			} => {
				use crate::FloatConditionOp::*;
				use crate::FloatConditionFlg::*;

				let op = match op {
					GtEq => ".ge",
					LtEq => ".le",
					Gt => ".gt",
					Lt => ".ls",
					Eq => ".eq",
					Ne => ".ne",
				};
				let flg = match flg {
					Ordered => ".o",
					Unordered => ".u",
				};
				write!(f, "{}{}{}{} ", kw("cmp"), kw(".f"), kw(flg), kw(op))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;

				lhs.dump(cre, sin, f, indent)?;
				write!(f, "{} ", punct(","))?;
				rhs.dump(cre, sin, f, indent)?;
			}

			Expr::FloatUnary { op, kind, val } => {
				use crate::FloatUnaryOp::*;

				let op = match op {
					Neg => "neg",
					Abs => "abs",
					Sqrt => "sqrt",
					Floor => "floor",
					Ceil => "ceil",
					Sin => "sin",
					Cos => "cos",
					Exp => "exp",
					Exp2 => "exp2",
					Log => "log",
					Log2 => "log2",
					Fwidth => "fwidth",
					Dpdx => "dpdx",
					Dpdy => "dpdy",
				};
				write!(f, "{}{} ", kw(op), kw(".f"))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;

				val.dump(cre, sin, f, indent)?;
			}

			Expr::FloatCast { kind, val } => {
				write!(f, "{} ", kw("cast.f"))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;
				val.dump(cre, sin, f, indent)?;
			}

			Expr::IntToFloatCast { kind, val, signed } => {
				write!(
					f,
					"{}{}{} ",
					kw("cast"),
					kw(if signed { ".i" } else { ".u" }),
					kw(".f")
				)?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;
				val.dump(cre, sin, f, indent)?;
			}

			Expr::FloatToIntCast { kind, val, signed } => {
				write!(
					f,
					"{}{}{} ",
					kw("cast"),
					kw(".f"),
					kw(if signed { ".i" } else { ".u" })
				)?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, " ")?;
				val.dump(cre, sin, f, indent)?;
			}
		}

		Ok(())
	}
}

impl DumpHandler for Const {
	fn dump(
		&self,
		cre: &Krate,
		sin: &StrInterner,
		f: &mut fmt::Formatter,
		indent: usize,
	) -> fmt::Result {
		match *self {
			Const::Unit => write!(f, "{}", punct("()"))?,

			Const::Bool(b) => write!(f, "{}", lit_bool(b))?,

			Const::Int { bits, val } => write!(
				f,
				"{}{}{}{}",
				punct(format!("{{i{bits}}}")),
				punct("("),
				lit_num(val),
				punct(")")
			)?,

			Const::F16(fp) => write!(
				f,
				"{}{}{}{}",
				punct("{f16}"),
				punct("("),
				lit_num(fp),
				punct(")")
			)?,
			Const::F32(fp) => write!(
				f,
				"{}{}{}{}",
				punct("{f32}"),
				punct("("),
				lit_num(fp),
				punct(")")
			)?,
			Const::F64(fp) => write!(
				f,
				"{}{}{}{}",
				punct("{f64}"),
				punct("("),
				lit_num(fp),
				punct(")")
			)?,
			Const::F128(fp) => write!(
				f,
				"{}{}{}{}",
				punct("{f128}"),
				punct("("),
				lit_num(fp),
				punct(")")
			)?,

			Const::Array { kind, rng } => {
				write!(f, "{}", punct("{["))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, "{} {}{}", punct(";"), rng.count(), punct("]}"))?;

				write!(f, "{}", punct("["))?;
				let mut first = true;
				for id in cre.extra_get(rng) {
					if !first {
						write!(f, "{} ", punct(","))?;
					}
					first = false;
					id.dump(cre, sin, f, indent)?;
				}
				write!(f, "{}", punct("]"))?;
			}

			Const::Struct { kind, rng } => {
				write!(f, "{}", punct("{"))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, "{}", punct("}{"))?;
				let mut first = true;
				for id in cre.extra_get(rng) {
					if !first {
						write!(f, "{} ", punct(","))?;
					}
					first = false;
					id.dump(cre, sin, f, indent)?;
				}
				write!(f, "{}", punct("}"))?;
			}

			Const::Zero(kind) => {
				write!(f, "{}", punct("{"))?;
				kind.dump(cre, sin, f, indent)?;
				write!(f, "{}{}", punct("}"), lit_num(0))?;
			}

			Const::Str(s) => write!(f, "\"{}\"", sin.str(s))?,
		}

		Ok(())
	}
}

impl DumpHandler for Value {
	fn dump(
		&self,
		cre: &Krate,
		sin: &StrInterner,
		f: &mut fmt::Formatter,
		indent: usize,
	) -> fmt::Result {
		match *self {
			Value::SSA(idx) => write!(f, "{}", tmpval(format!("%{}", idx.0)))?,

			Value::Const(it) => it.dump(cre, sin, f, indent)?,

			Value::GlobalRef(it) => {
				let sym: &Symbol = cre.get(it);
				write!(f, "{}", tmpval(format!("@{}", cre.sym_str(sym.name))))?;
			}

			Value::Param(idx) => write!(f, "{}", tmpval(format!("${}", idx)))?,
		}

		Ok(())
	}
}


// Others
impl DumpHandler for SymbolStat {
	fn dump(
		&self,
		_cre: &Krate,
		_sin: &StrInterner,
		f: &mut fmt::Formatter,
		_indent: usize,
	) -> fmt::Result {
		match self {
			SymbolStat::Private => write!(f, "{} ", kw("private"))?,
			SymbolStat::Internal => write!(f, "{} ", kw("internal"))?,
			SymbolStat::Export => write!(f, "{} ", kw("export"))?,
			SymbolStat::Shared => write!(f, "{} ", kw("shared"))?,
			SymbolStat::Import => write!(f, "{} ", kw("import"))?,
			SymbolStat::Copy => write!(f, "{} ", kw("copy"))?,
		}
		Ok(())
	}
}

impl DumpHandler for FloatKind {
	fn dump(
		&self,
		_cre: &Krate,
		_sin: &StrInterner,
		f: &mut fmt::Formatter,
		_indent: usize,
	) -> fmt::Result {
		let name = match self {
			FloatKind::BF16 => "bf16",
			FloatKind::F16 => "f16",
			FloatKind::F32 => "f32",
			FloatKind::F64 => "f64",
			FloatKind::F128 => "f128",
		};
		write!(f, "{}", ty(name))
	}
}

impl DumpHandler for Layout {
	fn dump(
		&self,
		_cre: &Krate,
		_sin: &StrInterner,
		f: &mut fmt::Formatter,
		_indent: usize,
	) -> fmt::Result {
		write!(f, "{}", punct("![layout("))?;

		match self {
			Layout::SST { align, size } => write!(
				f,
				"{}{}{}{}{}{}",
				punct("sst"),
				punct("("),
				punct(size),
				punct(":"),
				punct(align),
				punct(")")
			)?,
			Layout::ZST => write!(f, "{}", punct("zst"))?,
			Layout::DST { align } => write!(f, "{}{}{}{}", punct("dst"), punct("("), align, punct(")"))?,
			Layout::DSAT => write!(f, "{}", punct("dsat"))?,
		}

		write!(f, "{}", punct(")]"))?;

		Ok(())
	}
}


// IDs
macro_rules! impl_dump_id {
	($id_ty:ident, $node_ty:ident) => {
		impl DumpHandler for $id_ty {
			fn dump(
				&self,
				cre: &Krate,
				sin: &StrInterner,
				f: &mut fmt::Formatter,
				indent: usize,
			) -> fmt::Result {
				let node: &$node_ty = cre.get(*self);
				node.dump(cre, sin, f, indent)
			}
		}
	};
}

impl_dump_id!(SymbId, Symbol);
impl_dump_id!(BlokId, Block);
impl_dump_id!(InstId, Inst);
impl_dump_id!(ValueId, Value);

impl DumpHandler for (LirId<SpecAny>, NodeKind) {
	fn dump(
		&self,
		cre: &Krate,
		sin: &StrInterner,
		f: &mut fmt::Formatter,
		indent: usize,
	) -> fmt::Result {
		match self.1 {
			NodeKind::Type => TypeId::new_from(*self).dump(cre, sin, f, indent),
			NodeKind::Symb => SymbId::new_from(*self).dump(cre, sin, f, indent),
			NodeKind::Blok => BlokId::new_from(*self).dump(cre, sin, f, indent),
			NodeKind::Inst => InstId::new_from(*self).dump(cre, sin, f, indent),
			NodeKind::Value => ValueId::new_from(*self).dump(cre, sin, f, indent),
			NodeKind::Any => write!(f, "<any>"),
		}
	}
}

impl DumpHandler for AnyId {
	fn dump(
		&self,
		cre: &Krate,
		sin: &StrInterner,
		f: &mut fmt::Formatter,
		indent: usize,
	) -> fmt::Result {
		(self.id(), self.kind()).dump(cre, sin, f, indent)
	}
}

impl DumpHandler for TypeId {
	fn dump(
		&self,
		cre: &Krate,
		sin: &StrInterner,
		f: &mut fmt::Formatter,
		indent: usize,
	) -> fmt::Result {
		let it: &Type = cre.get(*self);
		if let TypeKind::Struct(..) = it.kind {
			let of = cre
				.type_name(*self)
				.map(|id| sin.str(id))
				.unwrap_or_default();
			return write!(f, "{}", ty(format!("{of}${}", self.idx())));
		}
		it.dump(cre, sin, f, indent)
	}
}
