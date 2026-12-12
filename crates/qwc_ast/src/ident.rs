// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::num::NonZeroU16;

use qwc_arena::Files;
use qwc_diagnostic::Span;
use qwc_string_interner::Sid;


#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ident {
	off: u32,
	len: NonZeroU16,
	fid: u16,
	sid: Sid,
}

impl Ident {
	pub fn new(off: u32, len: NonZeroU16, fid: u16, sid: Sid) -> Self {
		Self { off, len, fid, sid }
	}


	pub fn str<'a>(&self, far: &'a Files) -> &'a str {
		let rng = (self.off as usize)..((self.off as usize) + (self.len.get() as usize));

		let a = &far.get(self.fid).map()[rng];

		str::from_utf8(a).unwrap()
	}

	pub fn fid(&self) -> u16 {
		self.fid
	}
	pub fn sid(&self) -> Sid {
		self.sid
	}
	pub fn with_sid(self, sid: Sid) -> Self {
		Self { sid, ..self }
	}
}

impl From<Ident> for Span {
	fn from(val: Ident) -> Self {
		Span::new(val.off, val.len, val.fid)
	}
}
