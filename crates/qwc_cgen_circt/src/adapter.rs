// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::fmt;
use qwc_mir as mir;


#[derive(Default)]
pub struct Module {
	str: String,
	const_id: usize,
}

impl Module {
	pub fn stream(&mut self) -> &mut dyn fmt::Write {
		&mut self.str
	}

	pub fn next_const_id(&mut self) -> usize {
		let id = self.const_id;
		self.const_id += 1;
		id
	}

	pub fn finish(self) -> String {
		self.str
	}
}


pub fn low_type(cre: &mir::Krate, ty: mir::TypeId) -> Result<String, String> {
	match cre.get(ty).kind {
		mir::TypeKind::Unit => Ok("none".to_string()),
		mir::TypeKind::Bool => Ok("i1".to_string()),
		mir::TypeKind::Int(bits, _) => Ok(format!("i{}", bits.get())),

		ref other => Err(format!("unsupported type in CIRCT backend: {:?}", other)),
	}
}

pub fn low_val(adap: &mut Module, val: &mir::Value, ty_str: &str) -> Result<String, String> {
	match val {
		mir::Value::SSA(ssa) => Ok(format!("%{}", ssa.get())),
		mir::Value::Param(idx) => Ok(format!("%arg{}", idx)),
		mir::Value::Const(c) => {
			let cid = adap.next_const_id();
			let name = format!("%c{cid}");
			match c {
				mir::Const::Bool(b) => {
					writeln!(
						adap.stream(),
						"  {name} = hw.constant {}",
						if *b { "true" } else { "false" }
					)
					.unwrap();
					Ok(name)
				}
				mir::Const::I8(v) => {
					writeln!(
						adap.stream(),
						"  {name} = hw.constant {} : {ty_str}",
						*v as i8
					)
					.unwrap();
					Ok(name)
				}
				mir::Const::I16(v) => {
					writeln!(
						adap.stream(),
						"  {name} = hw.constant {} : {ty_str}",
						*v as i16
					)
					.unwrap();
					Ok(name)
				}
				mir::Const::I32(v) => {
					writeln!(
						adap.stream(),
						"  {name} = hw.constant {} : {ty_str}",
						*v as i32
					)
					.unwrap();
					Ok(name)
				}
				mir::Const::I64(v) => {
					writeln!(
						adap.stream(),
						"  {name} = hw.constant {} : {ty_str}",
						*v as i64
					)
					.unwrap();
					Ok(name)
				}
				mir::Const::I128(v) => {
					writeln!(
						adap.stream(),
						"  {name} = hw.constant {} : {ty_str}",
						*v as i128
					)
					.unwrap();
					Ok(name)
				}
				mir::Const::Unit => Ok("()".to_string()),

				_ => Err(format!("unsupported constant in CIRCT: {:?}", c)),
			}
		}
		mir::Value::GlobalRef(..) => Err("global references not supported in CIRCT".to_string()),
	}
}
