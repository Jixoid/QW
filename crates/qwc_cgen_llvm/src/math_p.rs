// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use inkwell::{
	FloatPredicate,
	types::{BasicTypeEnum, VectorType},
	values::{AggregateValueEnum, BasicValue, BasicValueEnum, InstructionOpcode, IntValue},
};
use qwc_lir::MathOp;

use crate::cgen::CtxI;


/// Vector, matrix and GLSL-style math lowering. Matrices are arrays of column vectors.
pub struct MathLow<'ctx, 'a, 'b> {
	pub ictx: &'b CtxI<'ctx, 'a>,
}

impl<'ctx> MathLow<'ctx, '_, '_> {
	fn idx(&self, i: u32) -> IntValue<'ctx> {
		self.ictx.ctx.i32_type().const_int(i as u64, false)
	}

	pub fn construct(
		&self,
		ty: BasicTypeEnum<'ctx>,
		args: &[BasicValueEnum<'ctx>],
	) -> BasicValueEnum<'ctx> {
		let b = self.ictx.builder;
		match ty {
			BasicTypeEnum::VectorType(vt) => {
				let mut acc = vt.get_poison();
				for (i, &a) in args.iter().enumerate() {
					acc = b
						.build_insert_element(acc, a, self.idx(i as u32), "")
						.unwrap();
				}
				acc.into()
			}
			BasicTypeEnum::ArrayType(at) => {
				let mut acc: AggregateValueEnum = at.get_poison().into();
				for (i, &a) in args.iter().enumerate() {
					let a = self.part(a, at.get_element_type());
					acc = b.build_insert_value(acc, a, i as u32, "").unwrap();
				}
				acc.as_basic_value_enum()
			}
			BasicTypeEnum::StructType(st) => {
				let mut acc: AggregateValueEnum = st.get_poison().into();
				for (i, &a) in args.iter().enumerate() {
					let a = self.part(a, st.get_field_type_at_index(i as u32).unwrap());
					acc = b.build_insert_value(acc, a, i as u32, "").unwrap();
				}
				acc.as_basic_value_enum()
			}
			other => panic!("cannot construct {other:?}"),
		}
	}

	/// `val` as it is inside a struct or array, see `TypeLow::low_part`.
	pub fn part(&self, val: BasicValueEnum<'ctx>, ty: BasicTypeEnum<'ctx>) -> BasicValueEnum<'ctx> {
		match (val, ty) {
			(BasicValueEnum::IntValue(val), BasicTypeEnum::IntType(ty)) if val.get_type() != ty => {
				let b = self.ictx.builder;
				b.build_int_z_extend(val, ty, "").unwrap().into()
			}
			(BasicValueEnum::VectorValue(val), BasicTypeEnum::VectorType(ty))
				if ty.get_element_type().is_int_type() && val.get_type() != ty =>
			{
				let b = self.ictx.builder;
				b.build_int_z_extend(val, ty, "").unwrap().into()
			}
			_ => val,
		}
	}

	/// `val`, a vector of `bool` from memory, a struct or an array, as it is computed with.
	pub fn bools(&self, val: BasicValueEnum<'ctx>) -> BasicValueEnum<'ctx> {
		let val = val.into_vector_value();
		let ty = self.ictx.ctx.bool_type().vec_type(val.get_type().get_size());
		if val.get_type() == ty {
			return val.into();
		}
		let b = self.ictx.builder;
		b.build_int_truncate(val, ty, "").unwrap().into()
	}

	pub fn extract(&self, val: BasicValueEnum<'ctx>, idx: u32) -> BasicValueEnum<'ctx> {
		let b = self.ictx.builder;
		match val {
			BasicValueEnum::VectorValue(v) => b.build_extract_element(v, self.idx(idx), "").unwrap(),
			BasicValueEnum::ArrayValue(v) => b.build_extract_value(v, idx, "").unwrap(),
			BasicValueEnum::StructValue(v) => b.build_extract_value(v, idx, "").unwrap(),
			other => panic!("cannot extract from {other:?}"),
		}
	}

	pub fn shuffle(
		&self,
		lhs: BasicValueEnum<'ctx>,
		rhs: BasicValueEnum<'ctx>,
		mask: &[u8],
	) -> BasicValueEnum<'ctx> {
		let mask = mask.iter().map(|&m| self.idx(m as u32)).collect::<Vec<_>>();
		let mask = VectorType::const_vector(&mask);
		self
			.ictx
			.builder
			.build_shuffle_vector(lhs.into_vector_value(), rhs.into_vector_value(), mask, "")
			.unwrap()
			.into()
	}

	fn splat(&self, ty: BasicTypeEnum<'ctx>, scalar: BasicValueEnum<'ctx>) -> BasicValueEnum<'ctx> {
		match ty {
			BasicTypeEnum::VectorType(vt) => {
				let args = vec![scalar; vt.get_size() as usize];
				self.construct(ty, &args)
			}
			_ => scalar,
		}
	}

	fn fconst(&self, ty: BasicTypeEnum<'ctx>, v: f64) -> BasicValueEnum<'ctx> {
		match ty {
			BasicTypeEnum::FloatType(ft) => ft.const_float(v).into(),
			BasicTypeEnum::VectorType(vt) => {
				let elem = vt.get_element_type().into_float_type().const_float(v);
				VectorType::const_vector(&vec![elem; vt.get_size() as usize]).into()
			}
			other => panic!("not a float type: {other:?}"),
		}
	}

	fn bin(
		&self,
		op: InstructionOpcode,
		a: BasicValueEnum<'ctx>,
		b: BasicValueEnum<'ctx>,
	) -> BasicValueEnum<'ctx> {
		self.ictx.builder.build_binop(op, a, b, "").unwrap()
	}

	fn fcmp(
		&self,
		pred: FloatPredicate,
		a: BasicValueEnum<'ctx>,
		b: BasicValueEnum<'ctx>,
	) -> BasicValueEnum<'ctx> {
		let bld = self.ictx.builder;
		match (a, b) {
			(BasicValueEnum::FloatValue(a), BasicValueEnum::FloatValue(b)) => {
				bld.build_float_compare(pred, a, b, "").unwrap().into()
			}
			(BasicValueEnum::VectorValue(a), BasicValueEnum::VectorValue(b)) => {
				bld.build_float_compare(pred, a, b, "").unwrap().into()
			}
			_ => panic!("mismatched float compare"),
		}
	}

	fn select(
		&self,
		cond: BasicValueEnum<'ctx>,
		a: BasicValueEnum<'ctx>,
		b: BasicValueEnum<'ctx>,
	) -> BasicValueEnum<'ctx> {
		let bld = self.ictx.builder;
		match cond {
			BasicValueEnum::IntValue(c) => bld.build_select(c, a, b, "").unwrap(),
			BasicValueEnum::VectorValue(c) => bld.build_select(c, a, b, "").unwrap(),
			_ => unreachable!(),
		}
	}

	fn intrinsic(&self, name: &str, args: &[BasicValueEnum<'ctx>]) -> BasicValueEnum<'ctx> {
		let intrinsic = inkwell::intrinsics::Intrinsic::find(name)
			.unwrap_or_else(|| panic!("LLVM intrinsic not found: {name}"));
		let fn_val = intrinsic
			.get_declaration(self.ictx.mol, &[args[0].get_type()])
			.unwrap_or_else(|| panic!("cannot declare LLVM intrinsic: {name}"));
		let args = args.iter().map(|&a| a.into()).collect::<Vec<_>>();
		match self
			.ictx
			.builder
			.build_call(fn_val, &args, "")
			.unwrap()
			.try_as_basic_value()
		{
			inkwell::values::ValueKind::Basic(v) => v,
			inkwell::values::ValueKind::Instruction(_) => unreachable!(),
		}
	}

	fn dot(&self, a: BasicValueEnum<'ctx>, b: BasicValueEnum<'ctx>) -> BasicValueEnum<'ctx> {
		let prod = self.bin(InstructionOpcode::FMul, a, b);
		let n = prod.into_vector_value().get_type().get_size();
		let mut acc = self.extract(prod, 0);
		for i in 1..n {
			acc = self.bin(InstructionOpcode::FAdd, acc, self.extract(prod, i));
		}
		acc
	}

	fn length(&self, v: BasicValueEnum<'ctx>) -> BasicValueEnum<'ctx> {
		let d = self.dot(v, v);
		self.intrinsic("llvm.sqrt", &[d])
	}

	fn clamp(
		&self,
		x: BasicValueEnum<'ctx>,
		lo: BasicValueEnum<'ctx>,
		hi: BasicValueEnum<'ctx>,
	) -> BasicValueEnum<'ctx> {
		let x = self.intrinsic("llvm.maxnum", &[x, lo]);
		self.intrinsic("llvm.minnum", &[x, hi])
	}

	fn columns(&self, m: BasicValueEnum<'ctx>) -> Vec<BasicValueEnum<'ctx>> {
		let n = m.into_array_value().get_type().len();
		(0..n).map(|i| self.extract(m, i)).collect()
	}

	fn mat_mul_vec(&self, m: BasicValueEnum<'ctx>, v: BasicValueEnum<'ctx>) -> BasicValueEnum<'ctx> {
		let cols = self.columns(m);
		let col_ty = cols[0].get_type();
		let mut acc: Option<BasicValueEnum> = None;
		for (i, col) in cols.into_iter().enumerate() {
			let s = self.splat(col_ty, self.extract(v, i as u32));
			let term = self.bin(InstructionOpcode::FMul, col, s);
			acc = Some(match acc {
				Some(a) => self.bin(InstructionOpcode::FAdd, a, term),
				None => term,
			});
		}
		acc.unwrap()
	}

	pub fn math(
		&self,
		op: MathOp,
		ty: BasicTypeEnum<'ctx>,
		args: &[BasicValueEnum<'ctx>],
	) -> BasicValueEnum<'ctx> {
		use InstructionOpcode::*;
		use MathOp::*;

		let a = args[0];
		match op {
			Abs => self.intrinsic("llvm.fabs", args),
			Sqrt => self.intrinsic("llvm.sqrt", args),
			Floor => self.intrinsic("llvm.floor", args),
			Ceil => self.intrinsic("llvm.ceil", args),
			Round => self.intrinsic("llvm.round", args),
			Exp => self.intrinsic("llvm.exp", args),
			Exp2 => self.intrinsic("llvm.exp2", args),
			Log => self.intrinsic("llvm.log", args),
			Log2 => self.intrinsic("llvm.log2", args),
			Sin => self.intrinsic("llvm.sin", args),
			Cos => self.intrinsic("llvm.cos", args),
			Atan => self.intrinsic("llvm.atan", args),
			Acos => self.intrinsic("llvm.acos", args),
			Pow => self.intrinsic("llvm.pow", args),
			Atan2 => self.intrinsic("llvm.atan2", args),
			Min => self.intrinsic("llvm.minnum", args),
			Max => self.intrinsic("llvm.maxnum", args),
			Fma => self.intrinsic("llvm.fma", args),

			Fract => {
				let fl = self.intrinsic("llvm.floor", &[a]);
				self.bin(FSub, a, fl)
			}
			Sign => {
				let one = self.fconst(ty, 1.0);
				let zero = self.fconst(ty, 0.0);
				let signed = self.intrinsic("llvm.copysign", &[one, a]);
				let is_zero = self.fcmp(FloatPredicate::OEQ, a, zero);
				self.select(is_zero, zero, signed)
			}
			Clamp => self.clamp(a, args[1], args[2]),
			Mix => {
				let d = self.bin(FSub, args[1], a);
				let d = self.bin(FMul, d, args[2]);
				self.bin(FAdd, a, d)
			}
			Step => {
				let lt = self.fcmp(FloatPredicate::OLT, args[1], a);
				self.select(lt, self.fconst(ty, 0.0), self.fconst(ty, 1.0))
			}
			Smoothstep => {
				let num = self.bin(FSub, args[2], a);
				let den = self.bin(FSub, args[1], a);
				let t = self.bin(FDiv, num, den);
				let t = self.clamp(t, self.fconst(ty, 0.0), self.fconst(ty, 1.0));
				let two_t = self.bin(FMul, self.fconst(ty, 2.0), t);
				let k = self.bin(FSub, self.fconst(ty, 3.0), two_t);
				let tt = self.bin(FMul, t, t);
				self.bin(FMul, tt, k)
			}

			Dot => self.dot(a, args[1]),
			Length => self.length(a),
			Distance => {
				let d = self.bin(FSub, a, args[1]);
				self.length(d)
			}
			Normalize => {
				let len = self.length(a);
				let len = self.splat(a.get_type(), len);
				self.bin(FDiv, a, len)
			}
			Reflect => {
				let n = args[1];
				let d = self.dot(n, a);
				let d = self.bin(
					FMul,
					d,
					d.get_type().into_float_type().const_float(2.0).into(),
				);
				let s = self.splat(a.get_type(), d);
				let s = self.bin(FMul, n, s);
				self.bin(FSub, a, s)
			}
			Cross => {
				let b = args[1];
				let c = |i| self.extract(a, i);
				let d = |i| self.extract(b, i);
				let comp = |i, j| {
					let l = self.bin(FMul, c(i), d(j));
					let r = self.bin(FMul, c(j), d(i));
					self.bin(FSub, l, r)
				};
				self.construct(ty, &[comp(1, 2), comp(2, 0), comp(0, 1)])
			}

			MatTimesVec => self.mat_mul_vec(a, args[1]),
			VecTimesMat => {
				let comps = self
					.columns(args[1])
					.into_iter()
					.map(|col| self.dot(a, col))
					.collect::<Vec<_>>();
				self.construct(ty, &comps)
			}
			MatTimesMat => {
				let cols = self
					.columns(args[1])
					.into_iter()
					.map(|col| self.mat_mul_vec(a, col))
					.collect::<Vec<_>>();
				self.construct(ty, &cols)
			}
			Transpose => {
				let src = self.columns(a);
				let BasicTypeEnum::ArrayType(at) = ty else {
					unreachable!()
				};
				let col_ty = at.get_element_type();
				let rows = col_ty.into_vector_type().get_size();
				let cols = (0..at.len())
					.map(|j| {
						let comps = (0..rows)
							.map(|i| self.extract(src[i as usize], j))
							.collect::<Vec<_>>();
						self.construct(col_ty, &comps)
					})
					.collect::<Vec<_>>();
				self.construct(ty, &cols)
			}

			Bitcast => self.ictx.builder.build_bit_cast(a, ty, "").unwrap(),
		}
	}
}
