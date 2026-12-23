// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


mod config;
mod version;

use std::{collections::HashMap, path::Path, str::FromStr};

use qwc_arena::Files;
use qwc_diagnostic::{
	Summary,
	Status::{Fail, Success},
};
use qwc_ds::Value;
use qwc_target::Arch;
use rustc_hash::{FxHashMap, FxHashSet};

pub use version::*;
pub use config::*;


pub fn read_conf(fpath: &Path, far: &mut Files) -> Result<Config, String> {
	let conf = fpath.join("qw.conf");
	if !conf.exists() {
		return Err("could not find `qw.conf`".to_string());
	}

	let text = std::fs::read(&conf).map_err(|e| format!("cannot read `qw.conf`: {e}"))?;
	if str::from_utf8(&text).is_err() {
		return Err("`qw.conf` is not valid UTF-8".to_string());
	}
	let fi = {
		let fid = far.add_buffer(&conf, text);
		far.get(fid)
	};

	let conf = {
		let mut sum = Summary::new();

		match Value::load_file(fi, &mut sum) {
			Fail => return Err(format!("{}", sum)),
			Success(v) => v,
		}
	};

	struct Setup {
		name: Option<String>,
		vers: Option<Version>,

		arch: Option<Arch>,

		feat: Option<FxHashSet<String>>,
		deps: Option<FxHashMap<String, Deps>>,
	}

	let mut setup = Setup {
		name: None,
		vers: None,
		arch: None,
		feat: None,
		deps: None,
	};

	let dep_read = |dep_name: &str, val: &Value| -> Result<Deps, String> {
		if let Value::Str(s) = val {
			if s == "default" {
				if dep_name != "sys" && dep_name != "std" {
					return Err(format!(
						"only `sys` and `std` support `\"default\"` dependency resolution (got `{dep_name}`)"
					));
				}
				return Ok(Deps {
					feat: None,
					from: RepoFrom::Default,
				});
			}
			return Err(format!(
				"unexpected string `{s}` for dependency `{dep_name}` (expected `\"default\"` or struct)"
			));
		}

		let mut feat = None;
		let mut from = None;

		for (name, val) in val.expect_struct()? {
			match name.as_str() {
				"default" => {
					if val.expect_bool()? {
						if dep_name != "sys" && dep_name != "std" {
							return Err(format!(
								"only `sys` and `std` support `default` dependency resolution (got `{dep_name}`)"
							));
						}
						check2(&mut from, RepoFrom::Default)?;
					}
				}

				"path" => check2(
					&mut from,
					RepoFrom::Path {
						path: val.expect_string()?,
					},
				)?,

				"wspace" => check2(
					&mut from,
					RepoFrom::WSpace {
						name: val.expect_string()?,
					},
				)?,

				"git" => {
					let mut repo = None;
					let mut select = None;

					for (name, val) in val.expect_struct()? {
						match name.as_str() {
							"repo" => {
								let r = val.expect_string()?;
								if r.starts_with('-') {
									return Err(format!("invalid git repo `{}`: cannot start with '-'", r));
								}
								check2(&mut repo, r)?
							}

							"branch" => {
								let b = val.expect_string()?;
								if b.starts_with('-') {
									return Err(format!("invalid git branch `{}`: cannot start with '-'", b));
								}
								check2(&mut select, GitSelect::Branch(b))?
							}
							"tag" => {
								let t = val.expect_string()?;
								if t.starts_with('-') {
									return Err(format!("invalid git tag `{}`: cannot start with '-'", t));
								}
								check2(&mut select, GitSelect::Tag(t))?
							}
							"rev" => {
								let r = val.expect_string()?;
								if r.starts_with('-') {
									return Err(format!("invalid git rev `{}`: cannot start with '-'", r));
								}
								check2(&mut select, GitSelect::Rev(r))?
							}

							c => return Err(format!("unknown key: `{}`", c)),
						}
					}

					let repo = repo.ok_or("`repo` not specified")?;

					check2(&mut from, RepoFrom::Git { repo, select })?
				}

				"remote" => {
					let mut verreq = None;
					let mut remote = None;

					for (name, val) in val.expect_struct()? {
						match name.as_str() {
							"ver" => check2(
								&mut verreq,
								VerReq::from_str(&val.expect_string()?).map_err(|err| format!("{err}"))?,
							)?,

							"remote" => check2(&mut remote, val.expect_string()?)?,

							c => return Err(format!("unknown key: `{}`", c)),
						}
					}

					check2(&mut from, RepoFrom::Remote { verreq, remote })?
				}

				"feat" => {
					let mut set = FxHashSet::default();

					for name in val.expect_array()? {
						set.insert(name.expect_string()?);
					}

					check2(&mut feat, set)?
				}

				c => return Err(format!("unknown key: `{}`", c)),
			}
		}

		Ok(Deps {
			feat,
			from: from.ok_or("`from` not specified")?,
		})
	};

	for (name, val) in conf.expect_struct()? {
		match name.as_str() {
			"name" => check2(&mut setup.name, val.expect_string()?)?,
			"desc" => {} //check2(&mut setup.desc, val.expect_string()?)?,
			"vers" => check2(
				&mut setup.vers,
				Version::from_str(&val.expect_string()?).map_err(|err| format!("{err}"))?,
			)?,

			"arch" => {
				let s = val.expect_string()?;
				let it = Arch::parse_name(&s).ok_or_else(|| format!("unknown arch: {s}"))?;

				check2(&mut setup.arch, it)?
			}

			"feat" => {
				let mut set = FxHashSet::default();

				for name in val.expect_array()? {
					set.insert(name.expect_string()?);
				}

				check2(&mut setup.feat, set)?
			}

			"deps" => {
				let mut map = FxHashMap::default();

				for (name, val) in val.expect_struct()? {
					let deps = dep_read(name, val)?;

					map.insert(name.clone(), deps);
				}

				check2(&mut setup.deps, map)?
			}

			c => return Err(format!("unknown key: `{}`", c)),
		}
	}


	let ret = Config {
		name: setup
			.name
			.ok_or_else(|| "missing required field: `name`".to_string())?,
		//desc: setup.desc.unwrap(),
		vers: setup
			.vers
			.ok_or_else(|| "missing required field: `vers`".to_string())?,
		arch: setup.arch.unwrap_or_else(|| qwc_target::Triple::host().0),
		feat: setup.feat.unwrap_or_default(),
		deps: setup.deps.unwrap_or_default(),
	};

	Ok(ret)
}

fn check2<T>(var: &mut Option<T>, val: T) -> Result<(), &str> {
	match var {
		None => {
			*var = Some(val);
			Ok(())
		}
		Some(..) => Err("duplicate"),
	}
}


trait EasyAccess {
	fn expect_struct(&self) -> Result<&HashMap<String, Value>, &str>;
	fn expect_array(&self) -> Result<&Vec<Value>, &str>;
	fn expect_string(&self) -> Result<String, &str>;
	fn expect_bool(&self) -> Result<bool, &str>;
}

impl EasyAccess for Value {
	fn expect_struct(&self) -> Result<&HashMap<String, Value>, &str> {
		if let Value::Stc(ret) = self {
			Ok(ret)
		} else {
			Err("expect_struct")
		}
	}
	fn expect_array(&self) -> Result<&Vec<Value>, &str> {
		if let Value::Arr(ret) = self {
			Ok(ret)
		} else {
			Err("expect_array")
		}
	}
	fn expect_string(&self) -> Result<String, &str> {
		if let Value::Str(ret) = self {
			Ok(ret.clone())
		} else {
			Err("expect_string")
		}
	}
	fn expect_bool(&self) -> Result<bool, &str> {
		if let Value::Bool(ret) = self {
			Ok(*ret)
		} else {
			Err("expect_bool")
		}
	}
}
