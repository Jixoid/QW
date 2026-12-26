// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_hir::{self as hir, DefPathId, TypeId, TypeKind};
use rustc_hash::FxHashSet;

use crate::krate_of;


/// Whether an argument in `path` still names a parameter of a generic block, or one of `templates`,
/// the types of such blocks, which stand for the instances over their own parameters.
pub fn mentions_param(
	cre: &hir::Krate,
	deps: &hir::Deps,
	templates: &FxHashSet<TypeId>,
	path: DefPathId,
) -> bool {
	let owner = krate_of(cre, deps, path.cid());
	let hir::DefPath::Spec { base, args, .. } = *owner.get(path) else {
		return false;
	};
	mentions_param(cre, deps, templates, base)
		|| krate_of(cre, deps, args.cid())
			.extra_any_get(args)
			.any(|arg| match arg.kind() {
				hir::id::NodeKind::Type => param_in(cre, deps, templates, TypeId::from_any(arg)),
				hir::id::NodeKind::Expr => {
					let id = hir::ExprId::from_any(arg);
					param_in_expr(cre, deps, id)
				}
				_ => false,
			})
}

fn param_in(cre: &hir::Krate, deps: &hir::Deps, templates: &FxHashSet<TypeId>, ty: TypeId) -> bool {
	if templates.contains(&ty) {
		return true;
	}
	let owner = krate_of(cre, deps, ty.cid());
	let node = owner.get(ty);
	match node.kind {
		TypeKind::GenericType { .. } | TypeKind::GenericSelfType | TypeKind::AssociatedType { .. } => {
			true
		}
		TypeKind::Ref { kind, .. }
		| TypeKind::Ptr { kind, .. }
		| TypeKind::Slice(kind)
		| TypeKind::Range(kind)
		| TypeKind::VScale(kind) => param_in(cre, deps, templates, kind),
		// Its `Self` is whatever stands behind it.
		TypeKind::DynTrait(kind, types) => {
			let of_self = |ty: TypeId| match krate_of(cre, deps, ty.cid()).get(ty).kind {
				TypeKind::GenericSelfType => true,
				TypeKind::Ref { kind, .. } => matches!(
					krate_of(cre, deps, kind.cid()).get(kind).kind,
					TypeKind::GenericSelfType
				),
				_ => false,
			};
			let args = krate_of(cre, deps, kind.cid())
				.get(kind)
				.path()
				.and_then(|path| match *krate_of(cre, deps, path.cid()).get(path) {
					hir::DefPath::Spec { args, .. } => Some(args),
					_ => None,
				});
			args.is_some_and(|args| {
				krate_of(cre, deps, args.cid())
					.extra_any_get(args)
					.any(|arg| match arg.kind() {
						hir::id::NodeKind::Type => {
							let ty = TypeId::from_any(arg);
							!of_self(ty) && param_in(cre, deps, templates, ty)
						}
						hir::id::NodeKind::Expr => param_in_expr(cre, deps, hir::ExprId::from_any(arg)),
						_ => false,
					})
			}) || owner.extra_get(types).any(|id| match *owner.get(id) {
				hir::Thing::NamedType(_, ty) => param_in(cre, deps, templates, ty),
				_ => false,
			})
		}
		TypeKind::Array(kind, len) | TypeKind::Vector(kind, len) => {
			param_in(cre, deps, templates, kind) || param_in_expr(cre, deps, len)
		}
		TypeKind::Tuple(items) => owner
			.extra_get(items)
			.any(|ty| param_in(cre, deps, templates, ty)),
		TypeKind::Fun { args, ret, .. } => {
			param_in(cre, deps, templates, ret)
				|| owner.extra_get(args).any(|id| match *owner.get(id) {
					hir::Thing::NamedType(_, ty) => param_in(cre, deps, templates, ty),
					_ => false,
				})
		}
		_ => node
			.path()
			.is_some_and(|path| mentions_param(cre, deps, templates, path)),
	}
}

fn param_in_expr(cre: &hir::Krate, deps: &hir::Deps, id: hir::ExprId) -> bool {
	let owner = krate_of(cre, deps, id.cid());
	let node = owner.get(id);
	if matches!(node.kind, hir::ExprKind::GenericExpr { .. }) {
		return true;
	}
	let mut found = false;
	node
		.kind
		.for_each_child(owner, |id| found |= param_in_expr(cre, deps, id));
	found
}
