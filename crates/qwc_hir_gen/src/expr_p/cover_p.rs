// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::collections::BTreeMap;

use qwc_hir as hir;

use super::pattern_p::{Pat, PatLow};
use crate::Ctx;


/// Whether patterns together match every value. Each row holds one pattern per column; the first
/// column is split by what its patterns look at, until none is left.
pub struct Cover;

static ANY: Pat = Pat::Any;

impl Cover {
	pub fn all(ctx: &Ctx, pats: &[&Pat], ty: hir::TypeId) -> bool {
		Self::rows(ctx, pats.iter().map(|&pat| vec![pat]).collect(), &[ty])
	}

	fn rows(ctx: &Ctx, rows: Vec<Vec<&Pat>>, tys: &[hir::TypeId]) -> bool {
		let Some((&ty, rest)) = tys.split_first() else {
			return !rows.is_empty();
		};
		let ty = ctx.resolve_infer(ty);
		let kind = ctx.get(ty).kind;
		let rows = Self::alternatives(rows);
		if let hir::TypeKind::ItemVariant { cases, .. } = kind
			&& cases.count() == 0
		{
			return true;
		}
		if rows.is_empty() {
			return false;
		}

		if let Some(inner) = rows.iter().find_map(|row| match row[0] {
			Pat::Behind(_, ty, _) => Some(*ty),
			_ => None,
		}) {
			let tys: Vec<_> = std::iter::once(inner).chain(rest.iter().copied()).collect();
			let split = Self::split(&rows, |pat| match pat {
				Pat::Behind(pat, ..) => Some(vec![&**pat]),
				_ => pat.is_irrefutable().then(|| vec![&ANY]),
			});
			return Self::rows(ctx, split, &tys);
		}

		if rows.iter().any(|row| matches!(row[0], Pat::Member(..)))
			&& let Some(names) = ctx.get_krate(ty.cid()).member_names(ty)
		{
			return (0..names.len() as u32).all(|want| {
				let split = |pat: &Pat| match pat {
					Pat::Member(at, _) => (*at == want).then(Vec::new),
					_ => pat.is_irrefutable().then(Vec::new),
				};
				Self::rows(ctx, Self::split(&rows, split), rest)
			});
		}

		if rows.iter().any(|row| matches!(row[0], Pat::Case { .. })) {
			let hir::TypeKind::ItemVariant { cases, .. } = kind else {
				unreachable!()
			};
			return (0..cases.count()).all(|want| {
				let mut tys: Vec<_> = PatLow::fields(ctx, ty, want)
					.into_iter()
					.map(|(_, ty)| ty)
					.collect();
				let count = tys.len();
				tys.extend(rest);
				let split = Self::split(&rows, |pat| match pat {
					&Pat::Case { case, ref subs, .. } => (case == want).then(|| subs.iter().collect()),
					_ => pat.is_irrefutable().then(|| vec![&ANY; count]),
				});
				Self::rows(ctx, split, &tys)
			});
		}

		if rows.iter().any(|row| matches!(row[0], Pat::Parts(_))) {
			// Only the parts some pattern looks at, since an array may be long.
			let mut looked: BTreeMap<u32, hir::TypeId> = BTreeMap::new();
			for row in &rows {
				if let Pat::Parts(parts) = row[0] {
					looked.extend(parts.iter().map(|part| (part.idx, part.ty)));
				}
			}
			let tys: Vec<_> = looked.values().chain(rest).copied().collect();
			let split = Self::split(&rows, |pat| match pat {
				Pat::Parts(parts) => Some(
					looked
						.keys()
						.map(|&idx| {
							let part = parts.iter().find(|part| part.idx == idx);
							part.map_or(&ANY, |part| &part.pat)
						})
						.collect(),
				),
				_ => pat.is_irrefutable().then(|| vec![&ANY; looked.len()]),
			});
			return Self::rows(ctx, split, &tys);
		}

		if kind == hir::TypeKind::Bool && rows.iter().any(|row| matches!(row[0], Pat::Value(_))) {
			return [true, false].iter().all(|&want| {
				let split = |pat: &Pat| match pat {
					Pat::Value(val) => {
						let is = hir::ExprKind::Const(hir::Const::Bool(want));
						(ctx.cre.get(*val).kind == is).then(Vec::new)
					}
					_ => Some(vec![]),
				};
				Self::rows(ctx, Self::split(&rows, split), rest)
			});
		}

		let split = |pat: &Pat| pat.is_irrefutable().then(Vec::new);
		Self::rows(ctx, Self::split(&rows, split), rest)
	}

	/// `rows` with one row for each alternative of a first pattern.
	fn alternatives(rows: Vec<Vec<&Pat>>) -> Vec<Vec<&Pat>> {
		let mut out = vec![];
		for row in rows {
			match row[0] {
				Pat::Or(alts) => out.extend(alts.iter().map(|alt| {
					let mut row = row.clone();
					row[0] = alt;
					row
				})),
				_ => out.push(row),
			}
		}
		out
	}

	/// The rows whose first pattern `split` keeps, with what it looks at in its place.
	fn split<'p>(
		rows: &[Vec<&'p Pat>],
		split: impl Fn(&'p Pat) -> Option<Vec<&'p Pat>>,
	) -> Vec<Vec<&'p Pat>> {
		rows
			.iter()
			.filter_map(|row| {
				let mut out = split(row[0])?;
				out.extend(&row[1..]);
				Some(out)
			})
			.collect()
	}
}
