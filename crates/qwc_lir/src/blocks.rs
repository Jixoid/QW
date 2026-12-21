// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use crate::{BlokId, InstRng, Value};


#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Block {
	pub insts: InstRng,
	pub term: Terminator,
	pub merge: Option<Merge>,
}


#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Merge {
	Selection {
		merge_bb: BlokId,
	},
	Loop {
		merge_bb: BlokId,
		continue_bb: BlokId,
	},
}


#[derive(Debug, Copy, Clone, PartialEq)]
pub enum Terminator {
	Jump(BlokId),
	Branch {
		cond: Value,
		then_bb: BlokId,
		else_bb: BlokId,
	},
	Return(Option<Value>),
	Unreachable,
	/// Stops the program.
	Trap,
}
