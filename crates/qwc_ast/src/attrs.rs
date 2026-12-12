// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use thin_vec::ThinVec;

use crate::{ExprId, Ident};


#[derive(Clone)]
pub enum AttrKind {
	One(),
	Bin(Ident),
	Set(ExprId),
	List(ThinVec<Attribute>),
	/// `A(1, 2)`: a list of expressions
	Args(ThinVec<ExprId>),
}

#[derive(Clone)]
pub struct Attribute {
	pub ident: Ident,
	pub kind: AttrKind,
}
