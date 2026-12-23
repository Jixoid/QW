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
	path::{Path, PathBuf},
};
use qwc_arena::Files;
use qwc_diagnostic::Summary;

use crate::Error;


#[derive(Clone)]
pub struct CleanInfo<'a> {
	pub path: &'a Path,
}

pub fn clean(info: CleanInfo) -> Result<(), Error> {
	clean_once(info, &mut vec![])
}

fn clean_once(info: CleanInfo, done: &mut Vec<PathBuf>) -> Result<(), Error> {
	let dir = info
		.path
		.canonicalize()
		.unwrap_or_else(|_| info.path.to_path_buf());
	if done.contains(&dir) {
		return Ok(());
	}
	done.push(dir.clone());

	clear_directory(dir.join("build"))?;

	let mut far = Files::default();

	// Config
	let conf = qwc_config::read_conf(&dir, &mut far)?;

	if !conf.deps.is_empty() {
		let mut sum = Summary::new();
		let deps = qwc_deps::find_deps(&mut sum, info.path, &conf.deps);

		for msg in sum {
			eprintln!("{}", msg.display_human(&far));
		}

		let deps = deps.ok_or_else(|| Error::New | "dependencies not resolved")?;

		for (_, path) in &deps {
			let mut sub_info = info.clone();
			sub_info.path = path;

			clean_once(sub_info, done)?;
		}
	}

	Ok(())
}


pub fn clear_directory<P: AsRef<Path>>(dir_path: P) -> std::io::Result<()> {
	if !dir_path.as_ref().exists() {
		return Ok(());
	}
	for entry in fs::read_dir(dir_path)? {
		let entry = entry?;
		let path = entry.path();

		if path.is_dir() {
			fs::remove_dir_all(&path)?;
		} else {
			fs::remove_file(&path)?;
		}
	}
	Ok(())
}
