// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::{fs, io};
use qwc_arena::Files;
use qwc_ast as ast;
use qwc_diagnostic::{
	Label, Message, Span,
	msg::{
		CANNOT_READ_FILE_X, COULD_NOT_FIND_MODULE_FILE, FILE_IS_NOT_UTF8, MODULE_X_LOADS_ITSELF,
		NOT_FOUND_IN_OR2, TEST_IS_NOT_A_PLAIN_FUNCTION,
	},
	Summary,
};
use qwc_string_interner::StrInterner;

use crate::Parse;


/// Where source files come from.
pub trait SourceFiles {
	fn is_file(&self, path: &Path) -> bool;
	fn read(&self, path: &Path) -> io::Result<Vec<u8>>;
}

pub struct DiskFiles;

impl SourceFiles for DiskFiles {
	fn is_file(&self, path: &Path) -> bool {
		path.is_file()
	}

	fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
		fs::read(path)
	}
}


/// Parses a file and every module file its `mod` items name.
pub struct ModuleLoader<'a, S: SourceFiles> {
	pub cre: &'a mut ast::Krate,
	pub sin: &'a mut StrInterner,
	pub far: &'a mut Files,
	pub cfg: &'a ast::CfgCtx,
	pub src: &'a S,
	/// Where modules are looked for that are not beside their file.
	pub module_dirs: &'a [PathBuf],
	active: Vec<PathBuf>,
}

impl<'a, S: SourceFiles> ModuleLoader<'a, S> {
	pub fn new(
		cre: &'a mut ast::Krate,
		sin: &'a mut StrInterner,
		far: &'a mut Files,
		cfg: &'a ast::CfgCtx,
		src: &'a S,
	) -> Self {
		Self {
			cre,
			sin,
			far,
			cfg,
			src,
			module_dirs: &[],
			active: vec![],
		}
	}

	pub fn load(&mut self, fpath: &Path, base_path: ast::DefPathId) -> (ast::Item, Summary) {
		self.active.push(Self::identity(fpath));
		let (pos, rng, sum) = self.load_items(fpath, base_path);
		self.active.pop();

		let this = ast::Item {
			pos,
			vis: ast::Visibility::Inherited,
			name: None,
			kind: ast::ItemKind::Krate(rng),
			path: base_path,
		};

		(this, sum)
	}

	fn load_items(
		&mut self,
		fpath: &Path,
		base_path: ast::DefPathId,
	) -> (Span, ast::ItemRng, Summary) {
		let mut sum = Summary::new();

		let text = self.src.read(fpath).unwrap_or_else(|err| {
			sum.add(Message::error_nopos(
				CANNOT_READ_FILE_X.args(&[&fpath.to_string_lossy(), &err.to_string()]),
			));
			vec![]
		});
		let broken = str::from_utf8(&text).err().map(|e| e.valid_up_to());
		let text = match broken {
			Some(_) => String::from_utf8_lossy(&text).into_owned().into_bytes(),
			None => text,
		};
		let fid = self.far.add_buffer(fpath, text);

		if let Some(off) = broken {
			let mark = NonZeroU16::new(char::REPLACEMENT_CHARACTER.len_utf8() as u16).unwrap();
			let pos = Span::new(off as u32, mark, fid);
			sum.add(Message::error(FILE_IS_NOT_UTF8, Label::new_pos(pos)));
		}
		if sum.sumerr() > 0 {
			return (Span::new(0, NonZeroU16::MIN, fid), ast::Rng::empty(), sum);
		}

		let (pos, rng, psum) = Parse::parse(self.cre, base_path, self.sin, self.far, self.far.get(fid));
		sum += psum;
		self.check_tests(rng, false, &mut sum);
		let rng = ast::filter_cfg_items(self.cre, self.sin, rng, self.cfg);

		for id in self.cre.extra_get(rng).collect::<Vec<_>>() {
			let it = self.cre.get(id);
			let ast::ItemKind::ModuleUnloaded = it.kind else {
				continue;
			};
			let (name, mod_path) = (it.name.unwrap(), it.path);

			let (kind, msum) = match self.find_module(fpath, name) {
				Ok(path) => {
					let (it, msum) = self.load(&path, mod_path);
					let ast::ItemKind::Krate(rng) = it.kind else {
						unreachable!()
					};
					(ast::ItemKind::ModuleFile(rng, it.pos.fid()), msum)
				}
				Err(msg) => {
					let mut msum = Summary::new();
					msum.add(msg);
					(ast::ItemKind::ModuleFile(ast::Rng::empty(), fid), msum)
				}
			};
			self.cre.get_mut(id).kind = kind;
			sum += msum;
		}

		(pos, rng, sum)
	}

	/// Reports each `![test]` that could not be run.
	fn check_tests(&self, rng: ast::ItemRng, in_generic: bool, sum: &mut Summary) {
		for id in self.cre.extra_get(rng) {
			let it = self.cre.get(id);
			match it.kind {
				ast::ItemKind::Fun {
					kind,
					blok: Some(_),
				} if !in_generic => {
					if let ast::TypeKind::Fun {
						args, ret: None, ..
					} = self.cre.get(kind).kind
						&& args.is_empty()
					{
						continue;
					}
				}
				ast::ItemKind::Module(sub) => self.check_tests(sub, in_generic, sum),
				ast::ItemKind::Generic { ctn, .. } => self.check_tests(ctn, true, sum),
				ast::ItemKind::Impl { ctn, .. } => self.check_methods(ctn, sum),
				ast::ItemKind::ItemTy(ty) => {
					if let ast::TypeKind::Trait { fields, .. } = self.cre.get(ty).kind {
						self.check_methods(fields, sum);
					}
				}
				_ => {}
			}
			self.refuse_test(id, sum);
		}
	}

	fn check_methods(&self, rng: ast::FieldRng, sum: &mut Summary) {
		for id in self.cre.extra_get(rng) {
			if let ast::FieldKind::ImplIn { ctn, .. } = self.cre.get(id).kind {
				self.check_methods(ctn, sum);
			}
			self.refuse_test(id, sum);
		}
	}

	fn refuse_test(&self, id: impl Into<ast::AnyId>, sum: &mut Summary) {
		if let Some(attr) = ast::test_attr(self.cre, self.sin, id) {
			sum.add(Message::error(
				TEST_IS_NOT_A_PLAIN_FUNCTION,
				Label::new_pos(attr),
			));
		}
	}

	fn find_module(&self, parent: &Path, name: ast::Ident) -> Result<PathBuf, Message> {
		let dir = parent.parent().unwrap_or(Path::new("."));
		let word = self.sin.str(name.sid());
		let paths = [
			dir.join(format!("{word}.qw")),
			dir.join(word).join("mod.qw"),
		];

		let elsewhere = self.module_dirs.iter().flat_map(|dir| {
			[
				dir.join(format!("{word}.qw")),
				dir.join(word).join("mod.qw"),
			]
		});
		let mut found = paths.iter().cloned().chain(elsewhere);
		let Some(path) = found.find(|p| self.src.is_file(p)) else {
			let [path1, path2] = paths.map(|p| p.to_string_lossy().into_owned());
			return Err(Message::error(
				COULD_NOT_FIND_MODULE_FILE,
				Label::new(name, NOT_FOUND_IN_OR2.args(&[&path1, &path2])),
			));
		};
		if self.active.contains(&Self::identity(&path)) {
			return Err(Message::error(
				MODULE_X_LOADS_ITSELF.args(&[word]),
				Label::new_pos(name),
			));
		}

		Ok(path)
	}

	fn identity(path: &Path) -> PathBuf {
		path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
	}
}
