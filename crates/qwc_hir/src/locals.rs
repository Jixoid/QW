// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::Span;
use qwc_serial_macro::{Decode, Encode};
use qwc_string_interner::Sid;

use crate::TypeId;


/// A local of a function body; its index is the id `LocalRef` and `Let` carry.
#[derive(Clone, Debug, Encode, Decode)]
pub struct LocalVar {
	pub name: Sid,
	pub ty: TypeId,
	pub ism: bool,
	pub span: Span,
	pub block: u32,
	/// A compiler temporary no name can reach.
	pub hidden: bool,
}


/// A lexical block; block 0 is the whole function.
#[derive(Clone, Debug)]
pub struct LocalBlock {
	pub parent: Option<u32>,
	pub pos: Span,
}


#[derive(Clone, Debug, Default)]
pub struct LocalTable {
	pub vars: Vec<LocalVar>,
	pub blocks: Vec<LocalBlock>,
}

impl LocalTable {
	pub fn pos(&self) -> Option<Span> {
		self.blocks.first().map(|b| b.pos)
	}

	/// The innermost block that holds `off` in file `fid`.
	pub fn block_at(&self, fid: u16, off: u32) -> Option<u32> {
		let mut cur = None;
		for (idx, block) in self.blocks.iter().enumerate() {
			if !block.pos.contains(fid, off) {
				continue;
			}
			if cur.is_none_or(|c| self.is_inside(idx as u32, c)) {
				cur = Some(idx as u32);
			}
		}
		cur
	}

	/// Whether `block` lies in `outer` or is `outer`.
	pub fn is_inside(&self, block: u32, outer: u32) -> bool {
		let mut cur = Some(block);
		while let Some(b) = cur {
			if b == outer {
				return true;
			}
			cur = self.blocks[b as usize].parent;
		}
		false
	}

	/// The named locals declared before `off` whose block holds it, innermost and latest first.
	pub fn visible_at(&self, fid: u16, off: u32) -> Vec<&LocalVar> {
		let Some(block) = self.block_at(fid, off) else {
			return vec![];
		};
		let mut vars: Vec<&LocalVar> = self
			.vars
			.iter()
			.filter(|v| {
				!v.hidden
					&& v.span.fid() == fid
					&& (v.span.range().end as u32) <= off
					&& self.is_inside(block, v.block)
			})
			.collect();
		vars.reverse();
		vars
	}
}
