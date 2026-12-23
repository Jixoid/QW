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
	hash::{Hash, Hasher},
	path::{Path, PathBuf},
	process::Command,
};

use qwc_config::Deps;
use qwc_diagnostic::{
	Message,
	Status::{self, Success},
	Summary,
	msg::*,
	ret_err,
};
use rustc_hash::{FxHashMap, FxHasher};


fn get_qw_home() -> Option<PathBuf> {
	std::env::var_os("HOME")
		.or_else(|| std::env::var_os("USERPROFILE"))
		.map(|h| PathBuf::from(h).join(".qw"))
}

fn is_valid_git_arg(arg: &str) -> bool {
	!arg.is_empty() && !arg.starts_with('-') && !arg.contains('\0')
}


pub struct DefaultDep;

impl DefaultDep {
	pub fn find(name: &str) -> Result<PathBuf, String> {
		let env_key = match name {
			"core" => "QW_CORE",
			"sys" => "QW_SYS",
			"std" => "QW_STD",
			other => return Err(other.to_string()),
		};

		if let Ok(env_val) = std::env::var(env_key)
			&& !env_val.is_empty()
		{
			let p = PathBuf::from(&env_val);
			return if p.is_dir() { Ok(p) } else { Err(env_val) };
		}

		let sys_path = Path::new("/usr/lib/qwc").join(name);
		if sys_path.is_dir() {
			return Ok(sys_path);
		}

		if let Some(dir) = Self::beside_exe(name) {
			return Ok(dir);
		}

		Err(env_key.to_string())
	}

	/// The runtime start objects, when no other place is asked for.
	pub fn rtl() -> Option<PathBuf> {
		if let Ok(dir) = std::env::var("QW_RTL")
			&& !dir.is_empty()
			&& Path::new(&dir).exists()
		{
			return Some(PathBuf::from(dir));
		}
		let sys_path = Path::new("/usr/lib/qwc/rtl");
		if sys_path.exists() {
			return Some(sys_path.to_path_buf());
		}
		Self::beside_exe("rtl")
	}

	/// `libs/<name>` of the tree the running binary was built in: `target/debug`, or
	/// `target/<triple>/debug` when cargo builds for an explicit target.
	pub fn beside_exe(name: &str) -> Option<PathBuf> {
		let exe = fs::canonicalize(std::env::current_exe().ok()?).ok()?;
		exe
			.ancestors()
			.skip(1)
			.take(4)
			.map(|base| base.join("libs").join(name))
			.find(|dir| dir.is_dir())
	}
}

pub fn find_deps(
	sum: &mut Summary,
	path: &Path,
	deps: &FxHashMap<String, Deps>,
) -> Status<Vec<(String, PathBuf)>> {
	let wspace = path.join("wspace");
	let wspace = wspace.exists().then_some(wspace.as_path());

	if let Some(wspace) = wspace
		&& !wspace.is_dir()
	{
		ret_err!(
			sum,
			Message::error_nopos(X_IS_NOT_A_FOLDER.args(&[wspace.to_str().unwrap()]))
		);
	}

	let Some(wqw) = get_qw_home() else {
		ret_err!(sum, Message::error_nopos(COULD_NOT_DETERMINE_HOME_DIR));
	};

	if wqw.exists() && !wqw.is_dir() {
		ret_err!(
			sum,
			Message::error_nopos(X_IS_NOT_A_FOLDER.args(&[wqw.to_str().unwrap()]))
		);
	}

	let wgit = wqw.join("git");
	if wgit.exists() && !wgit.is_dir() {
		ret_err!(
			sum,
			Message::error_nopos(X_IS_NOT_A_FOLDER.args(&[wgit.to_str().unwrap()]))
		);
	}

	let wremote = wqw.join("remote");
	if wremote.exists() && !wremote.is_dir() {
		ret_err!(
			sum,
			Message::error_nopos(X_IS_NOT_A_FOLDER.args(&[wremote.to_str().unwrap()]))
		);
	}

	// Find Deps
	let mut list: Vec<(String, PathBuf)> = vec![];

	let mut deps: Vec<_> = deps.iter().collect();
	deps.sort_by_key(|(name, _)| *name);
	for (entry_name, dep) in deps {
		match &dep.from {
			qwc_config::RepoFrom::Default => {
				let dir = match DefaultDep::find(entry_name) {
					Ok(dir) => dir,
					Err(missing) => {
						ret_err!(
							sum,
							Message::error_nopos(FOLDER_X_NOT_FOUND.args(&[&missing]))
						);
					}
				};

				list.push((entry_name.clone(), dir));
			}

			qwc_config::RepoFrom::Path { path: dep_path } => {
				let rel = Path::new(dep_path);
				let dir = if rel.is_absolute() {
					rel.to_path_buf()
				} else {
					path.join(rel)
				};
				if !dir.is_dir() {
					ret_err!(
						sum,
						Message::error_nopos(FOLDER_X_NOT_FOUND.args(&[&dir.to_string_lossy()]))
					);
				}

				list.push((entry_name.clone(), dir));
			}

			qwc_config::RepoFrom::WSpace { name } => {
				let Some(wspace) = wspace else {
					ret_err!(
						sum,
						Message::error_nopos(
							FOLDER_X_NOT_FOUND.args(&[&path.join("wspace").to_string_lossy()])
						)
					);
				};

				let rel = Path::new(name);
				if rel.is_absolute()
					|| rel.components().any(|c| {
						matches!(
							c,
							std::path::Component::ParentDir
								| std::path::Component::RootDir
								| std::path::Component::Prefix(_)
						)
					}) {
					ret_err!(sum, Message::error_nopos(FOLDER_X_NOT_FOUND.args(&[name])));
				}

				let dir = wspace.join(rel);
				let dir = dir.exists().then_some(dir.as_path());
				let Some(dir) = dir else {
					ret_err!(
						sum,
						Message::error_nopos(FOLDER_X_NOT_FOUND.args(&[&wspace.join(name).to_string_lossy()]))
					);
				};

				list.push((entry_name.clone(), dir.to_path_buf()));
			}

			qwc_config::RepoFrom::Git { repo, select } => {
				if !is_valid_git_arg(repo) {
					ret_err!(
						sum,
						Message::error_nopos(INVALID_GIT_REPO_URL.args(&[repo]))
					);
				}

				if let Some(select) = select {
					let sel_str = match select {
						qwc_config::GitSelect::Branch(b) => b.as_str(),
						qwc_config::GitSelect::Tag(t) => t.as_str(),
						qwc_config::GitSelect::Rev(r) => r.as_str(),
					};
					if !is_valid_git_arg(sel_str) {
						ret_err!(
							sum,
							Message::error_nopos(INVALID_GIT_SPECIFIER.args(&[sel_str]))
						);
					}
				}

				if !wgit.exists() && fs::create_dir_all(&wgit).is_err() {
					ret_err!(
						sum,
						Message::error_nopos(FOLDER_X_CAN_NOT_CREATED.args(&[wgit.to_str().unwrap()]))
					);
				}

				let hash = &mut FxHasher::default();
				repo.hash(hash);
				select.hash(hash);
				let hash = hash.finish();

				let dir = wgit.join(format!("{:x}", hash));
				if dir.exists() {
					list.push((entry_name.clone(), dir));
					continue;
				}

				// Staging directory for atomic cloning
				let tmp_dir = wgit.join(format!(".tmp_{:x}_{}", hash, std::process::id()));
				if tmp_dir.exists() {
					let _ = fs::remove_dir_all(&tmp_dir);
				}
				if fs::create_dir_all(&tmp_dir).is_err() {
					ret_err!(
						sum,
						Message::error_nopos(FOLDER_X_CAN_NOT_CREATED.args(&[tmp_dir.to_str().unwrap()]))
					);
				}

				let cleanup = |tmp: &Path| {
					let _ = fs::remove_dir_all(tmp);
				};

				// Clone Repo with `--` separator
				let cmd = match Command::new("git")
					.current_dir(&tmp_dir)
					.args(["clone", "-q", "--"])
					.arg(repo)
					.arg(".")
					.output()
				{
					Ok(v) => v,
					Err(..) => {
						cleanup(&tmp_dir);
						ret_err!(
							sum,
							Message::error_nopos(TOOL_X_NOT_FOUND_IN_SYSTEM.args(&["git"]))
						);
					}
				};

				if !cmd.status.success() {
					cleanup(&tmp_dir);
					let err = String::from_utf8_lossy(&cmd.stderr).trim().to_string();
					ret_err!(
						sum,
						Message::error_nopos(GIT_REPO_CAN_NOT_CLONED) + (ERROR_X.args(&[&err]))
					);
				}

				// Select Specific branch / tag / rev with `--` separator
				if let Some(select) = select {
					let mut cmd = Command::new("git");
					let mut cmd = cmd.current_dir(&tmp_dir);

					match select {
						qwc_config::GitSelect::Branch(branch) => {
							cmd = cmd.arg("switch").arg(branch);
						}
						qwc_config::GitSelect::Tag(tag) => {
							cmd = cmd.arg("checkout").arg(tag);
						}
						qwc_config::GitSelect::Rev(rev) => {
							cmd = cmd.arg("checkout").arg(rev);
						}
					}

					let out = match cmd.output() {
						Ok(v) => v,
						Err(..) => {
							cleanup(&tmp_dir);
							ret_err!(
								sum,
								Message::error_nopos(TOOL_X_NOT_FOUND_IN_SYSTEM.args(&["git"]))
							);
						}
					};

					if !out.status.success() {
						cleanup(&tmp_dir);
						let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
						ret_err!(
							sum,
							Message::error_nopos(GIT_REPO_CAN_NOT_CLONED) + (ERROR_X.args(&[&err]))
						);
					}
				}

				// Atomically move tmp_dir to target dir
				if fs::rename(&tmp_dir, &dir).is_err() {
					cleanup(&tmp_dir);
					ret_err!(
						sum,
						Message::error_nopos(FOLDER_X_CAN_NOT_CREATED.args(&[dir.to_str().unwrap()]))
					);
				}

				list.push((entry_name.clone(), dir));
			}

			qwc_config::RepoFrom::Remote { .. } => {
				ret_err!(sum, Message::error_nopos(REMOTE_DEPS_NOT_SUPPORTED));
			}
		}
	}

	Success(list)
}
