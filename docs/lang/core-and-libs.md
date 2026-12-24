# Core Library & Built-in APIs

This document covers the `core::*` namespace, built-in primitive methods, compile-time layout queries, GPU shader helpers, direct system calls, and the bundled libraries under `libs/` from a QW developer's perspective.

> For how the compiler builds `libs/core/` and binds `![lang]` items internally, see [`../internals/lang-items.md`](../internals/lang-items.md).

---

## 1. The `core` Library & Bundled Libraries (`libs/`)

Every QW crate automatically has access to the `core` library (`libs/core/`), which is compiled from QW source before your crate. Alongside `core`, the repository ships:

- **`libs/core`**: Primitive types, operator/comparison/conversion traits, `Option` / `Result`, primitive methods, layout queries, GPU vector/matrix/shader helpers, and direct syscalls.
- **`libs/sys`**: Low-level OS/platform bindings. It exports only a platform-neutral surface: the traits and flags in `sys::base` (`base::io::IO` with its `FD` type, `base::mem::Mem`, `base::process::Process`, `base::time::Time`) and `sys::IO`, `sys::Mem`, `sys::Process` and `sys::Time`, which implement them for the target (Linux and Android through system calls, Windows through `kernel32.dll`). The platform modules themselves are private.
- **`libs/std`**: Standard library (`Vec`, `String`, `HashMap`, formatting, files and streams, time, random numbers, allocators, math), built on top of `sys` (section 7).
- **`libs/rtl`**: Per-target runtime start objects (`crt.o`, `qrt.o`, `cqrt.o`).

---

## 2. Primitive Types & Core Traits

1. **Primitive Type System (`core::types`):** `bool`, `char`, `str`, pointer-sized integers (`isize`, `usize`), fixed-width integers (`i8`..`i128`, `u8`..`u128`), and floating-point types (`f16`..`f128`, omitted on `circt`) are in scope everywhere through the `core::types` prelude, as are `Option`, `Result` and their cases, and the traits `Copy` and `Drop`.
2. **Operator, Comparison & Conversion Traits (`core::ops`, `core::cmp`, `core::convert`):** Standard traits such as `core::ops::Add`, `core::cmp::PartialEq`, `core::cmp::Ordering`, and `core::convert::From`.
3. **Optional & Error Types (`core::option`):** Declares `Option` and `Result` as generic variants backing `?T`, `<T ! E>`, `?`, and `!!`. On CIRCT (no references), traits that take references are not declared.

---

## 3. Built-in Primitive Methods (`core::prim`)

- **`core::trap()`** stops the program.
- **`str`:** `len`, `is_empty`, `ptr`, `as_bytes`, and `==` by content. A string literal's length does not count the NUL byte that ends its data for C functions.
- **`[T]` (slices, and through them arrays and `Vec<T>`):**
  - `len`, `is_empty`, `ptr`, `mut_ptr`; indexing by a number, `a..b` and `a..=b`; `==` where `T` has it; `for` over `&[T]` and `&uniq [T]`.
  - `iter`, `first`, `last` and `get(i)` (none if there is no such element), `contains`, `starts_with`, `ends_with`.
  - `swap`, `reverse`, `fill`, `copy_from`, `sort`, `sort_by(|a, b| a.x < b.x)` (equal elements keep their order), `is_sorted`, and `binary_search(x.&) -> <usize ! usize>`, whose error is where the value would go.
  - `core::slice::from_raw::<T>(ptr, len)` and `core::slice::from_raw_uniq::<T>(ptr, len)` (not available on GPU targets).
  - Not on GPU targets or CIRCT: `chars`, `text[a..b]` (it stops the program inside a character, see `is_boundary`), `starts_with`, `ends_with`, `contains`, `find`, `trim`, `trim_start`, `trim_end`, `strip_prefix`, `strip_suffix`, `split`, `split_once`, `lines` and `words`. Places and lengths count bytes.
  - `text.parse::<T>()` reads a whole number, float, `bool` or `char`, and gives none if the text is anything else. Other types take part with `core::text::Parse`.
- **`char`:** `is_digit`, `is_space`, `char::from_u32(n) -> ?char`; `c as u32` (or any integer) gives its number and `b as char` the character of a `u8`; a wider number may be none.
- **Integers:** the constants `MIN` and `MAX` (`u8::MAX`), `abs` (signed only), `min`, `max`, `clamp`, `pow`, `signum`, and `rem_euclid`, whose result is not negative. Not on GPU targets or CIRCT: `wrapping_add`, `wrapping_sub`, `wrapping_mul` (keep the low bits), `saturating_add`, `saturating_sub`, `saturating_mul` (stop at the limits of the type), `checked_add`, `checked_sub`, `checked_mul` (`?Self`, none on overflow), and `swap_bytes` from 16 bits up.
- **Floats (`f32`, `f64`):**
  - The constants `PI`, `TAU`, `E`, `INFINITY`, `NAN`, `MIN`, `MAX` and `EPSILON` (`f32::PI`).
  - `abs`, `signum`, `sqrt`, `min`, `max`, `clamp`, `floor`, `ceil`, `round`, `trunc`, `fract`, `rem_euclid`, `a.lerp(b, t)`, `is_nan`, `is_finite`, `to_radians`, `to_degrees`, `to_bits`, `from_bits`.
  - `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `y.atan2(x)`, `exp`, `exp2`, `log`, `log2`, `log10`, `pow`. On GPU targets these are for `f32`.
- **Raw Pointers (`^T`, `^mut T`):** Support `==`, `!=`, `<`, `<=`, `>`, `>=` via `PartialEq`/`PartialOrd` (not on GPU targets).
- **Safety & Literals:** `ptr`, `mut_ptr`, and `from_raw` require an `unsafe` block. On a literal (e.g. `(-5).abs()`, `3.min(x)`), the method of the literal's final inferred type is used.

---

### Non-zero values, registers and atomics

Not available on GPU targets or CIRCT.

- **`core::num::NonZero<T>`** holds an integer other than zero (`E008d` for other types): `new(value) -> ?NonZero<T>` and `get`. `?NonZero<T>` is as large as `T`.
- **`core::ptr::NonNull<T>`** holds a `^mut T` other than null: `new(ptr) -> ?NonNull<T>`, `from_ref` and `as_ptr`. `?NonNull<T>` is one pointer.
- **`core::ptr::Volatile<T>`** is a device register, with `read(&self) -> T` and `write(&self, val)`, for structs laid over registers. They need no `volatile` block:
  ```qw
  use core::ptr::Volatile;

  struct UartRegs { data: Volatile<u32>; status: Volatile<u32>; }
  ```
- **`core::sync::atomic::Atomic<T>`** is shared between threads through `&Atomic<T>`. `T` is an 8- to 64-bit integer, `bool` or a raw pointer (`E008d`).
  - `new`, `load`, `store`, `swap`, `fetch_add`, `fetch_sub` (integers), `fetch_and`, `fetch_or`, `fetch_xor` (integers and `bool`); all but `store` give the value they found.
  - `compare_exchange(expected, new, success, failure) -> <T ! T>` gives the value found, as an error if it was not `expected`.
  - Each takes an `Ordering` (`Relaxed`, `Acquire`, `Release`, `AcqRel`, `SeqCst`), which must be a constant (`E008b`) that suits the operation (`E008c`). `fence(order)` orders the accesses around it.

---

## 4. Type Size & Layout Queries (`core::size_of`, `core::align_of`)

> **Generic call syntax:** In expressions, type arguments that the values of a call do not give are written with the turbofish `::<...>`:
> `core::size_of::<i32>()`. Writing `core::size_of<i32>()` parses as the comparison
> `(core::size_of < i32) > ()` and is rejected with `E0033`. In type positions the plain form is
> used (`Box<i32>`).

### `core::size_of::<T>() -> usize`
Returns the byte size of type `T` according to the target architecture's data layout, including trailing padding, folded to a compile-time constant with zero runtime cost:
```qw
let int_size = core::size_of::<i32>();   // 4
```

### `core::align_of::<T>() -> usize`
Returns the byte alignment requirement of type `T`, folded to a compile-time constant with zero runtime cost:
```qw
let ptr_align = core::align_of::<^u8>(); // 8 on 64-bit platforms
```

Both functions accept any type, including user-defined structs and specialized generics (`core::size_of::<Box<i32>>()`).

---

## 5. Vectors, Matrices & GPU Functions (`core::gpu`)

- **Vectors & Matrices:** `vec2..4` and `mat2..4` (see [Type System](type-system.md) §5) provide arithmetic operators (a scalar beside a vector is splatted), `_assign` forms, `splat`, `dot`, `cross`, `length`, `normalize`, `distance`, `reflect`, matrix operations (`mul_vec`, `vec_mul`, `mul`, `transpose`), component-wise float helpers (`abs`, `sqrt`, `min`, `max`, `clamp`, and `floor`/`ceil`/`sin`/`cos` on GPU targets), and bitcast helpers (`to_bits`, `bits_to_float`).
- **Shader Stage Functions (GPU targets: SPIR-V & HLSL):** Built-ins `vertex_id`, `instance_id`, `frag_coord`, `front_facing`, `global_invocation_id`, `local_invocation_id`, `local_invocation_index`, `workgroup_id`, `num_workgroups`, `subgroup_size`, `subgroup_invocation_id`, `discard`, `barrier`, `storage_barrier`, and `subgroup_elect`; atomic methods on `u32`/`i32`; subgroup methods; and derivatives (`fwidth`, `dpdx`, `dpdy`) on `f32` and `vecN<f32>`. See [Type System](type-system.md) §5 for entry points.

---

## 6. Direct System Calls (`core::syscallN`)

Direct system call intrinsics (`syscall0` through `syscall6`, not available on the CIRCT target):

```qw
fun getpid() -> isize { core::syscall0(39) }              // x86-64 Linux
fun close(fd: usize) -> isize { core::syscall1(3, fd) }
```

`core::syscallN(nr, a1, .., aN)` issues the system call `nr` with `N` arguments, all of them `usize`, and gives what the kernel returns as an `isize` (on Linux a negative value is an error code). `sys` has the calls that programs usually need.

---

## 7. The Standard Library (`std`)

Add `std: "default"` to `deps` in `qw.conf`. The programs in `crates/qwc_cli/tests/std/` show all of it in use.

### Output (`std::io`, `std::fmt`)

```qw
use std::fmt::{fixed, format, hex};
use std::io::*;
use std::string::String;

let x = 3;
let y = 0.125;
println("hello");
println(("x = ", x, ", y = ", fixed(y, 2)));   // the parts, one after the other
let s: String = format(("0x", hex(255, 4)));   // 0x00ff
```

- **`print`, `println`, `eprint`, `eprintln`** take any `Display`: numbers, `char`, `bool`, `&str`, `&String`, `&[T]`, `&Vec<T>`, and tuples of 2 to 12 of these. They give whether all of it was written.
- **Floats** are shown with the fewest digits that read back as the same value (`0.1`, `3.0`, `1e17`); `fixed(x, places)` gives a fixed number after the point.
- **Your own types** implement `Display`, for `&self` or, if they are `Copy`, for `self`:
  ```qw
  use std::fmt::*;

  struct Point { x: i32; y: i32; }

  impl Point: Display(&self, &uniq dyn Out) {
    fun fmt(&self, out: &uniq dyn Out) -> bool { (self.x, ", ", self.y).fmt(out) }
  }
  ```
- **`Read`, `Write`** are streams of bytes: `Stdin`, `Stdout`, `Stderr`, `File`, `Vec<u8>`. `read_to_end` adds all that is left to a `Vec<u8>`, and `Stdin` has `read_line`. `BufWriter<W>` collects small writes and passes on the rest when it is dropped.

### Collections (`std::vec`, `std::string`, `std::map`)

- **`Vec<T>`:** `new`, `with_capacity`, `push`, `pop`, `insert`, `remove`, `swap_remove`, `replace`, `truncate`, `resize`, `clear`, `reserve`, `extend` (of `Copy` elements), all methods of a slice (`v.sort()`, `v.iter()`), `v[i]`, `v[a..b]`, `==`, and `for` over `v`, `v.&` and `v.&uniq`. `to_vec` of an iterator collects its items: `(0..9).map(|x| x * x).to_vec()`. It drops its elements. An index out of range stops the program, as does running out of memory.
- **`String`:** UTF-8 text with `from`, `push`, `push_str`, `as_str`, `as_bytes`, `into_bytes`, all methods of a `str` (`s.trim()`), and `==` with another `String` or a `&str`. `String::from_utf8(bytes)` and `from_utf8(&[u8])` give none if the bytes are not UTF-8.
- **`HashMap<K, V>`:** `insert` (gives the old value), `get`, `get_uniq`, `get_or_insert`, `contains`, `remove`, `len`, `is_empty`, `clear`, `iter`, `keys`, `values`, and `for (key, value) in map.&`. It is walked in the order of insertion, until `remove` puts the last entry in the free place. A key has `Hash` and `PartialEq`; a map of `String` is asked with a `&str`:
  ```qw
  use std::map::HashMap;
  use std::string::String;

  var count = HashMap::<String, u32>::new();
  for word in "to be or not to be".words() {
    count.get_or_insert(String::from(word), 0).^ += 1;
  }
  let twice = count.get("be")!!.^;   // 2
  ```

### Files, time and the rest of the system

```qw
use std::env;
use std::fs;
use std::io::*;
use std::rand::Rng;
use std::time::{Duration, Instant};

let start = Instant::now();
fs::write("notes.txt", "one\ntwo\n".as_bytes());
if let Some(text) = fs::read_text("notes.txt") {
  for line in text.lines() { println(line); }
}
var rng = Rng::from_seed(7);
let dice = rng.int(1..7);
println((env::args().len(), " ", dice, " ", start.elapsed().millis(), " ms"));
```

- **`std::fs`:** `read`, `read_text`, `write`, `remove`, `make_dir`, and `File` with `open` (to read), `create` (empty, to write) and `append`; it is closed when it is dropped.
- **`std::time`:** `Instant` to measure (`now`, `elapsed`, `since`), `Duration` (`from_millis`, `as_secs`, ..), `sleep`, and `unix`, the time since the start of 1970.
- **`std::rand`:** `Rng` for games and simulations, not for secrets: `new`, or `from_seed` for the same numbers each time; `next`, `below`, `int(1..7)`, `unit` (0 to 1), `float(a..b)`, `chance`, `pick` and `shuffle`.
- **`std::env`:** `args()` and `get(name) -> ?String`.

### Tests (`std::test`, `std::process`)

- **`assert(ok)`, `assert_eq(a, b)`, `assert_ne(a, b)`** end the program with the exit code 101 if they do not hold, and show the values, which need `PartialEq` and `Display`. `assert_text(a, b)` compares two `&str`, and `fail(why)` always ends it. `qw test` runs the functions with `![test]`.
- **`exit(code)`** ends the program without dropping what is in scope.

### Memory (`std::alloc`)

Both collections take memory from an `Allocator`, the second parameter of `Vec<T, A = Heap>`:

- **`Heap`** is shared by the whole program and its threads. Blocks of up to 32 KiB are used again, larger ones go back to the system.
- **`BumpAllocator`** hands out one block from start to end and frees it as a whole. Several collections share it through `Shared`, which borrows it: `Vec::<i32, Shared>::new_in(Shared { of: bump.& as &dyn Allocator })`.
- **`PageAllocator`** takes whole pages from the system.
