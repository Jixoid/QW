// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::{env, fs, path::PathBuf};
use qwc_ds::Value;

use crate::Error;


pub struct InitInfo {
	pub path: String,
	pub name: String,
	pub desc: String,
	pub no_git: bool,
	pub force: bool,
}

pub fn init(info: InitInfo) -> Result<(), Error> {
	let path = if info.path.is_empty() {
		env::current_dir()?
	} else {
		PathBuf::from(&info.path)
	};

	if !path.exists() {
		return Err(Error::New | format!("the path does not exist: {}", path.display()));
	}
	if !path.is_dir() {
		return Err(Error::New | format!("the path is not a directory: {}", path.display()));
	}

	let is_not_empty = fs::read_dir(&path)?.next().is_some();
	if is_not_empty && !info.force {
		return Err(Error::New | "the directory is not empty");
	}

	//: Path Configured

	let mut conf = Value::make_struct();

	let proj_name = if info.name.is_empty() {
		match path.canonicalize() {
			Ok(p) => p
				.file_name()
				.and_then(|n| n.to_str())
				.unwrap_or("project name")
				.to_string(),
			Err(_) => path
				.file_name()
				.and_then(|n| n.to_str())
				.unwrap_or("project name")
				.to_string(),
		}
	} else {
		info.name
	};

	conf.push_struct("name", Value::make_string(proj_name))?;
	conf.push_struct(
		"desc",
		Value::make_string(if info.desc.is_empty() {
			String::new()
		} else {
			info.desc
		}),
	)?;
	conf.push_struct("vers", Value::make_string("0.1.0".to_string()))?;

	conf.save_file(String::from(match path.join("qw.conf").to_str() {
		Some(r) => r,
		None => return Err(Error::New | "cannot write: qw.conf"),
	}))?;

	//: Manifest Writed

	let src_dir = path.join("src");
	fs::create_dir_all(&src_dir)?;

	let main_content = "\n![entry]\npub fun main() {\n  \n}\n";
	fs::write(src_dir.join("main.qw"), main_content)?;

	//: Writed Basic Files

	if !info.no_git {
		fs::write(path.join(".gitignore"), "/build\n")?;

		let status = std::process::Command::new("git")
			.arg("-C")
			.arg(&path)
			.args(["init", "-q"])
			.status()
			.map_err(|e| Error::New | format!("failed to run git: {e}"))?;

		if !status.success() {
			return Err(Error::New | "git repo cannot be initialized");
		}
	};

	//: Git Initialized

	Ok(())
}
