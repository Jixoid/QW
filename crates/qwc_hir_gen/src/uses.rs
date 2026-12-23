// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_ast::Ident;
use qwc_diagnostic::Span;
use qwc_hir as hir;
use qwc_resolve::UseDef;
use qwc_string_interner::Sid;

use crate::Ctx;


/// What the names that only types can settle refer to, for tools; the resolver notes the others.
impl Ctx<'_, '_, '_, '_> {
	pub(crate) fn note_place(&self, name: Ident, def: Span) {
		self.scp.note_use(name, || UseDef::Place(def));
	}

	/// `name` is the field, case or trait method `sid` of `ty`.
	pub(crate) fn note_member(&self, name: Ident, ty: hir::TypeId, sid: Sid) {
		self.scp.note_use(name, || UseDef::Member(ty, sid));
	}

	/// `name` is the parameter of that name of the function type `fn_ty`.
	pub(crate) fn note_param(&self, name: Ident, fn_ty: hir::TypeId) {
		let hir::TypeKind::Fun { args, .. } = self.get(fn_ty).kind else {
			return;
		};
		let krate = self.get_krate(fn_ty.cid());
		let named = |id: &hir::ThingId| matches!(*krate.get(*id), hir::Thing::NamedType(param, _) if param == name.sid());
		if let Some(param) = krate.extra_get(args).find(named) {
			self.scp.note_use(name, || UseDef::Node(param.to_any()));
		}
	}

	/// `name` reached `callee`, as a method or a case.
	pub(crate) fn note_callee(&self, name: Ident, callee: hir::ExprId) {
		if !self.scp.has_uses() {
			return;
		}
		let expr = self.cre.get(callee);
		match expr.kind {
			hir::ExprKind::GlobalRef(item) => {
				self.scp.note_use(name, || UseDef::Node(item.to_any()));
			}
			hir::ExprKind::BoundSelfMethod { callee, .. } => self.note_callee(name, callee),
			hir::ExprKind::TraitMethod { trait_ty: ty, .. }
			| hir::ExprKind::BoundIfaceMethod { iface_ty: ty, .. } => {
				self.note_member(name, ty, name.sid());
			}
			hir::ExprKind::GenericRaw { kind, .. } => self.note_callee(name, kind),
			_ => self.note_member(name, expr.ety, name.sid()),
		}
	}
}
