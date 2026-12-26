// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_string_interner::StrInterner;

use crate::{
	Body, Callee, Const, Krate, LocalId, MergeInfo, Operand, Place, Projection, Rvalue,
	StatementKind, TerminatorKind, TypeId, TypeKind, Types,
};


/// What is not well formed in the bodies that become code.
pub fn verify(cre: &Krate, sin: &StrInterner) -> Vec<String> {
	let mut faults = vec![];
	for body in &cre.bodies {
		if let Some(sym) = body.sym {
			let mut it = Verify {
				cre,
				body,
				sin,
				at: cre.symbol(sym).name.clone(),
				faults: &mut faults,
			};
			it.body();
		}
	}
	faults
}

struct Verify<'a> {
	cre: &'a Krate,
	body: &'a Body,
	sin: &'a StrInterner,
	at: String,
	faults: &'a mut Vec<String>,
}

impl Verify<'_> {
	fn fault(&mut self, what: String) {
		self.faults.push(format!("{}: {what}", self.at));
	}

	fn body(&mut self) {
		let body = self.body;
		for (idx, local) in body.locals.iter().enumerate() {
			if matches!(
				self.cre.types.kind(local.ty),
				TypeKind::Error | TypeKind::Param { .. }
			) {
				self.fault(format!("_{idx} has no known type"));
			}
		}
		let count = body.blocks.len();
		for (idx, bb) in body.blocks.iter().enumerate() {
			for stmt in &bb.stmts {
				match &stmt.kind {
					StatementKind::Assign { place, rvalue } => {
						let to = self.place(place);
						let from = self.rvalue(rvalue);
						if let (Some(to), Some(from)) = (to, from)
							&& !same_form(&self.cre.types, to, from)
						{
							let show = |ty| self.cre.types.show(self.sin, ty);
							let what = format!("bb{idx}: a {} is set to a {}", show(to), show(from));
							self.fault(what);
						}
					}
					StatementKind::CheckIndex { place, index } => {
						self.place(place);
						self.operand(index);
					}
					StatementKind::Drop { place, .. } => {
						self.place(place);
					}
					StatementKind::StorageLive(_) | StatementKind::StorageDead(_) | StatementKind::Nop => {}
				}
			}
			bb.term.kind.for_each_operand(|op| {
				self.operand(op);
			});
			let merges = match bb.merge {
				Some(MergeInfo::Selection { merge_bb }) => vec![merge_bb],
				Some(MergeInfo::Loop {
					merge_bb,
					continue_bb,
				}) => vec![merge_bb, continue_bb],
				None => vec![],
			};
			for to in bb.term.kind.successors().into_iter().chain(merges) {
				if to.0 as usize >= count {
					self.fault(format!("bb{idx} goes to bb{}, which is not there", to.0));
				}
			}
			self.call(idx, &bb.term.kind);
		}
	}

	fn call(&mut self, idx: usize, term: &TerminatorKind) {
		let TerminatorKind::Call {
			callee: Callee::Fun(callee),
			args,
			..
		} = term
		else {
			return;
		};
		let types = &self.cre.types;
		let sig = self.body.operand_ty(types, callee);
		let TypeKind::Fun { args: params, .. } = types.kind(sig) else {
			return self.fault(format!("bb{idx} calls what is not a function"));
		};
		if params.len() != args.len() {
			self.fault(format!(
				"bb{idx} gives {} arguments for {}",
				args.len(),
				params.len()
			));
			return;
		}
		for (at, (arg, &param)) in args.iter().zip(params).enumerate() {
			let arg = self.body.operand_ty(types, arg);
			if !same_form(types, arg, param) {
				let show = |ty| types.show(self.sin, ty);
				let what = format!(
					"bb{idx}: argument {at} is a {}, not a {}",
					show(arg),
					show(param)
				);
				self.fault(what);
			}
		}
	}

	fn local(&mut self, id: LocalId) {
		if id.0 as usize >= self.body.locals.len() {
			self.fault(format!("_{} is not there", id.0));
		}
	}

	fn place(&mut self, place: &Place) -> Option<TypeId> {
		self.local(place.local);
		for proj in &place.proj {
			if let Projection::Index(idx) = proj {
				self.local(*idx);
			}
		}
		let tys = self.body.place_tys(&self.cre.types, place);
		if tys.len() <= place.proj.len() {
			let ty = self.cre.types.show(self.sin, tys[tys.len() - 1]);
			self.fault(format!("no {:?} in a {ty}", place.proj[tys.len() - 1]));
			return None;
		}
		tys.last().copied()
	}

	fn operand(&mut self, op: &Operand) -> Option<TypeId> {
		match op {
			Operand::Copy(place) | Operand::Move(place) => self.place(place),
			Operand::Const(val) => {
				if let Const::Open | Const::Aggregate(..) | Const::Repeat(_) = val.val {
					self.fault(format!("{:?} among operands", val.val));
				}
				Some(val.ty)
			}
		}
	}

	/// The type of `rvalue`, if it says one.
	fn rvalue(&mut self, rvalue: &Rvalue) -> Option<TypeId> {
		rvalue.for_each_operand(|op| {
			self.operand(op);
		});
		match rvalue {
			Rvalue::Use(op) => self.operand(op),
			Rvalue::Ref { place, .. } | Rvalue::Atomic { place, .. } => {
				self.place(place);
				None
			}
			Rvalue::Reborrow { place, .. } => self.place(place),
			_ => None,
		}
	}
}

/// Whether values of these types are held in the same way: how a reference borrows does not matter.
pub(crate) fn same_form(types: &Types, a: TypeId, b: TypeId) -> bool {
	if a == b {
		return true;
	}
	match (types.kind(a), types.kind(b)) {
		(
			TypeKind::Ref {
				to: a, space: at, ..
			}
			| TypeKind::Ptr {
				to: a, space: at, ..
			},
			TypeKind::Ref {
				to: b, space: bt, ..
			}
			| TypeKind::Ptr {
				to: b, space: bt, ..
			},
		) => at == bt && same_form(types, *a, *b),
		(TypeKind::Never, _) | (_, TypeKind::Never) => true,
		_ => false,
	}
}
