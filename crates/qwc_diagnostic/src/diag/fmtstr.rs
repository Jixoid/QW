// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


pub struct FmtMsg {
	pub(crate) msg: &'static str,
}

pub struct FmtString {
	pub(crate) msg: String,
}


impl FmtMsg {
	pub(crate) const fn new(msg: &'static str) -> Self {
		Self { msg }
	}

	pub fn args(self, args: &[&str]) -> FmtString {
		FmtString {
			msg: format_from_vector(self.msg, args),
		}
	}
}

impl From<FmtMsg> for FmtString {
	fn from(val: FmtMsg) -> Self {
		Self {
			msg: val.msg.to_string(),
		}
	}
}


fn format_from_vector(str: &str, args: &[&str]) -> String {
	let mut res = String::new();
	let mut parts = str.split("{}");

	if let Some(first) = parts.next() {
		res.push_str(first);
	}

	let mut v_iter = args.iter();
	for part in parts {
		if let Some(arg) = v_iter.next() {
			res.push_str(arg);
		}
		res.push_str(part);
	}

	res
}
