// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::str::FromStr;

use qwc_arena::Files;
use qwc_diagnostic::{Label, Message, Span, Summary, msg::*};
use qwc_hir::{self as hir, Const, Deps, PrimTypes};
use rustc_apfloat::ieee;
use rustc_hash::{FxHashMap, FxHashSet};


#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LitVarKind {
	Int,
	Float,
}

#[derive(Copy, Clone, Debug)]
enum LitVarEntry {
	Root {
		#[allow(unused)]
		kind: LitVarKind,
		resolved: Option<hir::TypeId>,
	},
	Link(u32),
}

#[derive(Clone, Debug)]
pub struct PendingIntLit {
	pub expr_id: hir::ExprId,
	pub span: Span,
}

#[derive(Clone, Debug)]
pub struct PendingFloatLit {
	pub expr_id: hir::ExprId,
	pub span: Span,
}


/// Union-Find table for Kademe A literal type inference (`{integer}` / `{float}`).
#[derive(Default)]
pub struct LitInferTable {
	vars: Vec<LitVarEntry>,
	pub int_lits: Vec<PendingIntLit>,
	/// The ones of `int_lits` with a `-` before them.
	pub negated: FxHashSet<hir::ExprId>,
	pub float_lits: Vec<PendingFloatLit>,
	/// Types of `[..]` literals that are arrays unless a vector is expected.
	open_seqs: Vec<hir::TypeId>,
	seqs: FxHashMap<hir::TypeId, hir::TypeId>,
}

impl LitInferTable {
	pub fn new_int(&mut self) -> u32 {
		let id = self.vars.len() as u32;
		self.vars.push(LitVarEntry::Root {
			kind: LitVarKind::Int,
			resolved: None,
		});
		id
	}

	pub fn new_float(&mut self) -> u32 {
		let id = self.vars.len() as u32;
		self.vars.push(LitVarEntry::Root {
			kind: LitVarKind::Float,
			resolved: None,
		});
		id
	}

	pub fn find(&mut self, mut id: u32) -> u32 {
		let mut root = id;
		while let LitVarEntry::Link(parent) = self.vars[root as usize] {
			root = parent;
		}
		while let LitVarEntry::Link(parent) = self.vars[id as usize] {
			self.vars[id as usize] = LitVarEntry::Link(root);
			id = parent;
		}
		root
	}

	pub fn resolve(&mut self, id: u32) -> Option<hir::TypeId> {
		let root = self.find(id);
		match self.vars[root as usize] {
			LitVarEntry::Root { resolved, .. } => resolved,
			LitVarEntry::Link(_) => unreachable!(),
		}
	}

	pub fn new_seq(&mut self, ty: hir::TypeId) {
		self.open_seqs.push(ty);
	}

	pub fn is_open_seq(&self, ty: hir::TypeId) -> bool {
		self.open_seqs.contains(&ty)
	}

	pub fn seq_mark(&self) -> usize {
		self.open_seqs.len()
	}

	/// The literals made since `mark` stay arrays.
	pub fn close_seqs(&mut self, mark: usize) {
		self.open_seqs.truncate(mark);
	}

	/// The literal type `ty` becomes `target`.
	pub fn bind_seq(&mut self, ty: hir::TypeId, target: hir::TypeId) {
		self.open_seqs.retain(|&seq| seq != ty);
		self.seqs.insert(ty, target);
	}

	/// Two literals of one type: the second follows the first, and both are arrays if one is.
	pub fn unify_seqs(&mut self, a: hir::TypeId, b: hir::TypeId) {
		if self.is_open_seq(a) && self.is_open_seq(b) {
			self.bind_seq(b, a);
		} else {
			self.open_seqs.retain(|&seq| seq != a && seq != b);
		}
	}

	pub fn resolve_seq(&self, mut ty: hir::TypeId) -> hir::TypeId {
		while let Some(&target) = self.seqs.get(&ty) {
			ty = target;
		}
		ty
	}

	/// Unifies two inference variables of the same kind.
	/// Returns `Err((t1, t2))` if both are already bound to concrete types that need matching.
	pub fn unify_vars(&mut self, a: u32, b: u32) -> Result<(), (hir::TypeId, hir::TypeId)> {
		let ra = self.find(a);
		let rb = self.find(b);
		if ra == rb {
			return Ok(());
		}

		let (
			LitVarEntry::Root {
				kind,
				resolved: res_a,
			},
			LitVarEntry::Root {
				resolved: res_b, ..
			},
		) = (self.vars[ra as usize], self.vars[rb as usize])
		else {
			unreachable!()
		};

		match (res_a, res_b) {
			(Some(t1), Some(t2)) => Err((t1, t2)),
			(Some(t), None) | (None, Some(t)) => {
				self.vars[ra as usize] = LitVarEntry::Root {
					kind,
					resolved: Some(t),
				};
				self.vars[rb as usize] = LitVarEntry::Link(ra);
				Ok(())
			}
			(None, None) => {
				self.vars[rb as usize] = LitVarEntry::Link(ra);
				Ok(())
			}
		}
	}

	/// Binds an inference variable to a concrete type.
	/// Returns `Err(existing)` if already bound to a concrete type.
	pub fn unify_concrete(&mut self, id: u32, ty: hir::TypeId) -> Result<(), hir::TypeId> {
		let root = self.find(id);
		match &mut self.vars[root as usize] {
			LitVarEntry::Root { resolved, .. } => {
				if let Some(existing) = *resolved {
					Err(existing)
				} else {
					*resolved = Some(ty);
					Ok(())
				}
			}
			LitVarEntry::Link(_) => unreachable!(),
		}
	}
}


/// The digits of a number without `_`, and their radix.
pub fn split_radix(clean: &str) -> (u32, &str) {
	if let Some(d) = clean
		.strip_prefix("0x")
		.or_else(|| clean.strip_prefix("0X"))
	{
		(16, d)
	} else if let Some(d) = clean
		.strip_prefix("0b")
		.or_else(|| clean.strip_prefix("0B"))
	{
		(2, d)
	} else if let Some(d) = clean
		.strip_prefix("0o")
		.or_else(|| clean.strip_prefix("0O"))
	{
		(8, d)
	} else {
		(10, clean)
	}
}

/// The integer that `clean` spells, if a type of `bits` bits has it. After a `-` the smallest value
/// of a signed type fits too, and is its own negative.
pub fn parse_int(clean: &str, bits: u16, signed: bool, negated: bool) -> Option<Const> {
	let (radix, digits) = split_radix(clean);
	let val = u128::from_str_radix(digits, radix).ok()?;
	if !signed {
		return Const::uint(bits, val);
	}
	if negated && val == 1 << (bits - 1) {
		return Const::int(bits, true, i128::MIN >> (128 - bits));
	}
	Const::int(bits, true, i128::try_from(val).ok()?)
}

fn get_type_kind(cre: &hir::Krate, ideps: &Deps, ty: hir::TypeId) -> hir::TypeKind {
	if ty.cid() == cre.cid() {
		cre.get(ty).kind
	} else {
		ideps.get(ty.cid()).get(ty).kind
	}
}

/// Finalizes (zonks) all `{integer}` and `{float}` inference variables in the crate:
/// 1. Converts pending untyped integer/float literals to their resolved concrete `Const`
///    (defaulting unresolved ones to `i32` / `f32`) with overflow checking.
/// 2. Replaces every `TypeKind::InferInt` / `TypeKind::InferFloat` in-place with its concrete `TypeKind`.
pub fn zonk_krate(
	cre: &mut hir::Krate,
	ideps: &Deps,
	far: &Files,
	prims: &PrimTypes,
	table: &mut LitInferTable,
	sum: &mut Summary,
) {
	// Zonk pending untyped integer literals
	let int_lits = std::mem::take(&mut table.int_lits);
	for lit in int_lits {
		let expr_ty = cre.get(lit.expr_id).ety;
		let target_ty = match get_type_kind(cre, ideps, expr_ty) {
			hir::TypeKind::InferInt(v) => table.resolve(v).unwrap_or(prims.ty_i32),
			_ => expr_ty,
		};
		let target_kind = get_type_kind(cre, ideps, target_ty);

		let clean = lit.span.str(far).replace('_', "");
		let (bits, signed) = match target_kind {
			hir::TypeKind::Int(bits, signed) => (bits, signed),
			hir::TypeKind::ArchInt(signed) => (ideps.size_bits(), signed),
			_ => (32, true),
		};
		let parsed = parse_int(&clean, bits, signed, table.negated.contains(&lit.expr_id));

		match parsed {
			Some(c) => {
				cre.get_mut(lit.expr_id).kind = hir::ExprKind::Const(c);
			}
			None => {
				sum.add(Message::error(
					CANNOT_CONVERT_TO_INT,
					Label::new_pos(lit.span),
				));
			}
		}
	}

	// Zonk pending untyped float literals
	let float_lits = std::mem::take(&mut table.float_lits);
	for lit in float_lits {
		let expr_ty = cre.get(lit.expr_id).ety;
		let target_ty = match get_type_kind(cre, ideps, expr_ty) {
			hir::TypeKind::InferFloat(v) => table.resolve(v).unwrap_or(prims.ty_f32),
			_ => expr_ty,
		};
		let target_kind = get_type_kind(cre, ideps, target_ty);

		let clean = lit.span.str(far).replace('_', "");

		let parsed: Option<Const> = match target_kind {
			hir::TypeKind::Float(16) => ieee::Half::from_str(&clean).ok().map(Const::F16),
			hir::TypeKind::Float(32) => ieee::Single::from_str(&clean).ok().map(Const::F32),
			hir::TypeKind::Float(64) => ieee::Double::from_str(&clean).ok().map(Const::F64),
			hir::TypeKind::Float(128) => ieee::Quad::from_str(&clean).ok().map(Const::F128),
			_ => ieee::Single::from_str(&clean).ok().map(Const::F32),
		};

		match parsed {
			Some(c) => {
				cre.get_mut(lit.expr_id).kind = hir::ExprKind::Const(c);
			}
			None => {
				sum.add(Message::error(
					CANNOT_CONVERT_TO_FLOAT,
					Label::new_pos(lit.span),
				));
			}
		}
	}

	for &ty in table.seqs.keys() {
		cre.get_mut(ty).kind = get_type_kind(cre, ideps, table.resolve_seq(ty));
	}

	// Replace all InferInt / InferFloat types in-place with concrete TypeKinds
	let n_types = cre.len::<hir::Type>();
	for idx in 0..n_types {
		let ty_id = cre.id_at::<hir::Type>(idx);
		let resolved_kind = match cre.get(ty_id).kind {
			hir::TypeKind::InferInt(v) => {
				let target_ty = table.resolve(v).unwrap_or(prims.ty_i32);
				Some(get_type_kind(cre, ideps, target_ty))
			}
			hir::TypeKind::InferFloat(v) => {
				let target_ty = table.resolve(v).unwrap_or(prims.ty_f32);
				Some(get_type_kind(cre, ideps, target_ty))
			}
			_ => None,
		};

		if let Some(concrete_kind) = resolved_kind {
			cre.get_mut(ty_id).kind = concrete_kind;
		}
	}
}
