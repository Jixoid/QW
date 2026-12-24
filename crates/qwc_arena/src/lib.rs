// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::{fs, path::Path};

mod arena;

pub use arena::Arena;


#[derive(Clone)]
pub struct File {
	fpath: String,
	map: Vec<u8>,
	fid: u16,
}

impl File {
	/// How many zeros follow the source, so that the lexer can look ahead.
	const PAD: usize = 8;

	pub fn fpath(&self) -> &str {
		&self.fpath
	}
	/// The source, without what the lexer has after its end.
	pub fn src(&self) -> &[u8] {
		&self.map[..self.map.len() - Self::PAD]
	}
	pub fn map(&self) -> &[u8] {
		&self.map
	}
	pub fn fid(&self) -> u16 {
		self.fid
	}
}


#[derive(Default, Clone)]
pub struct Files {
	arena: Vec<File>,
}

impl Files {
	pub fn add(&mut self, fpath: &Path) -> u16 {
		let map = fs::read(fpath).unwrap();
		self.add_buffer(fpath, map)
	}

	pub fn add_buffer(&mut self, fpath: &Path, mut map: Vec<u8>) -> u16 {
		map.resize(map.len() + File::PAD, 0);

		let fi = File {
			fid: u16::try_from(self.arena.len()).unwrap(),
			fpath: fpath.to_str().unwrap().to_string(),
			map,
		};

		self.arena.push(fi);
		(self.arena.len() - 1) as u16
	}

	pub fn get(&self, fid: u16) -> &File {
		&self.arena[fid as usize]
	}

	pub fn len(&self) -> usize {
		self.arena.len()
	}

	pub fn is_empty(&self) -> bool {
		self.arena.is_empty()
	}
}
