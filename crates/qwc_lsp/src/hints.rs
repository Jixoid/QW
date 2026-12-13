// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::collections::HashSet;
use std::path::Path;
use tower_lsp::lsp_types::{InlayHint, InlayHintKind, InlayHintLabel, Position, Range};

use qwc_hir as hir;

use crate::AnalysisState;
use crate::complete::Cursor;


struct Shift {
	prefix: usize,
	old_tail: usize,
	delta: isize,
}

impl Shift {
	fn new(old: &[u8], new: &[u8]) -> Self {
		let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
		let max = old.len().min(new.len()) - prefix;
		let suffix = old
			.iter()
			.rev()
			.zip(new.iter().rev())
			.take(max)
			.take_while(|(a, b)| a == b)
			.count();
		Self {
			prefix,
			old_tail: old.len() - suffix,
			delta: new.len() as isize - old.len() as isize,
		}
	}

	fn map(&self, off: usize) -> Option<usize> {
		if off <= self.prefix {
			Some(off)
		} else if off >= self.old_tail {
			Some((off as isize + self.delta) as usize)
		} else {
			None
		}
	}
}


struct Hint {
	off: usize,
	label: String,
	kind: InlayHintKind,
}


impl AnalysisState {
	pub fn inlay_hints(&self, text: &str, path: &Path, range: Range) -> Vec<InlayHint> {
		let (Some(fid), Some(cid)) = (self.fid_of(path), self.hir_cid) else {
			return vec![];
		};
		let map = self.files.get(fid).map();
		let old = &map[..map.len().saturating_sub(8)];
		let cre = self.hir_deps.get(cid);

		let mut hints = vec![];
		self.type_hints(cre, fid, old, &mut hints);
		self.param_hints(cre, fid, old, &mut hints);

		let shift = Shift::new(old, text.as_bytes());
		let from = Self::offset_of(text, range.start);
		let to = Self::offset_of(text, range.end);

		let mut seen = HashSet::new();
		hints
			.into_iter()
			.filter_map(|h| {
				let off = shift.map(h.off)?;
				(from <= off && off <= to && seen.insert((off, h.kind == InlayHintKind::TYPE))).then(|| {
					InlayHint {
						position: Self::position_of(text, off),
						padding_right: (h.kind == InlayHintKind::PARAMETER).then_some(true),
						label: InlayHintLabel::String(h.label),
						kind: Some(h.kind),
						text_edits: None,
						tooltip: None,
						padding_left: None,
						data: None,
					}
				})
			})
			.collect()
	}

	/// `: Type` after each local whose type is left to inference.
	fn type_hints(&self, cre: &hir::Krate, fid: u16, old: &[u8], out: &mut Vec<Hint>) {
		let this = self.interner.get("self");
		for (_, table) in cre.local_tables() {
			for var in &table.vars {
				if var.hidden || var.span.fid() != fid || Some(var.name) == this {
					continue;
				}
				let end = var.span.range().end;
				let next = old[end.min(old.len())..]
					.iter()
					.find(|b| !b.is_ascii_whitespace());
				if next == Some(&b':') {
					continue;
				}
				let ty = self.type_name(var.ty);
				let unknown = ty
					.split(|c: char| !(c.is_alphanumeric() || c == '_'))
					.any(|part| part == "_");
				if unknown {
					continue;
				}
				out.push(Hint {
					off: end,
					label: format!(": {ty}"),
					kind: InlayHintKind::TYPE,
				});
			}
		}
	}

	/// `name:` before each argument written in a call's parentheses.
	fn param_hints(&self, cre: &hir::Krate, fid: u16, old: &[u8], out: &mut Vec<Hint>) {
		for id in cre.ids::<hir::Expr>() {
			let (fun, args, iface) = match cre.get(id).kind {
				hir::ExprKind::Call { callee, args } => {
					let callee = match cre.get(callee).kind {
						hir::ExprKind::BoundSelfMethod { callee, .. } => callee,
						_ => callee,
					};
					(cre.get(callee).ety, args, false)
				}
				hir::ExprKind::IfaceCall { fn_ty, args, .. } => (fn_ty, args, true),
				_ => continue,
			};
			let fun = self.deref(fun);
			let fcre = self.hir_deps.get(fun.cid());
			let hir::TypeKind::Fun { args: params, .. } = fcre.get(fun).kind else {
				continue;
			};
			let params: Vec<_> = fcre
				.extra_get(params)
				.filter_map(|p| match *fcre.get(p) {
					hir::Thing::NamedType(name, _) => Some(self.interner.str(name)),
					_ => None,
				})
				.collect();
			let args: Vec<_> = cre.extra_get(args).collect();
			let skip = if args.len() == params.len() {
				0
			} else if !iface && args.len() == params.len() + 1 {
				1
			} else {
				continue;
			};

			for (&arg, name) in args[skip..].iter().zip(&params) {
				let pos = cre.get(arg).pos;
				if pos.fid() != fid || pos.is_builtin() {
					continue;
				}
				let rng = pos.range();
				let before = old[..rng.start.min(old.len())]
					.iter()
					.rev()
					.find(|b| !b.is_ascii_whitespace());
				if !matches!(before, Some(b'(' | b',')) {
					continue;
				}
				if old.get(rng.clone()) == Some(name.as_bytes()) {
					continue;
				}
				out.push(Hint {
					off: rng.start,
					label: format!("{name}:"),
					kind: InlayHintKind::PARAMETER,
				});
			}
		}
	}

	fn offset_of(text: &str, pos: Position) -> usize {
		let mut start = 0;
		for _ in 0..pos.line {
			match text[start..].find('\n') {
				Some(nl) => start += nl + 1,
				None => return text.len(),
			}
		}
		let line = text[start..].split('\n').next().unwrap_or("");
		start + Cursor::byte_col(line, pos.character)
	}

	fn position_of(text: &str, off: usize) -> Position {
		let off = off.min(text.len());
		let head = text.get(..off).unwrap_or(text);
		let line_start = head.rfind('\n').map_or(0, |i| i + 1);
		Position::new(
			head.matches('\n').count() as u32,
			head[line_start..].encode_utf16().count() as u32,
		)
	}
}
