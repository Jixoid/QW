// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


//! Whole-crate checks for dialect restrictions that need more than one item at a time.


use qwc_ast as ast;
use qwc_diagnostic::{
	Label, Message, Summary,
	msg::{
		RECURSIVE_CALLS_NOT_ALLOWED_IN_DIALECT, RECURSIVE_TYPES_NOT_ALLOWED_IN_DIALECT,
		X_IS_NOT_AVAILABLE_IN_X_SHADERS,
	},
	send_err,
};
use qwc_hir::{self as hir, Deps};
use qwc_string_interner::StrInterner;
use qwc_target::DialectOption;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::hgen::CacheMap;


pub struct DialectCheck<'a> {
	pub cre: &'a hir::Krate,
	pub deps: &'a Deps,
	pub src: &'a ast::Krate,
	pub sin: &'a StrInterner,
	pub cmap: &'a CacheMap,
}


/// DFS colors for cycle detection.
#[derive(Copy, Clone, PartialEq, Eq)]
enum Mark {
	Active,
	Done,
}


impl DialectCheck<'_> {
	pub fn run(&self, dialect: DialectOption, sum: &mut Summary) {
		if dialect.contains(DialectOption::DENY_RECURSIVE_CALLS) {
			self.check_recursive_calls(sum);
		}
		if dialect.contains(DialectOption::DENY_RECURSIVE_TYPES) {
			self.check_recursive_types(sum);
		}
		self.check_stages(sum);
	}

	/// Built-in inputs, `discard`, derivatives, barriers and workgroup memory are reported where
	/// an entry point of another stage reaches them.
	fn check_stages(&self, sum: &mut Summary) {
		let mut reported = FxHashSet::default();
		for entry in self.cre.ids::<hir::Item>() {
			let Some(stage) = hir::ShaderStage::of(self.cre.get(entry).attr) else {
				continue;
			};
			let mut seen = FxHashSet::default();
			let mut funs = vec![entry];
			while let Some(fun) = funs.pop() {
				if !seen.insert(fun) {
					continue;
				}
				let hir::ItemKind::Function {
					expr: Some(body), ..
				} = self.cre.get(fun).kind
				else {
					continue;
				};
				funs.extend(self.callees(body));

				let mut stack = vec![body];
				while let Some(id) = stack.pop() {
					let expr = self.cre.get(id);
					let need = match expr.kind {
						hir::ExprKind::GpuBuiltin(b) => b.input_stage().map(|s| (b.name(), s)),
						hir::ExprKind::GpuDiscard => Some(("discard", hir::ShaderStage::Fragment)),
						hir::ExprKind::GpuBarrier(_) => Some(("barrier", hir::ShaderStage::Compute)),
						hir::ExprKind::GlobalRef(item)
							if item.cid() == self.cre.cid()
								&& self.cre.get(item).attr.contains(hir::ItemAttr::Workgroup) =>
						{
							Some(("workgroup memory", hir::ShaderStage::Compute))
						}
						hir::ExprKind::FloatFn(
							op @ (hir::FloatFn::Fwidth | hir::FloatFn::Dpdx | hir::FloatFn::Dpdy),
							_,
						) => {
							let name = match op {
								hir::FloatFn::Fwidth => "fwidth",
								hir::FloatFn::Dpdx => "dpdx",
								_ => "dpdy",
							};
							Some((name, hir::ShaderStage::Fragment))
						}
						hir::ExprKind::Texture {
							op: op @ (hir::TexOp::Sample | hir::TexOp::SampleCmp),
							..
						} => {
							let name = if op == hir::TexOp::Sample {
								"sample"
							} else {
								"sample_cmp"
							};
							Some((name, hir::ShaderStage::Fragment))
						}
						_ => None,
					};
					if let Some((name, need)) = need
						&& need != stage
						&& reported.insert(id)
					{
						send_err!(
							sum,
							Message::error(
								X_IS_NOT_AVAILABLE_IN_X_SHADERS.args(&[name, stage.name()]),
								Label::new_pos(expr.pos)
							)
						);
					}
					expr
						.kind
						.for_each_child(self.cre, |child| stack.push(child));
				}
			}
		}
	}

	fn krate(&self, cid: hir::CID) -> &hir::Krate {
		if cid == self.cre.cid() {
			self.cre
		} else {
			self.deps.get(cid)
		}
	}

	fn path_name(&self, path: hir::DefPathId) -> String {
		match *self.krate(path.cid()).get(path) {
			hir::DefPath::Root(name) | hir::DefPath::Path { name, .. } => self.sin.str(name).to_string(),
			hir::DefPath::Spec { base, .. } | hir::DefPath::Impl { base, .. } => self.path_name(base),
			hir::DefPath::Closure { .. } => "<closure>".to_string(),
			hir::DefPath::AnonymousTuple(..) => "<tuple>".to_string(),
		}
	}


	// Calls

	/// The functions of this crate that `body` refers to.
	fn callees(&self, body: hir::ExprId) -> Vec<hir::ItemId> {
		let mut out = Vec::new();
		let mut stack = vec![body];
		while let Some(id) = stack.pop() {
			let expr = self.cre.get(id);
			if let hir::ExprKind::GlobalRef(item) = expr.kind
				&& item.cid() == self.cre.cid()
				&& matches!(self.cre.get(item).kind, hir::ItemKind::Function { .. })
			{
				out.push(item);
			}
			expr
				.kind
				.for_each_child(self.cre, |child| stack.push(child));
		}
		out
	}

	fn check_recursive_calls(&self, sum: &mut Summary) {
		// Functions in crate order, so diagnostics come out in a stable order.
		let mut roots = Vec::new();
		let mut graph: FxHashMap<hir::ItemId, Vec<hir::ItemId>> = FxHashMap::default();
		for item in self.cre.ids::<hir::Item>() {
			if let hir::ItemKind::Function {
				expr: Some(body), ..
			} = self.cre.get(item).kind
			{
				roots.push(item);
				graph.insert(item, self.callees(body));
			}
		}

		let positions: FxHashMap<hir::ItemId, ast::ItemId> = self
			.cmap
			.cache_item
			.iter()
			.filter_map(|(&ast_id, &hir_id)| hir_id.map(|h| (h, ast_id)))
			.collect();

		// Iterative DFS; a back edge to an active function closes a cycle.
		let mut marks: FxHashMap<hir::ItemId, Mark> = FxHashMap::default();
		let mut reported: FxHashSet<hir::ItemId> = FxHashSet::default();

		for root in roots {
			if marks.contains_key(&root) {
				continue;
			}
			let mut stack = vec![(root, 0usize)];
			marks.insert(root, Mark::Active);

			while let Some(&mut (node, ref mut next)) = stack.last_mut() {
				let succs = &graph[&node];
				if *next < succs.len() {
					let succ = succs[*next];
					*next += 1;
					match marks.get(&succ) {
						Some(Mark::Active) => {
							if reported.insert(succ) {
								self.report_call_cycle(sum, succ, &positions);
							}
						}
						Some(Mark::Done) => {}
						None if graph.contains_key(&succ) => {
							marks.insert(succ, Mark::Active);
							stack.push((succ, 0));
						}
						None => {}
					}
				} else {
					marks.insert(node, Mark::Done);
					stack.pop();
				}
			}
		}
	}

	fn report_call_cycle(
		&self,
		sum: &mut Summary,
		item: hir::ItemId,
		positions: &FxHashMap<hir::ItemId, ast::ItemId>,
	) {
		let it = self.cre.get(item);
		let name = it
			.name
			.map(|n| self.sin.str(n).to_string())
			.unwrap_or_else(|| self.path_name(it.path));
		let msg = RECURSIVE_CALLS_NOT_ALLOWED_IN_DIALECT.args(&[&name]);

		match positions.get(&item) {
			Some(&ast_id) => send_err!(
				sum,
				Message::error(msg, Label::new_pos(self.src.get(ast_id).pos))
			),
			None => send_err!(sum, Message::error_nopos(msg)),
		}
	}


	// Types

	/// Types directly contained in `ty` (fields, elements, pointees).
	fn components(&self, ty: hir::TypeId) -> Vec<hir::TypeId> {
		let krate = self.krate(ty.cid());
		use hir::TypeKind::*;
		match krate.get(ty).kind {
			ItemStruct { fields, .. } | Struct(fields) => krate
				.extra_get(fields)
				.filter_map(|id| match *krate.get(id) {
					hir::Thing::NamedType(_, kind) => Some(kind),
					_ => None,
				})
				.collect(),
			ItemTuple { fields, .. } | Tuple(fields) => krate.extra_get(fields).collect(),
			Ref { kind, .. } | Ptr { kind, .. } | Array(kind, _) | Slice(kind) => vec![kind],
			ItemVariant { cases, .. } => krate
				.extra_get(cases)
				.filter_map(|id| match *krate.get(id) {
					hir::Thing::Case(_, payload, _) => Some(payload),
					_ => None,
				})
				.collect(),
			_ => vec![],
		}
	}

	fn check_recursive_types(&self, sum: &mut Summary) {
		let positions: FxHashMap<hir::TypeId, ast::TypeId> = self
			.cmap
			.cache_type
			.iter()
			.map(|(&ast_id, &hir_id)| (hir_id, ast_id))
			.collect();

		for ty in self.cre.ids::<hir::Type>() {
			let (hir::TypeKind::ItemStruct { path, .. } | hir::TypeKind::ItemTuple { path, .. }) =
				self.cre.get(ty).kind
			else {
				continue;
			};

			// Does `ty` reach itself through its components?
			let mut seen = FxHashSet::default();
			let mut stack = self.components(ty);
			let mut recursive = false;
			while let Some(next) = stack.pop() {
				if next == ty {
					recursive = true;
					break;
				}
				if seen.insert(next) {
					stack.extend(self.components(next));
				}
			}
			if !recursive {
				continue;
			}

			let msg = RECURSIVE_TYPES_NOT_ALLOWED_IN_DIALECT.args(&[&self.path_name(path)]);
			match positions.get(&ty) {
				Some(&ast_id) => send_err!(
					sum,
					Message::error(msg, Label::new_pos(self.src.get(ast_id).pos))
				),
				None => send_err!(sum, Message::error_nopos(msg)),
			}
		}
	}
}
