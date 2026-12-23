// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::{
	collections::BTreeMap,
	fmt, fs,
	hash::{DefaultHasher, Hash, Hasher},
	io,
	path::Path,
	time::UNIX_EPOCH,
};


/// What a part of a build depends on, as one number.
#[derive(Default)]
pub struct Digest(DefaultHasher);

impl Digest {
	pub fn add(mut self, value: impl Hash) -> Self {
		value.hash(&mut self.0);
		self
	}

	pub fn finish(self) -> u64 {
		self.0.finish()
	}

	/// The names and contents of all files under `dir`.
	pub fn tree(self, dir: &Path) -> io::Result<Self> {
		self.walk(dir, dir, &|path| fs::read(path))
	}

	/// The names, sizes and times of all files under `dir`, for those too large to read.
	pub fn listing(self, dir: &Path) -> io::Result<Self> {
		self.walk(dir, dir, &|path| Output::of(path))
	}

	fn walk<T: Hash>(
		mut self,
		root: &Path,
		dir: &Path,
		read: &impl Fn(&Path) -> io::Result<T>,
	) -> io::Result<Self> {
		let mut entries = fs::read_dir(dir)?
			.map(|entry| entry.map(|entry| entry.path()))
			.collect::<io::Result<Vec<_>>>()?;
		entries.sort();
		for path in entries {
			self = if path.is_dir() {
				self.walk(root, &path, read)?
			} else {
				let name = path.strip_prefix(root).unwrap_or(&path);
				self.add(name).add(read(&path).ok())
			};
		}
		Ok(self)
	}
}


/// A file as it was when the build ended.
#[derive(PartialEq, Eq, Hash, Clone, Copy)]
pub struct Output {
	len: u64,
	time: u128,
}

impl Output {
	pub fn of(path: &Path) -> io::Result<Self> {
		let meta = fs::metadata(path)?;
		let time = meta.modified()?.duration_since(UNIX_EPOCH);
		Ok(Self {
			len: meta.len(),
			time: time.map_or(0, |time| time.as_nanos()),
		})
	}
}


/// What a crate was built from and what came out. The crate is up to date while both still hold.
#[derive(Default)]
pub struct Stamp {
	inputs: BTreeMap<String, u64>,
	outputs: BTreeMap<String, Output>,
}

impl Stamp {
	const FILE: &'static str = ".stamp";
	pub const LOCK: &'static str = ".lock";

	pub fn input(&mut self, name: &str, digest: Digest) {
		self.inputs.insert(name.to_string(), digest.finish());
	}

	/// Why what is in `outdir` cannot be used, if there is a reason.
	pub fn stale(&self, outdir: &Path) -> Option<String> {
		let Some(old) = Self::read(outdir) else {
			return Some("not built yet".into());
		};
		for (name, digest) in &self.inputs {
			if old.inputs.get(name) != Some(digest) {
				return Some(format!("{name} changed"));
			}
		}
		if old.inputs.len() != self.inputs.len() {
			return Some("options changed".into());
		}
		for (name, output) in &old.outputs {
			if Output::of(&outdir.join(name)).ok() != Some(*output) {
				return Some(format!("`{name}` was changed or removed"));
			}
		}
		None
	}

	pub fn forget(outdir: &Path) -> io::Result<()> {
		match fs::remove_file(outdir.join(Self::FILE)) {
			Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
			_ => Ok(()),
		}
	}

	/// Records that what is in `outdir` now was built from these inputs.
	pub fn save(mut self, outdir: &Path) -> io::Result<()> {
		for entry in fs::read_dir(outdir)? {
			let path = entry?.path();
			let name = path.file_name().unwrap().to_string_lossy().into_owned();
			if path.is_file() && !name.starts_with('.') {
				self.outputs.insert(name, Output::of(&path)?);
			}
		}
		fs::write(outdir.join(Self::FILE), self.to_string())
	}

	fn read(outdir: &Path) -> Option<Self> {
		let text = fs::read_to_string(outdir.join(Self::FILE)).ok()?;
		let mut this = Self::default();
		for line in text.lines() {
			let mut parts = line.splitn(4, ' ');
			match parts.next()? {
				"in" => {
					let digest = parts.next()?.parse().ok()?;
					let name = parts.collect::<Vec<_>>().join(" ");
					this.inputs.insert(name, digest);
				}
				"out" => {
					let len = parts.next()?.parse().ok()?;
					let time = parts.next()?.parse().ok()?;
					let name = parts.next()?.to_string();
					this.outputs.insert(name, Output { len, time });
				}
				_ => return None,
			}
		}
		Some(this)
	}
}

impl fmt::Display for Stamp {
	fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
		for (name, digest) in &self.inputs {
			writeln!(f, "in {digest} {name}")?;
		}
		for (name, Output { len, time }) in &self.outputs {
			writeln!(f, "out {len} {time} {name}")?;
		}
		Ok(())
	}
}
