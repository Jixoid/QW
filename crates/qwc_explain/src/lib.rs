// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın


use std::path::Path;
use owo_colors::OwoColorize;

use qwc_arena::Files;
use qwc_ast::{self as ast, PushOkApi};
use qwc_hir::self as hir;
use qwc_diagnostic::msg::*;
use qwc_hir_gen::HGen;
use qwc_intrinsic::CoreKrate;
use qwc_parse::Parse;
use qwc_resolve::{Imod, ScopeCollector};
use qwc_string_interner::StrInterner;
use qwc_target::DialectOption;


fn test_code(file: &str) {
	let ast = &mut ast::Krate::default();
	let sin = &mut StrInterner::default();
	let sid = sin.sid("test");
	let far = &mut Files::default();
	let fi = {
		let fid = far.add_buffer(Path::new("test.qw"), file.to_string().into_bytes());
		far.get(fid)
	};


	// Parse
	let root_path = ast.push(ast::DefPath::Root(sid));
	let (pos, rng, sum) = Parse::parse(ast, root_path, sin, far, fi);
	let root = ast::Item {
		pos,
		vis: ast::Visibility::Inherited,
		name: None,
		kind: ast::ItemKind::Krate(rng),
		path: root_path,
	}
	.push(ast);

	ast.set_root(root);


	// Write
	println!();
	println!("{}", ast::Dump { cre: ast, far, sin });
	println!();

	if !sum.is_empty() {
		for msg in &sum {
			println!("{}", msg.display_human(far));
		}
		println!("{}", sum);

		return;
	}


	// Layout


	// Core & Imods
	let mut deps = hir::Deps::default();
	let cfg = ast::CfgCtx::new(qwc_target::Triple::host());
	let core = match CoreKrate::build(&mut deps, sin, far, &cfg, DialectOption::empty()) {
		Ok(core) => core,
		Err(sum) => {
			for msg in &sum {
				println!("{}", msg.display_human(far));
			}
			return;
		}
	};
	let imods = [Imod::new(sin.sid_core(), &core.exp)];
	let imod_cids = [core.cid];


	// Scope
	let (scp, implst) = ScopeCollector::collect(ast, sin, &imods)
		.map_err(|_| ())
		.unwrap();


	// HGen
	let (_hir, sum) = HGen::low(
		ast,
		sin,
		far,
		&scp,
		implst,
		&imod_cids,
		&mut deps,
		DialectOption::empty(),
	);

	if !sum.is_empty() {
		for msg in &sum {
			println!("{}", msg.display_human(far));
		}
		println!("{}", sum);
	}
}


pub fn explain(code: String) {
	let trimmed = code.trim().trim_start_matches(['E', 'e']);
	let code = match u16::from_str_radix(trimmed, 16) {
		Ok(v) => v,
		Err(_) => {
			eprintln!(
				"{}{} {} is not a valid error code",
				"error".red().bold(),
				":".bright_black(),
				code
			);
			return;
		}
	};


	if MUTUALLY_CONTRADICTORY_DEFINITIONS.code().unwrap() == code {
		println!(
			"This error indicates that the specified properties are incompatible with each other."
		);

		test_code(
			r#"
  ![import, export]
  fun test() {}
"#,
		);
	} else if MISMATCHED_TYPES.code().unwrap() == code {
		println!(
			"This error occurs when a different type is assigned or given than the expected type."
		);

		test_code(
			r#"
  use core::types::*;

  ![entry]
  pub fun main() {
    let a: i32 = 1.0;
  }
"#,
		);
	} else if USE_OF_MOVED_VALUE.code().unwrap() == code {
		println!(
			"A non-`Copy` value was moved and then accessed again. Implement `core::marker::Copy` if bitwise copying is valid, or borrow it with `.&`."
		);
	} else if REPEATED_VALUE_IS_NOT_COPY.code().unwrap() == code {
		println!(
			"`[x; N]` evaluates `x` once and copies it, so its type must be `Copy`. Implement `core::marker::Copy` if bitwise copying is valid, or write the elements out as `[a, b]`."
		);
	} else if CANNOT_MOVE_OUT_OF_UNKNOWN_INDEX.code().unwrap() == code {
		println!(
			"Which element of an array was moved must be known when compiling. Use a constant index, borrow the element with `.&`, or take the array apart with a pattern."
		);
	} else if CANNOT_MOVE_OUT_OF_GLOBAL.code().unwrap() == code {
		println!(
			"A global keeps its value for the whole program, so it cannot be moved out. Borrow it with `.&`, or implement `core::marker::Copy` if bitwise copying is valid."
		);
	} else if CANNOT_FIND_LOOP_LABEL_X.code().unwrap() == code {
		println!("`break` and `continue` can name only a loop they are in.");
	} else if INDEX_X_IS_OUT_OF_BOUNDS_OF_X.code().unwrap() == code {
		println!(
			"The indices of an array of `N` elements are `0` to `N - 1`. An index known only at run time is checked when the program runs, except inside `unsafe`."
		);
	} else if LINEAR_VALUE_NOT_CONSUMED.code().unwrap() == code {
		println!(
			"A `![linear]` value cannot be dropped automatically; it must be explicitly consumed by a by-value method before leaving scope."
		);
	} else if LINEAR_CANNOT_IMPL_X.code().unwrap() == code {
		println!(
			"A `![linear]` type cannot implement `Copy` or `Drop` because linear values must be consumed explicitly exactly once."
		);
	} else if COPY_AND_DROP_CONFLICT.code().unwrap() == code {
		println!("A type cannot implement both `Copy` and `Drop`.");
	} else if BORROW_CONFLICT.code().unwrap() == code {
		println!(
			"A value cannot be borrowed as `&uniq` while another borrow (`&` or `&uniq`) of the same place is still active."
		);
	} else if CANNOT_USE_BORROWED.code().unwrap() == code {
		println!(
			"A borrowed value cannot be mutated, moved, or read (while uniquely borrowed) until the active borrow ends."
		);
	} else if RETURN_REF_TO_LOCAL.code().unwrap() == code {
		println!(
			"A function cannot return a reference pointing to a local variable or temporary that is destroyed when the function returns."
		);
	} else if RETURN_LIFETIME_MISMATCH.code().unwrap() == code {
		println!(
			"The returned reference originates from a parameter not listed in the declared return lifetime (`&@x` / `&@(x, y)` / `&.static`)."
		);
	} else if UNKNOWN_LIFETIME_PARAM.code().unwrap() == code {
		println!("The parameter named in `@param` does not exist in this function's parameter list.");
	} else if LIFETIME_PARAM_NOT_A_REF.code().unwrap() == code {
		println!(
			"Only parameters that contain a reference can be named in a return lifetime (`&@param`)."
		);
	} else if CANNOT_MOVE_OUT_OF_REF.code().unwrap() == code {
		println!("Cannot move a non-`Copy` value out from behind a `&` or `&uniq` reference.");
	} else if CANNOT_MOVE_OUT_OF_DROP.code().unwrap() == code {
		println!("Cannot partially move a field out of a type that implements `Drop`.");
	} else if CANNOT_MUTATE_BEHIND_SHARED_REF.code().unwrap() == code {
		println!(
			"Cannot assign to or uniquely borrow a place accessed through a shared `&` reference."
		);
	} else if BORROWED_VALUE_DOES_NOT_LIVE_LONG_ENOUGH.code().unwrap() == code {
		println!(
			"A borrowed local variable or temporary goes out of scope while a reference to it is still live."
		);
	} else if PARTIAL_BORROW_REQUIRES_STRUCT.code().unwrap() == code {
		println!("Partial borrows (`&{{field, uniq other}} T`) can only be used on struct types.");
	} else if PARTIAL_BORROW_DUPLICATE_FIELD.code().unwrap() == code {
		println!("Each field may appear at most once in a partial borrow view.");
	} else if PARTIAL_BORROW_FIELD_NOT_INCLUDED.code().unwrap() == code {
		println!("The accessed field was not listed in the partial borrow view `&{{...}}`.");
	} else if PARTIAL_BORROW_CANNOT_DEREF_WHOLE.code().unwrap() == code {
		println!(
			"Cannot dereference the entire struct through a partial borrow; access its listed fields directly."
		);
	} else if PARTIAL_BORROW_TOO_MANY_FIELDS.code().unwrap() == code {
		println!("Partial borrows currently support fields at indices 0..63.");
	} else if DYN_REQUIRES_TRAIT.code().unwrap() == code {
		println!(
			"`dyn` can only be applied to a `trait` type (e.g., `&dyn Draw` or `&uniq dyn Allocator`)."
		);
	} else if TRAIT_NOT_DYN_COMPATIBLE.code().unwrap() == code {
		println!(
			"A trait used with `dyn` must have only `&self`, `&uniq self`, or `&?uniq self` methods and must not return `Self` by value."
		);
	} else if SAM_REQUIRES_TRAIT.code().unwrap() == code {
		println!(
			"Parenthesized SAM syntax (`Trait(receiver?, Args...) -> Ret?`) can only be used on a `trait`."
		);
	} else if TRAIT_NOT_SAM.code().unwrap() == code {
		println!("Parenthesized SAM syntax requires a trait with exactly one abstract method.");
	} else if SAM_RECEIVER_MISMATCH.code().unwrap() == code {
		println!(
			"The receiver written in parenthesized SAM syntax (`&`, `&uniq`, `&?uniq`, `self`) is not compatible with the trait method's `self` parameter."
		);
	} else if IMPL_FOR_A_REFERENCE_X.code().unwrap() == code {
		println!(
			"`impl &T` is not allowed. Write `impl T` and take `&self` or `&uniq self`; for a trait whose receiver is open, `impl T: Add(&self, T)`. A slice works the same way: `impl [T]`."
		);
	} else if OPEN_RECEIVER_IS_WRITTEN_SELF.code().unwrap() == code {
		println!(
			"In `generic<self, Rhs> {{ trait Add {{ fun add(self, rhs: Rhs); }} }}`, `self` stands for the receiver each impl chooses: `Add(self, T)`, `Add(&self, T)` or `Add(&uniq self, T)`."
		);
	} else if OPEN_RECEIVER_NEEDS_ONE_METHOD.code().unwrap() == code {
		println!(
			"An impl chooses the receiver by the signature of the one method of the trait, so a trait in a `generic<self>` block has exactly one."
		);
	} else if RECEIVER_PARAMETER_IS_ONLY_FOR_TRAITS.code().unwrap() == code {
		println!(
			"The `self` parameter of a `generic<self>` block is the receiver of a trait method. Move other items out of the block."
		);
	} else if SAM_RECEIVER_IS_MISSING.code().unwrap() == code {
		println!(
			"`Trait(receiver, Args)` repeats the receiver of the method. Leave it out only when the method has no `self`."
		);
	} else if UNSIZED_X_CANNOT_BE_SELF.code().unwrap() == code {
		println!(
			"`[T]`, `str` and `dyn Trait` only exist behind a reference, so their methods take `&self` or `&uniq self`."
		);
	} else if POLY_MUT_REQUIRES_MUT_OR_POLY_PLACE.code().unwrap() == code {
		println!(
			"Taking a `&?uniq` reference requires a mutable place (`var` / `&uniq`) or a place derived from a `&?uniq` reference."
		);
	} else if INT_WIDTH_X_IS_NOT_BETWEEN_1_AND_128.code().unwrap() == code {
		println!("An integer type is named by its width in bits: `i1` to `i128` and `u1` to `u128`.");
	} else if ATOMIC_ORDERING_MUST_BE_CONSTANT.code().unwrap() == code {
		println!(
			"The ordering selects the instruction, so it must be written at the call: `counter.load(Ordering::Acquire)`."
		);
	} else if ORDERING_X_IS_NOT_VALID_FOR_X.code().unwrap() == code {
		println!(
			"A load, or a failed `compare_exchange`, cannot be `Release` or `AcqRel`; a store cannot be `Acquire` or `AcqRel`; a fence cannot be `Relaxed`."
		);
	} else if X_NEEDS_X_FOUND_X.code().unwrap() == code {
		println!(
			"The type argument does not fit: `NonZero<T>` takes integers, and `Atomic<T>` takes 8- to 64-bit integers, `bool` and raw pointers."
		);
	} else if VSCALE_CANNOT_EXIST_IN_X.code().unwrap() == code {
		println!(
			"A scalable SIMD vector `[T *]` has a target-dependent width and cannot be stored in structs, tuples, variants, arrays, or globals."
		);
	} else if VSCALE_NO_STATIC_SIZE.code().unwrap() == code {
		println!(
			"`size_of` and `align_of` cannot be evaluated on `[T *]` because its lane count depends on the target SIMD width; use `[T *]::lanes()` instead."
		);
	} else if SIMD_REQUIRES_SCALAR_ELEMENT.code().unwrap() == code {
		println!(
			"SIMD vectors `[T * N]` and `[T *]` only support scalar integer (`i8`..`i64`, `u8`..`u64`, `isize`, `usize`), float (`f16`, `f32`, `f64`), or `bool` elements."
		);
	} else if SIMD_INVALID_OP.code().unwrap() == code {
		println!(
			"The requested SIMD operation is not supported for this vector element type (for example, `sqrt` requires floats and bitwise reductions require integers or `bool`)."
		);
	} else {
		eprintln!(
			"{}{} E{:04x} is not a valid error code",
			"error".red().bold(),
			":".bright_black(),
			code
		)
	}
}
