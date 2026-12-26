// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::fmt::Write;
use qwc_lir::{self as lir, BlokId, Merge, Terminator, TypeKind};

use crate::inst::{FunCtx, ModCtx, emit_inst, emit_phi_args};


#[derive(Copy, Clone)]
pub struct LoopCtx {
	pub header: BlokId,
	pub merge: BlokId,
	pub cont: BlokId,
}

#[allow(clippy::too_many_arguments)]
pub fn emit_cfg(
	m: &mut ModCtx,
	fctx: &mut FunCtx,
	start: BlokId,
	stop: Option<BlokId>,
	active_loop: Option<LoopCtx>,
	in_continue: bool,
	out: &mut String,
	indent: &str,
) -> Result<(), String> {
	let mut cur = start;
	loop {
		if Some(cur) == stop {
			return Ok(());
		}

		let block = *m.cre.get(cur);

		// Emit loop header & body when entering a Loop merge
		if let Some(Merge::Loop {
			merge_bb,
			continue_bb,
		}) = block.merge
			&& active_loop.is_none_or(|l| l.header != cur)
		{
			let _ = writeln!(out, "{indent}for (;;) {{");
			let inner_indent = format!("{indent}\t");
			let lctx = LoopCtx {
				header: cur,
				merge: merge_bb,
				cont: continue_bb,
			};
			emit_block_insts(m, fctx, cur, out, &inner_indent)?;
			match block.term {
				Terminator::Branch {
					cond,
					then_bb,
					else_bb,
				} => {
					let c = fctx.value_expr(m, cond)?;
					if then_bb == merge_bb {
						let _ = writeln!(out, "{inner_indent}if ({c}) {{ break; }}");
						emit_cfg(
							m,
							fctx,
							else_bb,
							Some(continue_bb),
							Some(lctx),
							false,
							out,
							&inner_indent,
						)?;
					} else if else_bb == merge_bb {
						let _ = writeln!(out, "{inner_indent}if (!({c})) {{ break; }}");
						emit_cfg(
							m,
							fctx,
							then_bb,
							Some(continue_bb),
							Some(lctx),
							false,
							out,
							&inner_indent,
						)?;
					} else {
						let _ = writeln!(out, "{inner_indent}if ({c}) {{");
						let i2 = format!("{inner_indent}\t");
						emit_cfg(
							m,
							fctx,
							then_bb,
							Some(continue_bb),
							Some(lctx),
							false,
							out,
							&i2,
						)?;
						let _ = writeln!(out, "{inner_indent}}} else {{");
						emit_cfg(
							m,
							fctx,
							else_bb,
							Some(continue_bb),
							Some(lctx),
							false,
							out,
							&i2,
						)?;
						let _ = writeln!(out, "{inner_indent}}}");
					}
				}
				Terminator::Jump(next) => {
					if next == merge_bb {
						let _ = writeln!(out, "{inner_indent}break;");
					} else if next != continue_bb {
						emit_cfg(
							m,
							fctx,
							next,
							Some(continue_bb),
							Some(lctx),
							false,
							out,
							&inner_indent,
						)?;
					}
				}
				Terminator::Return(val) => {
					emit_return(m, fctx, val, out, &inner_indent)?;
				}
				Terminator::Unreachable | Terminator::Trap => {
					let _ = writeln!(out, "{inner_indent}break;");
				}
			}
			// Emit the continue block before looping back to `cur`
			if continue_bb != cur {
				emit_cfg(
					m,
					fctx,
					continue_bb,
					Some(cur),
					Some(lctx),
					true,
					out,
					&inner_indent,
				)?;
			}
			let _ = writeln!(out, "{indent}}}");
			cur = merge_bb;
			continue;
		}

		emit_block_insts(m, fctx, cur, out, indent)?;

		if let Some(Merge::Selection { merge_bb }) = block.merge {
			let Terminator::Branch {
				cond,
				then_bb,
				else_bb,
			} = block.term
			else {
				return Err("HLSL: selection merge without branch terminator".to_string());
			};
			let c = fctx.value_expr(m, cond)?;
			let inner_indent = format!("{indent}\t");
			if else_bb == merge_bb {
				let _ = writeln!(out, "{indent}if ({c}) {{");
				emit_cfg(
					m,
					fctx,
					then_bb,
					Some(merge_bb),
					active_loop,
					in_continue,
					out,
					&inner_indent,
				)?;
				let _ = writeln!(out, "{indent}}}");
			} else if then_bb == merge_bb {
				let _ = writeln!(out, "{indent}if (!({c})) {{");
				emit_cfg(
					m,
					fctx,
					else_bb,
					Some(merge_bb),
					active_loop,
					in_continue,
					out,
					&inner_indent,
				)?;
				let _ = writeln!(out, "{indent}}}");
			} else {
				let _ = writeln!(out, "{indent}if ({c}) {{");
				emit_cfg(
					m,
					fctx,
					then_bb,
					Some(merge_bb),
					active_loop,
					in_continue,
					out,
					&inner_indent,
				)?;
				let _ = writeln!(out, "{indent}}} else {{");
				emit_cfg(
					m,
					fctx,
					else_bb,
					Some(merge_bb),
					active_loop,
					in_continue,
					out,
					&inner_indent,
				)?;
				let _ = writeln!(out, "{indent}}}");
			}
			cur = merge_bb;
			continue;
		}

		match block.term {
			Terminator::Jump(next) => {
				if Some(next) == stop {
					return Ok(());
				}
				if let Some(l) = active_loop {
					if next == l.merge {
						let _ = writeln!(out, "{indent}break;");
						return Ok(());
					}
					if next == l.header {
						if !in_continue {
							let _ = writeln!(out, "{indent}continue;");
						}
						return Ok(());
					}
					if next == l.cont && !in_continue {
						if l.cont != l.header {
							emit_cfg(m, fctx, l.cont, Some(l.header), Some(l), true, out, indent)?;
						}
						let _ = writeln!(out, "{indent}continue;");
						return Ok(());
					}
				}
				cur = next;
			}
			Terminator::Branch {
				cond,
				then_bb,
				else_bb,
			} => {
				let c = fctx.value_expr(m, cond)?;
				let inner_indent = format!("{indent}\t");
				let _ = writeln!(out, "{indent}if ({c}) {{");
				emit_cfg(
					m,
					fctx,
					then_bb,
					stop,
					active_loop,
					in_continue,
					out,
					&inner_indent,
				)?;
				let _ = writeln!(out, "{indent}}} else {{");
				emit_cfg(
					m,
					fctx,
					else_bb,
					stop,
					active_loop,
					in_continue,
					out,
					&inner_indent,
				)?;
				let _ = writeln!(out, "{indent}}}");
				return Ok(());
			}
			Terminator::Return(val) => {
				emit_return(m, fctx, val, out, indent)?;
				return Ok(());
			}
			Terminator::Unreachable | Terminator::Trap => {
				return Ok(());
			}
		}
	}
}

fn emit_block_insts(
	m: &mut ModCtx,
	fctx: &mut FunCtx,
	at: BlokId,
	out: &mut String,
	indent: &str,
) -> Result<(), String> {
	for id in m.cre.extra_get(m.cre.get(at).insts) {
		let inst = *m.cre.get(id);
		emit_inst(m, fctx, &inst, out, indent)?;
	}
	emit_phi_args(m, fctx, at, out, indent)
}

fn emit_return(
	m: &mut ModCtx,
	fctx: &mut FunCtx,
	val: Option<lir::Value>,
	out: &mut String,
	indent: &str,
) -> Result<(), String> {
	if !fctx.is_entry {
		let is_unit = match m.cre.get(m.cre.get(fctx.sym).ety).kind {
			TypeKind::Fun { ret, .. } => matches!(m.cre.get(ret).kind, TypeKind::Unit),
			_ => false,
		};
		match val.filter(|_| !is_unit) {
			Some(v) => {
				let e = fctx.value_expr(m, v)?;
				let _ = writeln!(out, "{indent}return {e};");
			}
			None => {
				let _ = writeln!(out, "{indent}return;");
			}
		}
		return Ok(());
	}

	if fctx.entry_outputs.is_empty() {
		let _ = writeln!(out, "{indent}return;");
		return Ok(());
	}

	let _ = writeln!(out, "{indent}_qw_Out _out = (_qw_Out)0;");
	if let Some(v) = val {
		let e = fctx.value_expr(m, v)?;
		for io in &fctx.entry_outputs {
			let field = match io.slot {
				lir::IoSlot::RetField(idx) => format!("{e}.f{idx}"),
				_ => e.clone(),
			};
			let out_name = match io.slot {
				lir::IoSlot::RetField(idx) => format!("o{idx}"),
				_ => "o0".to_string(),
			};
			let _ = writeln!(out, "{indent}_out.{out_name} = {field};");
		}
	}
	let _ = writeln!(out, "{indent}return _out;");
	Ok(())
}
