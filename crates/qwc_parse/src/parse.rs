// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::path::Path;
use qwc_arena::{File, Files};
use qwc_ast::{self as ast, ItemId};
use qwc_ast::{Krate, Visibility};
use qwc_diagnostic::{
	Label, Message, Span,
	msg::{COULD_NOT_FIND_MODULE_FILE, NOT_FOUND_IN_OR2},
	Status::{Fail, Success},
	Summary,
};
use qwc_lexer::Lexer;
use qwc_string_interner::StrInterner;

use crate::{ItemParser, MetaParser};


pub struct Ctx<'a, 'd> {
	pub cre: &'a mut Krate,
	pub sin: &'a mut StrInterner,
	pub lex: &'a mut Lexer<'d>,
	pub sum: &'a mut Summary,
	pub far: &'a Files,
	pub side: &'a mut Vec<ItemId>,
}


#[macro_export]
macro_rules! ctx {
	($ctx:expr => $cre:ident, $sin:ident, $far:ident, $lex:ident, $sum:ident, $side:ident) => {
		#[allow(unused_variables)]
		let Ctx {
			$cre,
			$sin,
			$far,
			$lex,
			$sum,
			$side,
		} = $ctx;
	};

	($cre:expr, $sin:expr, $far:expr, $lex:expr, $sum:expr, $side:expr) => {
		&mut Ctx {
			cre: $cre,
			sin: $sin,
			far: $far,
			lex: $lex,
			sum: $sum,
			side: $side,
		}
	};
}


pub struct Parse;

impl Parse {
	pub fn parse(
		cre: &mut Krate,
		base_path: ast::DefPathId,
		sin: &mut StrInterner,
		far: &Files,
		fi: &File,
	) -> (Span, ast::ItemRng, Summary) {
		let lex = &mut Lexer::new(fi);
		let mut sum = Summary::new();

		let start = match lex.peek_safe() {
			Some(v) => v,
			None => return (lex.pos_extend_file(), ast::Rng::empty(), sum),
		};

		let rng = {
			let mut av = vec![];

			loop {
				if lex.peek_safe().is_none() {
					break;
				}

				let mut side = vec![];

				// Any
				match ItemParser::read_item(
					&mut Ctx {
						cre,
						sin,
						far,
						lex,
						sum: &mut sum,
						side: &mut side,
					},
					base_path,
					&mut Visibility::Inherited,
				) {
					Success(aid) => {
						av.push(aid);
						av.extend(side);
					}

					Fail => {
						let _ = MetaParser::pmr_global(&mut Ctx {
							cre,
							sin,
							far,
							lex,
							sum: &mut sum,
							side: &mut vec![],
						});
					}
				}
			}

			cre.extra(&av)
		};

		(lex.pos_extend(start), rng, sum)
	}

	pub fn read_tree(
		fpath: &Path,
		base_path: ast::DefPathId,
		cre: &mut ast::Krate,
		sin: &mut StrInterner,
		far: &mut Files,
		cfg: &ast::CfgCtx,
	) -> (ast::Item, Summary) {
		let fi = {
			let fid = far.add(fpath);
			far.get(fid)
		};

		let (start, rng, mut sum) = Self::parse(cre, base_path, sin, far, fi);
		let rng = ast::filter_cfg_items(cre, sin, rng, cfg);

		let submods_to_load = {
			let mut submods_to_load = vec![];

			for id in cre.extra_get(rng) {
				let it = cre.get(id);

				if let ast::ItemKind::ModuleUnloaded = it.kind {
					let name = sin.str(it.name.unwrap().sid()).to_string();
					let path = {
						let path1 = fpath.parent().unwrap().join(name.clone() + ".qw");
						let path2 = fpath.parent().unwrap().join(&name).join("mod.qw");

						match () {
							_ if path1.exists() => path1,
							_ if path2.exists() => path2,
							_ => {
								sum.add(Message::error(
									COULD_NOT_FIND_MODULE_FILE,
									Label::new(
										it.name.unwrap(),
										NOT_FOUND_IN_OR2.args(&[path1.to_str().unwrap(), path2.to_str().unwrap()]),
									),
								));
								continue;
							}
						}
					};

					submods_to_load.push((id, path));
				}
			}

			submods_to_load
		};

		for (id, path) in submods_to_load {
			let mod_path = cre.get(id).path;
			let (it, ssum) = Self::read_tree(&path, mod_path, cre, sin, far, cfg);
			let ast::ItemKind::Krate(rng) = it.kind else {
				unreachable!()
			};

			cre.get_mut(id).kind = ast::ItemKind::ModuleFile(rng, it.pos.fid());
			sum += ssum;
		}

		// Post
		let this = ast::Item {
			pos: start,
			vis: ast::Visibility::Inherited,
			name: None,
			kind: ast::ItemKind::Krate(rng),
			path: base_path,
		};

		(this, sum)
	}
}
