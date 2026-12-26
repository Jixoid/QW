// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_lir::{Const, Doms, Expr, Inst, Krate, SSA, TypeId, TypeKind, Value};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
	consts,
	fun::{Fun, Phi, Subst, parts, same_type, values},
};


/// Arrays longer than this stay in memory.
const MAX_LEN: usize = 32;

/// Turns variables into values where every use of them is known.
pub fn promote(cre: &mut Krate, fun: &mut Fun, typed: bool) -> bool {
	let mut changed = false;
	while split(cre, fun) {
		changed = true;
	}
	changed |= whole_vectors(cre, fun);
	changed |= to_values(cre, fun, typed);
	while split_phis(cre, fun) {
		changed = true;
	}
	changed
}


/// The types of the variables, less the ones for which `bad` finds a use.
fn variables(fun: &Fun) -> FxHashMap<SSA, TypeId> {
	(fun.blocks.iter().flat_map(|blk| &blk.insts))
		.filter_map(|inst| match inst.kind {
			Expr::StackAlloca { kind } => Some((inst.dest?, kind)),
			_ => None,
		})
		.collect()
}

/// Leaves in `vars` those that are used only by instructions `fits` is true for.
fn keep(
	cre: &Krate,
	fun: &Fun,
	vars: &mut FxHashMap<SSA, TypeId>,
	fits: impl Fn(&Expr, SSA, TypeId) -> bool,
) {
	let drop = |val: Value, vars: &mut FxHashMap<SSA, TypeId>| {
		if let Value::SSA(ssa) = val {
			vars.remove(&ssa);
		}
	};
	for blk in &fun.blocks {
		blk
			.phis
			.iter()
			.flat_map(|phi| &phi.args)
			.for_each(|it| drop(it.1, vars));
		blk.term.value().into_iter().for_each(|val| drop(val, vars));
		for inst in &blk.insts {
			inst.kind.for_each_value(cre, |val| {
				if let Value::SSA(ssa) = val
					&& let Some(&ty) = vars.get(&ssa)
					&& !fits(&inst.kind, ssa, ty)
				{
					vars.remove(&ssa);
				}
			});
		}
	}
}

/// Whether `expr` reads or writes all of the variable `var`.
fn is_whole(cre: &Krate, expr: &Expr, var: SSA, ty: TypeId) -> bool {
	match *expr {
		Expr::HeapLoad {
			kind,
			volatile: false,
			..
		} => same_type(cre, kind, ty),
		Expr::HeapStore {
			kind,
			value,
			volatile: false,
			..
		} => same_type(cre, kind, ty) && value != var.into(),
		_ => false,
	}
}

/// The part of a variable of the type `ty` that `expr` gives the address of, if it is known.
fn part(cre: &Krate, expr: &Expr, ty: TypeId) -> Option<u32> {
	match *expr {
		Expr::Gep { kind, idx, .. } if same_type(cre, kind, ty) => Some(idx),
		Expr::GepDyn {
			kind,
			idx: Value::Const(Const::Int { val, .. }),
			..
		} => {
			let parts = parts(cre, ty)?;
			let idx = usize::try_from(val).ok()?;
			parts
				.get(idx)
				.is_some_and(|&part| same_type(cre, kind, part))
				.then_some(idx as u32)
		}
		_ => None,
	}
}

/// Makes a variable of each part of a struct or array.
fn split(cre: &mut Krate, fun: &mut Fun) -> bool {
	let mut vars = variables(fun);
	vars.retain(|_, ty| match cre.get(*ty).kind {
		TypeKind::Struct(..) => true,
		TypeKind::Array(_, len) => len as usize <= MAX_LEN,
		_ => false,
	});
	keep(cre, fun, &mut vars, |expr, var, ty| {
		is_whole(cre, expr, var, ty) || part(cre, expr, ty).is_some()
	});
	if vars.is_empty() {
		return false;
	}

	let mut places: FxHashMap<SSA, Vec<(SSA, TypeId)>> = FxHashMap::default();
	for blk in &fun.blocks {
		for inst in &blk.insts {
			if let Some(var) = inst.dest
				&& let Some(&ty) = vars.get(&var)
			{
				places.insert(
					var,
					parts(cre, ty)
						.unwrap()
						.into_iter()
						.map(|ty| (SSA::new(0), ty))
						.collect(),
				);
			}
		}
	}
	for place in places.values_mut().flatten() {
		place.0 = fun.fresh();
	}

	let mut subst = Subst::default();
	for at in 0..fun.blocks.len() {
		let mut out = vec![];
		for inst in std::mem::take(&mut fun.blocks[at].insts) {
			let of = |val: Value| match val {
				Value::SSA(ssa) => places.get(&ssa),
				_ => None,
			};
			match inst.kind {
				Expr::StackAlloca { .. } if places.contains_key(&inst.dest.unwrap()) => {
					out.extend(
						places[&inst.dest.unwrap()]
							.iter()
							.map(|&(place, kind)| Inst {
								kind: Expr::StackAlloca { kind },
								dest: Some(place),
							}),
					);
				}
				Expr::Gep { target, .. } | Expr::GepDyn { target, .. } if let Some(places) = of(target) => {
					let idx = part(cre, &inst.kind, vars[&ssa_of(target)]).unwrap();
					subst
						.0
						.insert(inst.dest.unwrap(), places[idx as usize].0.into());
				}
				Expr::HeapLoad { target, kind, .. } if let Some(places) = of(target) => {
					let mut args = vec![];
					for &(place, kind) in places {
						let dest = fun.next;
						fun.next += 1;
						args.push(SSA::new(dest).into());
						out.push(load(place, kind, SSA::new(dest)));
					}
					let args = values(cre, &args);
					out.push(Inst {
						kind: Expr::Construct { kind, args },
						dest: inst.dest,
					});
				}
				Expr::HeapStore { target, value, .. } if let Some(places) = of(target) => {
					for (idx, &(place, kind)) in places.iter().enumerate() {
						let dest = SSA::new(fun.next);
						fun.next += 1;
						let idx = idx as u32;
						out.push(Inst {
							kind: Expr::Extract {
								kind,
								val: value,
								idx,
							},
							dest: Some(dest),
						});
						out.push(store(place, kind, dest.into()));
					}
				}
				_ => out.push(inst),
			}
		}
		fun.blocks[at].insts = out;
	}
	fun.replace(cre, &subst);
	true
}

/// Makes a phi of each part of a phi of structs.
fn split_phis(cre: &mut Krate, fun: &mut Fun) -> bool {
	let mut changed = false;
	for at in 0..fun.blocks.len() {
		let mut phis = vec![];
		for phi in std::mem::take(&mut fun.blocks[at].phis) {
			if !matches!(cre.get(phi.kind).kind, TypeKind::Struct(..)) {
				phis.push(phi);
				continue;
			}
			changed = true;
			let mut made = vec![];
			for (idx, kind) in parts(cre, phi.kind).unwrap().into_iter().enumerate() {
				let idx = idx as u32;
				let mut args = vec![];
				for &(from, val) in &phi.args {
					let known = match val {
						Value::Const(c) => consts::part(cre, c, kind, idx),
						_ => None,
					};
					let val = known.map_or_else(
						|| {
							let dest = fun.fresh();
							let kind = Expr::Extract { kind, val, idx };
							fun.blocks[from].insts.push(Inst {
								kind,
								dest: Some(dest),
							});
							dest.into()
						},
						Value::Const,
					);
					args.push((from, val));
				}
				let dest = fun.fresh();
				phis.push(Phi { dest, kind, args });
				made.push(dest.into());
			}
			let kind = Expr::Construct {
				kind: phi.kind,
				args: values(cre, &made),
			};
			let whole = Inst {
				kind,
				dest: Some(phi.dest),
			};
			fun.blocks[at].insts.insert(0, whole);
		}
		fun.blocks[at].phis = phis;
	}
	changed
}

fn ssa_of(val: Value) -> SSA {
	match val {
		Value::SSA(ssa) => ssa,
		_ => unreachable!(),
	}
}

fn load(from: SSA, kind: TypeId, dest: SSA) -> Inst {
	let kind = Expr::HeapLoad {
		target: from.into(),
		kind,
		volatile: false,
	};
	Inst {
		kind,
		dest: Some(dest),
	}
}

fn store(to: SSA, kind: TypeId, value: Value) -> Inst {
	let kind = Expr::HeapStore {
		target: to.into(),
		kind,
		value,
		volatile: false,
	};
	Inst { kind, dest: None }
}


/// Reads and writes parts of vectors and matrices by way of the whole value.
fn whole_vectors(cre: &mut Krate, fun: &mut Fun) -> bool {
	let mut vars = variables(fun);
	vars.retain(|_, ty| {
		matches!(
			cre.get(*ty).kind,
			TypeKind::Vector(..) | TypeKind::Matrix { .. }
		)
	});

	// Each address of a part: the variable, and the way to it.
	let mut places: FxHashMap<SSA, (SSA, Vec<u32>, TypeId)> = FxHashMap::default();
	loop {
		let before = vars.len();
		places.clear();
		for inst in fun.blocks.iter().flat_map(|blk| &blk.insts) {
			let (Expr::Gep { target, .. } | Expr::GepDyn { target, .. }) = inst.kind else {
				continue;
			};
			let Value::SSA(base) = target else { continue };
			let (var, mut way, ty) = match (places.get(&base), vars.get(&base)) {
				(Some(place), _) => place.clone(),
				(_, Some(&ty)) => (base, vec![], ty),
				_ => continue,
			};
			match part(cre, &inst.kind, ty) {
				Some(idx) => {
					way.push(idx);
					let ty = parts(cre, ty).unwrap()[idx as usize];
					places.insert(inst.dest.unwrap(), (var, way, ty));
				}
				None => {
					vars.remove(&var);
				}
			}
		}
		let mut all = vars.clone();
		all.extend(places.iter().map(|(&at, place)| (at, place.2)));
		let count = all.len();
		keep(cre, fun, &mut all, |expr, var, ty| {
			is_whole(cre, expr, var, ty) || part(cre, expr, ty).is_some()
		});
		if all.len() != count {
			vars.retain(|var, _| all.contains_key(var));
			for (at, place) in &places {
				if !all.contains_key(at) {
					vars.remove(&place.0);
				}
			}
		}
		if vars.len() == before {
			break;
		}
	}
	places.retain(|_, place| vars.contains_key(&place.0));
	if places.is_empty() {
		return false;
	}

	for at in 0..fun.blocks.len() {
		let mut out = vec![];
		for inst in std::mem::take(&mut fun.blocks[at].insts) {
			let of = |val: Value| match val {
				Value::SSA(ssa) => places.get(&ssa),
				_ => None,
			};
			match inst.kind {
				Expr::Gep { .. } | Expr::GepDyn { .. } if places.contains_key(&inst.dest.unwrap()) => {}
				Expr::HeapLoad { target, .. } if let Some((var, way, _)) = of(target) => {
					let mut kind = vars[var];
					let mut val = fun.fresh();
					out.push(load(*var, kind, val));
					for (nth, &idx) in way.iter().enumerate() {
						kind = parts(cre, kind).unwrap()[idx as usize];
						let dest = match nth + 1 == way.len() {
							true => inst.dest.unwrap(),
							false => fun.fresh(),
						};
						out.push(extract(kind, val, idx, dest));
						val = dest;
					}
				}
				Expr::HeapStore { target, value, .. } if let Some((var, way, _)) = of(target) => {
					let kind = vars[var];
					let old = fun.fresh();
					out.push(load(*var, kind, old));
					let new = with_part(cre, fun, &mut out, kind, old, way, value);
					out.push(store(*var, kind, new));
				}
				_ => out.push(inst),
			}
		}
		fun.blocks[at].insts = out;
	}
	true
}

fn extract(kind: TypeId, val: SSA, idx: u32, dest: SSA) -> Inst {
	Inst {
		kind: Expr::Extract {
			kind,
			val: val.into(),
			idx,
		},
		dest: Some(dest),
	}
}

/// `old` with `value` as the part at `way`.
fn with_part(
	cre: &mut Krate,
	fun: &mut Fun,
	out: &mut Vec<Inst>,
	kind: TypeId,
	old: SSA,
	way: &[u32],
	value: Value,
) -> Value {
	let Some((&at, way)) = way.split_first() else {
		return value;
	};
	let mut args = vec![];
	for (idx, ty) in parts(cre, kind).unwrap().into_iter().enumerate() {
		if idx as u32 == at && way.is_empty() {
			args.push(value);
			continue;
		}
		let part = fun.fresh();
		out.push(extract(ty, old, idx as u32, part));
		args.push(match idx as u32 == at {
			true => with_part(cre, fun, out, ty, part, way, value),
			false => part.into(),
		});
	}
	let dest = fun.fresh();
	out.push(Inst {
		kind: Expr::Construct {
			kind,
			args: values(cre, &args),
		},
		dest: Some(dest),
	});
	dest.into()
}


/// Whether a `ty` can be the result of a phi: a shader cannot choose between addresses of variables or
/// buffers, nor between textures.
fn can_choose(cre: &Krate, ty: TypeId, typed: bool) -> bool {
	match cre.get(ty).kind {
		TypeKind::Ptr { space, .. } => {
			!typed || space == qwc_target::GpuAddrSpace::PhysicalStorageBuffer.as_u16()
		}
		TypeKind::Image(_) | TypeKind::Sampler => false,
		_ => true,
	}
}

fn to_values(cre: &mut Krate, fun: &mut Fun, typed: bool) -> bool {
	let mut vars = variables(fun);
	keep(cre, fun, &mut vars, |expr, var, ty| {
		is_whole(cre, expr, var, ty)
	});
	if vars.is_empty() {
		return false;
	}

	let doms = Doms::new(&fun.next());
	let before = fun.before();
	let (front, below) = (frontiers(&doms, &before), children(&doms));

	// Where each is read before it is written, and where it is written.
	let mut reads: FxHashMap<SSA, Vec<usize>> = FxHashMap::default();
	let mut writes: FxHashMap<SSA, Vec<usize>> = FxHashMap::default();
	for &at in &doms.order {
		let mut written = FxHashSet::default();
		for inst in &fun.blocks[at].insts {
			match inst.kind {
				Expr::HeapLoad {
					target: Value::SSA(var),
					..
				} if vars.contains_key(&var) && !written.contains(&var) => {
					reads.entry(var).or_default().push(at);
				}
				Expr::HeapStore {
					target: Value::SSA(var),
					..
				} if vars.contains_key(&var) && written.insert(var) => {
					writes.entry(var).or_default().push(at);
				}
				_ => {}
			}
		}
	}

	let stores = |var: SSA| {
		(fun.blocks.iter().flat_map(|blk| &blk.insts))
			.filter(|inst| matches!(inst.kind, Expr::HeapStore { target, .. } if target == var.into()))
			.count()
	};
	vars.retain(|&var, ty| {
		can_choose(cre, *ty, typed)
			|| stores(var) == 1
				&& (reads.get(&var).into_iter().flatten())
					.all(|&at| writes[&var][0] != at && doms.dominates(writes[&var][0], at))
	});

	let mut names: Vec<SSA> = vars.keys().copied().collect();
	names.sort_by_key(|ssa| ssa.get());
	let mut phis: FxHashMap<(usize, SSA), SSA> = FxHashMap::default();
	for &var in &names {
		let (Some(reads), Some(writes)) = (reads.get(&var), writes.get(&var)) else {
			continue;
		};
		let mut live = FxHashSet::default();
		let mut work = reads.clone();
		while let Some(at) = work.pop() {
			if live.insert(at) {
				work.extend(before[at].iter().filter(|from| !writes.contains(from)));
			}
		}
		let mut placed = FxHashSet::default();
		let mut work = writes.clone();
		while let Some(at) = work.pop() {
			for &to in &front[at] {
				if live.contains(&to) && placed.insert(to) {
					let dest = fun.fresh();
					phis.insert((to, var), dest);
					let kind = vars[&var];
					fun.blocks[to].phis.push(Phi {
						dest,
						kind,
						args: vec![],
					});
					work.push(to);
				}
			}
		}
	}
	let made: FxHashMap<SSA, SSA> = phis.iter().map(|(&(_, var), &dest)| (dest, var)).collect();

	let zero = |cre: &Krate, kind: TypeId| match cre.get(kind).kind {
		TypeKind::Unit => Value::Const(Const::Unit),
		_ => Value::Const(Const::Zero(kind)),
	};
	let mut subst = Subst::default();
	let mut stack = vec![(0, FxHashMap::<SSA, Value>::default())];
	while let Some((at, mut now)) = stack.pop() {
		for phi in &fun.blocks[at].phis {
			if let Some(&var) = made.get(&phi.dest) {
				now.insert(var, phi.dest.into());
			}
		}
		fun.blocks[at].insts.retain(|inst| match inst.kind {
			Expr::StackAlloca { .. } => !vars.contains_key(&inst.dest.unwrap()),
			Expr::HeapLoad {
				target: Value::SSA(var),
				..
			} if let Some(&kind) = vars.get(&var) => {
				let val = now.get(&var).copied().unwrap_or_else(|| zero(cre, kind));
				subst.0.insert(inst.dest.unwrap(), val);
				false
			}
			Expr::HeapStore {
				target: Value::SSA(var),
				value,
				..
			} if vars.contains_key(&var) => {
				now.insert(var, value);
				false
			}
			_ => true,
		});
		let mut next = fun.blocks[at].term.next();
		next.dedup();
		for to in next {
			for phi in &mut fun.blocks[to].phis {
				if let Some(&var) = made.get(&phi.dest) {
					let val = now
						.get(&var)
						.copied()
						.unwrap_or_else(|| zero(cre, phi.kind));
					phi.args.push((at, val));
				}
			}
		}
		stack.extend(below[at].iter().map(|&to| (to, now.clone())));
	}
	fun.replace(cre, &subst);
	// The way back to the head of a loop that never goes on leads there all the same.
	fun.compact();
	true
}

pub fn children(doms: &Doms) -> Vec<Vec<usize>> {
	let mut below = vec![vec![]; doms.above.len()];
	for &at in &doms.order[1..] {
		below[doms.above[at].unwrap()].push(at);
	}
	below
}

fn frontiers(doms: &Doms, before: &[Vec<usize>]) -> Vec<Vec<usize>> {
	let mut front = vec![vec![]; before.len()];
	for &at in &doms.order {
		let from: Vec<_> = before[at]
			.iter()
			.filter(|&&it| doms.above[it].is_some())
			.collect();
		if from.len() < 2 {
			continue;
		}
		for &&from in &from {
			let mut up = from;
			while Some(up) != doms.above[at] {
				if !front[up].contains(&at) {
					front[up].push(at);
				}
				up = doms.above[up].unwrap();
			}
		}
	}
	front
}
