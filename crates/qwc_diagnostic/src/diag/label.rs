// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use crate::{FmtString, Span};


#[derive(Clone, Debug)]
pub struct Label {
	pub(crate) span: Span,
	pub(crate) message: Option<String>,
}


impl Label {
	pub fn new(span: impl Into<Span>, msg: impl Into<FmtString>) -> Self {
		Label {
			span: span.into(),
			message: Some(msg.into().msg),
		}
	}

	pub fn new_pos(span: impl Into<Span>) -> Self {
		Label {
			span: span.into(),
			message: None,
		}
	}
}
