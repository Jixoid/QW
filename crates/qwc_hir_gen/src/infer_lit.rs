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
	pub float_lits: Vec<PendingFloatLit>,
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


fn split_radix(clean: &str) -> (u32, &str) {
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
		let (radix, digits) = split_radix(&clean);

		let parsed: Option<Const> = match target_kind {
			hir::TypeKind::Int(8, false) => u8::from_str_radix(digits, radix).ok().map(Const::U8),
			hir::TypeKind::Int(16, false) => u16::from_str_radix(digits, radix).ok().map(Const::U16),
			hir::TypeKind::Int(32, false) => u32::from_str_radix(digits, radix).ok().map(Const::U32),
			hir::TypeKind::Int(64, false) | hir::TypeKind::ArchInt(false) => {
				u64::from_str_radix(digits, radix).ok().map(Const::U64)
			}
			hir::TypeKind::Int(128, false) => u128::from_str_radix(digits, radix).ok().map(Const::U128),

			hir::TypeKind::Int(8, true) => i8::from_str_radix(digits, radix).ok().map(Const::I8),
			hir::TypeKind::Int(16, true) => i16::from_str_radix(digits, radix).ok().map(Const::I16),
			hir::TypeKind::Int(32, true) => i32::from_str_radix(digits, radix).ok().map(Const::I32),
			hir::TypeKind::Int(64, true) | hir::TypeKind::ArchInt(true) => {
				i64::from_str_radix(digits, radix).ok().map(Const::I64)
			}
			hir::TypeKind::Int(128, true) => i128::from_str_radix(digits, radix).ok().map(Const::I128),

			_ => i32::from_str_radix(digits, radix).ok().map(Const::I32),
		};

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
