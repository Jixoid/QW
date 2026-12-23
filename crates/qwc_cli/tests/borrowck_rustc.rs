// SPDX-License-Identifier: GPL-3.0-only
//
// This file is licensed under the GNU General Public License version 3 only (GPLv3).
//
// You should have received a copy of the GNU General Public License
// along with QW. If not, see <https://www.gnu.org/licenses/>.
//
// Copyright Kadir Aydın

//! Borrow-checker test suite adapted from rustc's UI tests
//! (`tests/ui/{borrowck,moves,nll}/`).
//! `rustc/LICENSE-MIT` holds their license.

use std::{
	fs,
	path::PathBuf,
	process::{Command, Output},
	sync::atomic::{AtomicU64, Ordering},
};


static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TestEnv {
	dir: PathBuf,
}

impl TestEnv {
	fn new(name: &str) -> Self {
		let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
		let dir = std::env::temp_dir().join(format!(
			"qw_borrowck_rustc_{}_{}_{}",
			name,
			std::process::id(),
			id
		));
		let _ = fs::remove_dir_all(&dir);
		fs::create_dir_all(&dir).expect("failed to create temp test dir");
		Self { dir }
	}

	fn write_src(&self, filename: &str, content: &str) -> PathBuf {
		let path = self.dir.join(filename);
		if let Some(parent) = path.parent() {
			fs::create_dir_all(parent).unwrap();
		}
		fs::write(&path, content).expect("failed to write source file");
		path
	}

	fn check(&self, src: &str) -> Output {
		self.write_src("qw.conf", "name: \"test_pkg\"\ndesc: \"\"\nvers: \"0.1.0\"\n");
		self.write_src("src/main.qw", src);

		let mut cmd = Command::new(env!("CARGO_BIN_EXE_qw"));
		cmd.args(["check", "--path", self.dir.to_str().unwrap()]);
		cmd.output().expect("failed to execute QW compiler")
	}

	fn check_ok(&self, src: &str) {
		let out = self.check(src);
		let stdout = String::from_utf8_lossy(&out.stdout);
		let stderr = String::from_utf8_lossy(&out.stderr);
		assert!(
			out.status.success(),
			"expected check to succeed.\nstdout:\n{stdout}\nstderr:\n{stderr}"
		);
	}

	/// Expects a semantic/borrow-checker error (not a parser error or panic).
	fn check_borrow_err(&self, src: &str) {
		let out = self.check(src);
		let stdout = String::from_utf8_lossy(&out.stdout);
		let stderr = String::from_utf8_lossy(&out.stderr);
		let combined = format!("{stdout}\n{stderr}");
		assert!(
			!out.status.success(),
			"expected borrow-checker error, but compilation SUCCEEDED.\nstdout:\n{stdout}\nstderr:\n{stderr}"
		);
		assert!(
			!combined.contains("panicked at"),
			"compiler panicked instead of emitting diagnostic!\n{combined}"
		);
		// Ensure it didn't fail due to a syntax/unresolved-symbol error in our test translation.
		let is_syntax_or_name_err = combined.contains("error: expected ")
			|| combined.contains("not found in this scope")
			|| combined.contains("unexpected token")
			|| combined.contains("undefined ");
		assert!(
			!is_syntax_or_name_err,
			"test failed with syntax/name error instead of borrow error:\n{combined}"
		);
	}
}

impl Drop for TestEnv {
	fn drop(&mut self) {
		let _ = fs::remove_dir_all(&self.dir);
	}
}


// ============================================================================
// 1. Access Permissions & Mutability
// ============================================================================

/// Adapted from rustc: `tests/ui/borrowck/borrowck-access-permissions.rs` (local)
#[test]
fn rustc_access_perm_mut_borrow_of_imm_local() {
	let env = TestEnv::new("access_perm_imm_local");
	env.check_borrow_err(
		r#"
fun main() -> i32 {
	let x = 1;
	let _y = x.&uniq;
	0
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-access-permissions.rs` (ref deref)
#[test]
fn rustc_access_perm_mut_borrow_of_imm_ref() {
	let env = TestEnv::new("access_perm_imm_ref");
	env.check_borrow_err(
		r#"
fun main() -> i32 {
	let x = 1;
	let r = x.&;
	let _y = r.^.&uniq;
	0
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-borrow-mut-base-ptr-in-aliasable-loc.rs` (`foo`)
#[test]
fn rustc_access_perm_assign_through_shared_ref_to_uniq_ref() {
	let env = TestEnv::new("assign_through_shared_uniq");
	env.check_borrow_err(
		r#"
fun foo(t0: &&uniq i32) {
	let t1 = t0;
	let _p: &i32 = t0.^.^.&;
	t1.^.^ = 22;
}

fun main() -> i32 { 0 }
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-borrow-mut-base-ptr-in-aliasable-loc.rs` (`foo4`)
#[test]
fn rustc_access_perm_reborrow_uniq_through_shared_ref() {
	let env = TestEnv::new("reborrow_uniq_through_shared");
	env.check_borrow_err(
		r#"
fun foo4(t0: &&uniq i32) {
	let x: &uniq i32 = t0.^.^.&uniq;
	x.^ = 1;
}

fun main() -> i32 { 0 }
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-access-permissions.rs` (struct with &mut behind &)
#[test]
fn rustc_access_perm_mut_field_behind_shared_ref() {
	let env = TestEnv::new("mut_field_behind_shared");
	env.check_borrow_err(
		r#"
struct Foo {
	f: &uniq i32;
	g: &i32;
}

fun bad(foo_ref: &Foo) {
	let _y = foo_ref.f.^.&uniq;
	_y.^ = 99;
}

fun main() -> i32 { 0 }
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-freeze-frozen-mut.rs`
#[test]
fn rustc_freeze_frozen_mut() {
	let env = TestEnv::new("freeze_frozen_mut");
	env.check_ok(
		r#"
struct MutBox {
	data: &uniq i32;
}

fun get(ms: &MutBox) -> &@ms i32 {
	ms.data.^.&
}

fun main() -> i32 {
	var data = 1;
	{
		let mb = MutBox { data: data.&uniq };
		mb.data.^ = 5;
		let a = get(mb.&);
		let b = get(mb.&);
		let _sum = a.^ + b.^;
	}
	data
}
"#,
	);
}


// ============================================================================
// 2. Aliasing & Borrow Conflicts
// ============================================================================

/// Adapted from rustc: `tests/ui/borrowck/borrowck-borrow-from-stack-variable.rs` (`borrow_same_field_twice_mut_mut`)
#[test]
fn rustc_borrow_same_field_twice_mut_mut() {
	let env = TestEnv::new("same_field_mut_mut");
	env.check_borrow_err(
		r#"
struct Bar { int1: i32; int2: i32; }
struct Foo { bar1: Bar; bar2: Bar; }

fun main() -> i32 {
	var foo = Foo { bar1: Bar { int1: 1, int2: 2 }, bar2: Bar { int1: 3, int2: 4 } };
	let b1 = foo.bar1.&uniq;
	let _b2 = foo.bar1.&uniq;
	b1.int1
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-borrow-from-stack-variable.rs` (`borrow_same_field_twice_mut_imm`)
#[test]
fn rustc_borrow_same_field_twice_mut_imm() {
	let env = TestEnv::new("same_field_mut_imm");
	env.check_borrow_err(
		r#"
struct Bar { int1: i32; int2: i32; }
struct Foo { bar1: Bar; bar2: Bar; }

fun main() -> i32 {
	var foo = Foo { bar1: Bar { int1: 1, int2: 2 }, bar2: Bar { int1: 3, int2: 4 } };
	let b1 = foo.bar1.&uniq;
	let _b2 = foo.bar1.&;
	b1.int1
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-borrow-from-stack-variable.rs` (`borrow_same_field_twice_imm_mut`)
#[test]
fn rustc_borrow_same_field_twice_imm_mut() {
	let env = TestEnv::new("same_field_imm_mut");
	env.check_borrow_err(
		r#"
struct Bar { int1: i32; int2: i32; }
struct Foo { bar1: Bar; bar2: Bar; }

fun main() -> i32 {
	var foo = Foo { bar1: Bar { int1: 1, int2: 2 }, bar2: Bar { int1: 3, int2: 4 } };
	let b1 = foo.bar1.&;
	let _b2 = foo.bar1.&uniq;
	b1.int1
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-borrow-from-stack-variable.rs` (`borrow_same_field_twice_imm_imm`)
#[test]
fn rustc_borrow_same_field_twice_imm_imm() {
	let env = TestEnv::new("same_field_imm_imm");
	env.check_ok(
		r#"
struct Bar { int1: i32; int2: i32; }
struct Foo { bar1: Bar; bar2: Bar; }

fun main() -> i32 {
	var foo = Foo { bar1: Bar { int1: 1, int2: 2 }, bar2: Bar { int1: 3, int2: 4 } };
	let b1 = foo.bar1.&;
	let b2 = foo.bar1.&;
	b1.int1 + b2.int2
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-borrow-from-stack-variable.rs` (`borrow_both_mut`)
#[test]
fn rustc_borrow_disjoint_fields_both_mut() {
	let env = TestEnv::new("disjoint_both_mut");
	env.check_ok(
		r#"
struct Bar { int1: i32; int2: i32; }
struct Foo { bar1: Bar; bar2: Bar; }

fun main() -> i32 {
	var foo = Foo { bar1: Bar { int1: 1, int2: 2 }, bar2: Bar { int1: 3, int2: 4 } };
	let b1 = foo.bar1.&uniq;
	let b2 = foo.bar2.&uniq;
	b1.int1 = 10;
	b2.int2 = 20;
	b1.int1 + b2.int2
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-borrow-from-stack-variable.rs` (`borrow_long_path_both_mut`)
#[test]
fn rustc_borrow_long_path_disjoint_both_mut() {
	let env = TestEnv::new("long_path_disjoint");
	env.check_ok(
		r#"
struct Bar { int1: i32; int2: i32; }
struct Foo { bar1: Bar; bar2: Bar; }

fun main() -> i32 {
	var foo = Foo { bar1: Bar { int1: 1, int2: 2 }, bar2: Bar { int1: 3, int2: 4 } };
	let p1 = foo.bar1.int1.&uniq;
	let p2 = foo.bar2.int2.&uniq;
	p1.^ = 10;
	p2.^ = 20;
	p1.^ + p2.^
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-borrow-from-stack-variable.rs` (`borrow_mut_and_base_imm`)
#[test]
fn rustc_borrow_mut_subpath_and_base_imm() {
	let env = TestEnv::new("mut_subpath_base_imm");
	env.check_borrow_err(
		r#"
struct Bar { int1: i32; int2: i32; }
struct Foo { bar1: Bar; bar2: Bar; }

fun main() -> i32 {
	var foo = Foo { bar1: Bar { int1: 1, int2: 2 }, bar2: Bar { int1: 3, int2: 4 } };
	let b1 = foo.bar1.int1.&uniq;
	let _f1 = foo.bar1.&;
	b1.^
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-borrow-from-stack-variable.rs` (`borrow_imm_and_base_mut`)
#[test]
fn rustc_borrow_imm_subpath_and_base_mut() {
	let env = TestEnv::new("imm_subpath_base_mut");
	env.check_borrow_err(
		r#"
struct Bar { int1: i32; int2: i32; }
struct Foo { bar1: Bar; bar2: Bar; }

fun main() -> i32 {
	var foo = Foo { bar1: Bar { int1: 1, int2: 2 }, bar2: Bar { int1: 3, int2: 4 } };
	let b1 = foo.bar1.int1.&;
	let _f1 = foo.bar1.&uniq;
	b1.^
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-assign-comp.rs` (`a`)
#[test]
fn rustc_assign_field_while_whole_borrowed() {
	let env = TestEnv::new("assign_field_while_borrowed");
	env.check_borrow_err(
		r#"
struct Point { x: i32; y: i32; }

fun main() -> i32 {
	var p = Point { x: 3, y: 4 };
	let q = p.&;
	p.x = 5;
	q.x
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-assign-comp.rs` (`c`)
#[test]
fn rustc_assign_whole_while_field_borrowed() {
	let env = TestEnv::new("assign_whole_while_field_borrowed");
	env.check_borrow_err(
		r#"
struct Point { x: i32; y: i32; }

fun main() -> i32 {
	var p = Point { x: 3, y: 4 };
	let q = p.y.&;
	p = Point { x: 5, y: 7 };
	q.^
}
"#,
	);
}

/// Adapted from rustc: reading a variable while it is mutably borrowed (E0503)
#[test]
fn rustc_read_local_while_mutably_borrowed() {
	let env = TestEnv::new("read_while_mut_borrowed");
	env.check_borrow_err(
		r#"
fun main() -> i32 {
	var x = 1;
	let r = x.&uniq;
	let v = x;
	r.^ = 2;
	v
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-assign-to-andmut-in-borrowed-loc.rs`
#[test]
fn rustc_assign_to_andmut_in_borrowed_loc() {
	let env = TestEnv::new("assign_andmut_in_borrowed_loc");
	env.check_borrow_err(
		r#"
struct S { pointer: &uniq i32; }

fun copy_borrowed_ptr(p: &uniq S) -> S {
	S { pointer: p.pointer.^.&uniq }
}

fun main() -> i32 {
	var x = 1;
	var y = S { pointer: x.&uniq };
	let z = copy_borrowed_ptr(y.&uniq);
	y.pointer.^ = 2;
	z.pointer.^
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-mut-borrow-of-mut-base-ptr.rs` (`foo`)
#[test]
fn rustc_mut_borrow_of_mut_base_ptr_while_pointee_borrowed() {
	let env = TestEnv::new("mut_borrow_base_ptr");
	env.check_borrow_err(
		r#"
fun use_ref(_r: &i32) {}

fun foo(var t0: &uniq i32) {
	let p: &i32 = t0.^.&;
	let t2 = t0.&uniq;
	t2.^.^ = t2.^.^ + 1;
	use_ref(p);
}

fun main() -> i32 { 0 }
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-borrow-mut-base-ptr-in-aliasable-loc.rs` (`foo3`)
#[test]
fn rustc_reborrow_uniq_and_read_orig() {
	let env = TestEnv::new("reborrow_uniq_read_orig");
	env.check_borrow_err(
		r#"
fun foo3(t0: &uniq &uniq i32) {
	let t1 = t0.^.&uniq;
	let _p: &i32 = t0.^.^.&;
	t1.^.^ = 22;
}

fun main() -> i32 { 0 }
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-borrow-mut-object-twice.rs`
#[test]
fn rustc_borrow_mut_method_twice() {
	let env = TestEnv::new("borrow_mut_method_twice");
	env.check_borrow_err(
		r#"
struct Foo { val: i32; }

impl Foo {
	fun f1(&uniq self) -> &@self i32 { self.val.& }
	fun f2(&uniq self) { self.val = 2; }
}

fun use_ref(_r: &i32) {}

fun test(x: &uniq Foo) {
	let y = x.f1();
	x.f2();
	use_ref(y);
}

fun main() -> i32 { 0 }
"#,
	);
}


// ============================================================================
// 3. Loops & Control Flow
// ============================================================================

/// Adapted from rustc: `tests/ui/borrowck/borrowck-lend-flow-loop.rs` (`loop_overarching_alias_mut`)
#[test]
fn rustc_lend_flow_loop_ended_before_loop() {
	let env = TestEnv::new("lend_flow_ended_before_loop");
	env.check_ok(
		r#"
fun borrow(_v: &i32) {}

fun main() -> i32 {
	var v = 3;
	let x = v.&uniq;
	x.^ = x.^ + 1;
	var i = 0;
	while i < 3 {
		borrow(v.&);
		i = i + 1;
	}
	v
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-lend-flow-loop.rs` (`block_overarching_alias_mut`)
#[test]
fn rustc_lend_flow_loop_overarching_alias_mut() {
	let env = TestEnv::new("lend_flow_overarching_alias");
	env.check_borrow_err(
		r#"
fun borrow(_v: &i32) {}

fun main() -> i32 {
	var v = 3;
	let x = v.&uniq;
	var i = 0;
	while i < 3 {
		borrow(v.&);
		i = i + 1;
	}
	x.^ = 5;
	v
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-lend-flow-loop.rs` (`while_aliased_mut_cond`)
#[test]
fn rustc_lend_flow_while_aliased_mut_cond() {
	let env = TestEnv::new("lend_flow_while_cond");
	env.check_borrow_err(
		r#"
fun borrow(_v: &i32) {}

fun test(cond: bool, cond2: bool) {
	var v = 3;
	var w = 4;
	var x = w.&uniq;
	while cond {
		x.^ = x.^ + 1;
		borrow(v.&);
		if cond2 {
			x = v.&uniq;
		}
	}
}

fun main() -> i32 { 0 }
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-lend-flow-loop.rs` (`while_aliased_mut`)
#[test]
fn rustc_lend_flow_loop_reborrow_each_iter() {
	let env = TestEnv::new("lend_flow_reborrow_iter");
	env.check_ok(
		r#"
fun borrow_mut(_v: &uniq i32) {}

fun test(cond: bool) {
	var v = 3;
	var w = 4;
	var _x = w.&;
	while cond {
		borrow_mut(v.&uniq);
		_x = v.&;
	}
}

fun main() -> i32 { 0 }
"#,
	);
}

/// Adapted from rustc: moving a non-Copy value inside a loop
#[test]
fn rustc_move_inside_loop() {
	let env = TestEnv::new("move_inside_loop");
	env.check_borrow_err(
		r#"
struct Token { id: i32; }

fun consume(_t: Token) {}

fun test(cond: bool) {
	let t = Token { id: 1 };
	while cond {
		consume(t);
	}
}

fun main() -> i32 { 0 }
"#,
	);
}


// ============================================================================
// 4. Two-Phase Borrows
// ============================================================================

/// Adapted from rustc: `tests/ui/borrowck/two-phase-reservation-sharing-interference-2.rs` (`reservation_allowed`)
#[test]
fn rustc_two_phase_reservation_allowed() {
	let env = TestEnv::new("two_phase_reservation_ok");
	env.check_ok(
		r#"
struct Bag { n: i32; }

impl Bag {
	fun len(&self) -> i32 { self.n }
	fun push(&uniq self, v: i32) { self.n = self.n + v; }
}

fun main() -> i32 {
	var v = Bag { n: 3 };
	v.push(v.len());
	let shared = v.&;
	v.push(shared.len());
	v.n
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/two-phase-reservation-sharing-interference-2.rs` (`activation_conflict`)
#[test]
fn rustc_two_phase_activation_conflict() {
	let env = TestEnv::new("two_phase_activation_conflict");
	env.check_borrow_err(
		r#"
struct Bag { n: i32; }

impl Bag {
	fun extend(&uniq self, other: &Bag) { self.n = self.n + other.n; }
}

fun main() -> i32 {
	var v = Bag { n: 3 };
	v.extend(v.&);
	v.n
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/two-phase-cannot-nest-mut-self-calls.rs`
#[test]
fn rustc_two_phase_cannot_nest_mut_self_calls() {
	let env = TestEnv::new("two_phase_nest_mut_self");
	env.check_borrow_err(
		r#"
struct Bag { n: i32; }

impl Bag {
	fun get(&self, idx: i32) -> i32 { self.n + idx }
	fun push(&uniq self, v: i32) { self.n = self.n + v; }
}

fun main() -> i32 {
	var v = Bag { n: 1 };
	v.get({
		v.push(2);
		0
	})
}
"#,
	);
}


// ============================================================================
// 5. Moves & Partial Moves
// ============================================================================

/// Adapted from rustc: `tests/ui/borrowck/borrowck-loan-blocks-move.rs`
#[test]
fn rustc_loan_blocks_move() {
	let env = TestEnv::new("loan_blocks_move");
	env.check_borrow_err(
		r#"
struct Boxed { v: i32; }
fun take(_b: Boxed) {}
fun use_ref(_r: &Boxed) {}

fun main() -> i32 {
	let v = Boxed { v: 3 };
	let w = v.&;
	take(v);
	use_ref(w);
	0
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/moves/move-out-of-field.rs`
#[test]
fn rustc_move_out_of_field_ok() {
	let env = TestEnv::new("move_out_of_field_ok");
	env.check_ok(
		r#"
struct Inner { v: i32; }
struct Outer { s: Inner; }

fun to_inner(o: Outer) -> Inner {
	o.s
}

fun main() -> i32 {
	let o = Outer { s: Inner { v: 42 } };
	let inner = to_inner(o);
	inner.v
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/moves/move-out-of-shared-ref-deref.rs`
#[test]
fn rustc_move_out_of_shared_ref_deref() {
	let env = TestEnv::new("move_out_of_shared_ref");
	env.check_borrow_err(
		r#"
struct NonCopy { v: i32; }
fun take(_x: NonCopy) {}

fun bad(r: &NonCopy) {
	take(r.^);
}

fun main() -> i32 { 0 }
"#,
	);
}

/// Adapted from rustc: moving a non-Copy value out of `&mut T` deref
#[test]
fn rustc_move_out_of_uniq_ref_deref() {
	let env = TestEnv::new("move_out_of_uniq_ref");
	env.check_borrow_err(
		r#"
struct NonCopy { v: i32; }
fun take(_x: NonCopy) {}

fun bad(r: &uniq NonCopy) {
	take(r.^);
}

fun main() -> i32 { 0 }
"#,
	);
}

/// Adapted from rustc: `tests/ui/moves/move-out-of-array-1.rs`
#[test]
fn rustc_move_out_of_array_index() {
	let env = TestEnv::new("move_out_of_array_index");
	env.check_borrow_err(
		r#"
struct D { x: i32; }

fun foo(a: [4]D, i: usize) -> D {
	a[i]
}

fun main() -> i32 { 0 }
"#,
	);
}

/// Adapted from rustc: `tests/ui/borrowck/borrowck-move-out-of-struct-with-dtor.rs`
#[test]
fn rustc_move_out_of_struct_with_drop() {
	let env = TestEnv::new("move_out_of_struct_with_drop");
	env.check_borrow_err(
		r#"
use core::ops::Drop;

struct Inner { v: i32; }
struct HasDrop { f: Inner; }

impl HasDrop: Drop {
	fun drop(self) {}
}

fun take(_i: Inner) {}

fun main() -> i32 {
	let s = HasDrop { f: Inner { v: 1 } };
	take(s.f);
	0
}
"#,
	);
}

/// Adapted from rustc: re-initializing a moved variable before next use
#[test]
fn rustc_reinit_after_move_ok() {
	let env = TestEnv::new("reinit_after_move_ok");
	env.check_ok(
		r#"
struct Token { id: i32; }
fun take(_t: Token) {}

fun main() -> i32 {
	var t = Token { id: 1 };
	take(t);
	t = Token { id: 2 };
	take(t);
	0
}
"#,
	);
}

/// Adapted from rustc: conditional move in `if` branch followed by use
#[test]
fn rustc_conditional_move_then_use() {
	let env = TestEnv::new("conditional_move_use");
	env.check_borrow_err(
		r#"
struct Token { id: i32; }
fun take(_t: Token) {}

fun test(cond: bool) {
	let t = Token { id: 1 };
	if cond {
		take(t);
	}
	take(t);
}

fun main() -> i32 { 0 }
"#,
	);
}


// ============================================================================
// 6. Lifetimes, Escaping References & NLL/Polonius
// ============================================================================

/// Adapted from rustc: `tests/ui/nll/borrowed-local-error.rs`
#[test]
fn rustc_nll_borrowed_local_error() {
	let env = TestEnv::new("nll_borrowed_local_error");
	env.check_borrow_err(
		r#"
fun gimme(x: &i32) -> &@x i32 { x }

fun main() -> i32 {
	let a = 1;
	var x = a.&;
	{
		let v = 22;
		x = gimme(v.&);
	}
	x.^
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/nll/borrowed-temporary-error.rs`
#[test]
fn rustc_nll_borrowed_temporary_error() {
	let env = TestEnv::new("nll_borrowed_temp_error");
	env.check_borrow_err(
		r#"
fun gimme(x: &i32) -> &@x i32 { x }
fun make() -> i32 { 22 }

fun main() -> i32 {
	let a = 1;
	var x = a.&;
	{
		x = gimme(make().&);
	}
	x.^
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/nll/borrowed-universal-error.rs`
#[test]
fn rustc_nll_borrowed_universal_error() {
	let env = TestEnv::new("nll_borrowed_universal_error");
	env.check_borrow_err(
		r#"
fun gimme(x: &i32) -> &@x i32 { x }

fun foo(x: &i32) -> &@x i32 {
	let v = 22;
	gimme(v.&)
}

fun main() -> i32 { 0 }
"#,
	);
}

/// Adapted from rustc: returning a struct containing a reference to a local
#[test]
fn rustc_nll_return_local_via_struct() {
	let env = TestEnv::new("nll_return_local_via_struct");
	env.check_borrow_err(
		r#"
struct Wrap { r: &i32; }

fun bad() -> Wrap {
	let x = 42;
	Wrap { r: x.& }
}

fun main() -> i32 { 0 }
"#,
	);
}

/// Adapted from rustc: storing a reference to a local into an out-parameter (`&mut &T`)
#[test]
fn rustc_nll_store_local_into_out_param() {
	let env = TestEnv::new("nll_store_local_into_out_param");
	env.check_borrow_err(
		r#"
fun bad(out: &uniq &i32) {
	let x = 42;
	out.^ = x.&;
}

fun main() -> i32 { 0 }
"#,
	);
}

/// Adapted from rustc: `tests/ui/nll/capture-ref-in-struct.rs`
#[test]
fn rustc_nll_capture_ref_in_struct() {
	let env = TestEnv::new("nll_capture_ref_in_struct");
	env.check_borrow_err(
		r#"
struct SomeStruct {
	p: &uniq &i32;
	y: &i32;
}

impl SomeStruct {
	fun invoke(self) {
		self.p.^ = self.y;
	}
}

fun deref(_r: &i32) {}

fun main() -> i32 {
	let x = 44;
	var p = x.&;
	{
		let y = 22;
		let s = SomeStruct {
			p: p.&uniq,
			y: y.&,
		};
		s.invoke();
	}
	deref(p);
	0
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/nll/get_default.rs` (`ok` - Polonius Problem Case #3)
#[test]
fn rustc_nll_polonius_get_default_ok() {
	let env = TestEnv::new("polonius_get_default_ok");
	env.check_ok(
		r#"
struct Map { val: i32; has: bool; }

impl Map {
	fun has_key(&self) -> bool { self.has }
	fun get(&self) -> &@self i32 { self.val.& }
	fun set(&uniq self, v: i32) { self.val = v; self.has = true; }
}

fun get_or_insert(map: &uniq Map) -> &@map i32 {
	let r = map.get();
	if map.has_key() {
		ret r;
	}
	map.set(42);
	map.get()
}

fun main() -> i32 {
	var m = Map { val: 0, has: false };
	get_or_insert(m.&uniq).^
}
"#,
	);
}

/// Adapted from rustc: `tests/ui/nll/get_default.rs` (`err` - mutate while ref returned)
#[test]
fn rustc_nll_polonius_get_default_err() {
	let env = TestEnv::new("polonius_get_default_err");
	env.check_borrow_err(
		r#"
struct Map { val: i32; has: bool; }

impl Map {
	fun has_key(&self) -> bool { self.has }
	fun get(&self) -> &@self i32 { self.val.& }
	fun set(&uniq self, v: i32) { self.val = v; self.has = true; }
}

fun bad(map: &uniq Map) -> &@map i32 {
	let r = map.get();
	if map.has_key() {
		map.set(99);
		ret r;
	}
	map.set(42);
	map.get()
}

fun main() -> i32 { 0 }
"#,
	);
}
