// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use qwc_diagnostic::Span;
use qwc_string_interner::{Sid, StrInterner};

use crate::{ExprId, FieldRng, Ident, TypeId, Visibility};


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum FieldKind {
	/// Member Variable Decl
	///
	/// e.g., `a: bool;`
	///
	/// To define multi define: `a,b,c: bool;`
	///
	MemberVar { kind: TypeId },

	/// Function Decl
	///
	/// e.g., `fun new(a: i32) {...}`
	///
	Fun { kind: TypeId, blok: Option<ExprId> },

	/// Impl in Decl
	///
	/// This declaration is surreptitiously carried over to the global arena as a side effect.
	///
	/// e.g.,
	/// ```no_rs
	/// impl: fmt::Display {
	///   ...
	/// }
	/// ```
	///
	ImplIn { trait_ty: TypeId, ctn: FieldRng },

	/// Trait type Decl
	///
	/// e.g., `type Output;`
	///
	/// To override type: `type Output = i32;`
	///
	Type(Option<TypeId>),
}


#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct Field {
	pub pos: Span,
	pub vis: Visibility,
	pub name: Option<Ident>,
	pub kind: FieldKind,
}


/// A property is a pair of methods, named apart from every identifier. A constant of a type
/// and the value a field has by default are functions without parameters, named the same way.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum PropAccessor {
	Get,
	Set,
	Const,
	Default,
}

impl PropAccessor {
	fn method_name(self, prop: &str) -> String {
		match self {
			Self::Get => format!("get:{prop}"),
			Self::Set => format!("set:{prop}"),
			Self::Const => format!("let:{prop}"),
			Self::Default => format!("default:{prop}"),
		}
	}

	/// The accessor `method` is the name of.
	pub fn of(method: &str) -> Option<Self> {
		match method.split_once(':')?.0 {
			"get" => Some(Self::Get),
			"set" => Some(Self::Set),
			"let" => Some(Self::Const),
			"default" => Some(Self::Default),
			_ => None,
		}
	}

	pub fn intern(self, sin: &mut StrInterner, prop: Sid) -> Sid {
		let name = self.method_name(sin.str(prop));
		sin.sid(&name)
	}

	pub fn find(self, sin: &StrInterner, prop: Sid) -> Option<Sid> {
		sin.get(&self.method_name(sin.str(prop)))
	}
}
