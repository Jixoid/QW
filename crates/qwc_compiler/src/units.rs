// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::{
	fs,
	hash::{DefaultHasher, Hasher},
	ops::RangeFrom,
};
use qwc_arena::Files;
use qwc_hir as hir;
use qwc_resolve::{ExportMap, Imod};
use qwc_string_interner::StrInterner;
use qwc_unit::{Unit, UnitDep};

use crate::{Error, compile::DepArtifact};


struct Pending<'a> {
	dep: &'a DepArtifact,
	direct: bool,
	unit: Unit,
}

/// The crates a crate is compiled with: `core`, then the units of its dependencies, each after
/// the ones it needs itself.
pub struct Units {
	known: Vec<UnitDep>,
	cids: Vec<hir::CID>,
	exps: Vec<ExportMap>,
	/// The names code may use, with the place of their crate in the lists above.
	names: Vec<(String, usize)>,
}

impl Units {
	/// `files` are those in `far` that `core` was read from.
	pub fn new(
		core: hir::CID,
		exp: ExportMap,
		sin: &StrInterner,
		far: &Files,
		files: RangeFrom<u16>,
	) -> Self {
		let name = sin.str(sin.sid_core()).to_string();
		let mut hasher = DefaultHasher::new();
		for fid in files.start..far.len() as u16 {
			hasher.write(far.get(fid).map());
		}
		Self {
			known: vec![UnitDep {
				name: name.clone(),
				hash: hasher.finish(),
			}],
			cids: vec![core],
			exps: vec![exp],
			names: vec![(name, 0)],
		}
	}

	pub fn known(&self) -> &[UnitDep] {
		&self.known
	}

	pub fn cids(&self) -> &[hir::CID] {
		&self.cids
	}

	pub fn exps(&self) -> &[ExportMap] {
		&self.exps
	}

	pub fn imods(&self, sin: &mut StrInterner) -> Vec<Imod<'_>> {
		self
			.names
			.iter()
			.map(|(name, idx)| Imod::new(sin.sid(name), &self.exps[*idx]))
			.collect()
	}

	pub fn load(
		&mut self,
		direct: &[DepArtifact],
		indirect: &[DepArtifact],
		sin: &mut StrInterner,
		deps: &mut hir::Deps,
	) -> Result<(), Error> {
		let direct = direct.iter().map(|dep| (dep, true));
		let mut pending = direct
			.chain(indirect.iter().map(|dep| (dep, false)))
			.map(|(dep, direct)| {
				let unit = Self::read(dep)?;
				Ok(Pending { dep, direct, unit })
			})
			.collect::<Result<Vec<_>, Error>>()?;

		while !pending.is_empty() {
			let ready = pending
				.iter()
				.position(|it| it.unit.deps().iter().all(|need| self.find(need).is_some()));
			let Some(ready) = ready else {
				return Err(self.missing(&pending));
			};
			let Pending { dep, direct, unit } = pending.remove(ready);
			self.add(dep, direct, unit, sin, deps)?;
		}

		let named = |idx: &usize| self.names.iter().any(|(_, at)| at == idx);
		let hidden = (0..self.cids.len()).filter(|idx| !named(idx));
		deps.set_indirect(hidden.map(|idx| self.cids[idx]).collect());
		Ok(())
	}

	fn read(dep: &DepArtifact) -> Result<Unit, Error> {
		let path = dep.path.join("out.qwu");
		let mut file = fs::File::open(&path).map_err(|e| {
			Error::New | format!("cannot open dependency '{}' at {path:?}: {e}", dep.name)
		})?;
		Unit::read(&mut file).map_err(|e| {
			Error::New
				| format!(
					"cannot deserialize dependency '{}' at {path:?}: {e}",
					dep.name
				)
		})
	}

	fn find(&self, need: &UnitDep) -> Option<usize> {
		self.known.iter().position(|it| it.name == need.name)
	}

	fn add(
		&mut self,
		dep: &DepArtifact,
		direct: bool,
		unit: Unit,
		sin: &mut StrInterner,
		deps: &mut hir::Deps,
	) -> Result<(), Error> {
		let this = unit.as_dep();
		let idx = match self.find(&this) {
			Some(idx) if self.known[idx] == this => idx,
			Some(_) => {
				return Err(Error::New | format!("two different dependencies are named `{}`", this.name));
			}
			None => {
				let mut cids = vec![];
				for need in unit.deps() {
					let idx = self.find(need).unwrap();
					if self.known[idx] != *need {
						return Err(
							Error::New
								| format!(
									"dependency `{}` was compiled with another build of `{}`; compile it again",
									dep.name, need.name
								),
						);
					}
					cids.push(self.cids[idx]);
				}
				let (cre, exp) = unit.load(sin, deps.get_next_id(), &cids).map_err(|e| {
					let path = dep.path.join("out.qwu");
					Error::New
						| format!(
							"cannot deserialize dependency '{}' at {path:?}: {e}",
							dep.name
						)
				})?;
				self.cids.push(deps.add(cre));
				self.exps.push(exp);
				self.known.push(this);
				self.known.len() - 1
			}
		};
		if direct {
			self.names.push((dep.name.clone(), idx));
		}
		Ok(())
	}

	fn missing(&self, pending: &[Pending]) -> Error {
		let given = |need: &UnitDep| pending.iter().any(|it| it.unit.name() == need.name);
		for it in pending {
			let mut needs = it.unit.deps().iter();
			if let Some(need) = needs.find(|need| self.find(need).is_none() && !given(need)) {
				let (dep, name) = (&it.dep.name, &need.name);
				return Error::New
					| format!(
						"dependency `{dep}` needs `{name}`; give it with `--indirect-dep {name}=<PATH>`"
					);
			}
		}
		Error::New | "the dependencies need each other"
	}
}
