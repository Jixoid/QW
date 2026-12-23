# Core Library & Built-in APIs

This document covers the `core::*` namespace, built-in primitive methods, compile-time layout queries, GPU shader helpers, direct system calls, and the bundled libraries under `libs/` from a QW developer's perspective.

> For how the compiler builds `libs/core/` and binds `![lang]` items internally, see [`../internals/lang-items.md`](../internals/lang-items.md).

---

## 1. The `core` Library & Bundled Libraries (`libs/`)

Every QW crate automatically has access to the `core` library (`libs/core/`), which is compiled from QW source before your crate. Alongside `core`, the repository ships:

- **`libs/core`**: Primitive types, operator/comparison/conversion traits, `Option` / `Result`, primitive methods, layout queries, GPU vector/matrix/shader helpers, and direct syscalls.
- **`libs/sys`**: Low-level OS/platform bindings. It exports only a platform-neutral surface: the traits and flags in `sys::base` (`base::io::IO` with its `FD` type, `base::mem::Mem`) and `sys::IO` / `sys::Mem`, which implement them for the target (Linux and Android through system calls, Windows through `kernel32.dll`). The platform modules themselves are private.
- **`libs/std`**: Standard library (allocators, I/O, strings, math), built on top of `sys`.
- **`libs/rtl`**: Per-target runtime start objects (`crt.o`, `qrt.o`, `cqrt.o`).

---

## 2. Primitive Types & Core Traits

1. **Primitive Type System (`core::types`):** `bool`, `char`, `str`, pointer-sized integers (`isize`, `usize`), fixed-width integers (`i8`..`i128`, `u8`..`u128`), and floating-point types (`f16`..`f128`, omitted on `circt`) are in scope everywhere through the `core::types` prelude.
2. **Operator, Comparison & Conversion Traits (`core::ops`, `core::cmp`, `core::convert`):** Standard traits such as `core::ops::Add`, `core::cmp::PartialEq`, `core::cmp::Ordering`, and `core::convert::From`.
3. **Optional & Error Types (`core::option`):** Declares `Option` and `Result` as generic variants backing `?T`, `<T ! E>`, `?`, and `!!`. On CIRCT (no references), traits that take references are not declared.

---

## 3. Built-in Primitive Methods (`core::prim`)

- **`core::trap()`** stops the program.
- **`str`:** `len`, `ptr`, `as_bytes`, and `==` by content. A string literal's length does not count the NUL byte that ends its data for C functions.
- **`[T]` (slices):** `len`, `ptr`, and `mut_ptr` (generic impl), indexing by a `Range<usize>`, `==` where `T` has it, `IntoIterator` for `&[T]` and `&uniq [T]`, plus `core::slice::from_raw::<T>(ptr, len)` and `core::slice::from_raw_uniq::<T>(ptr, len)` (not available on GPU targets).
- **Integers:** `abs` (signed only), `min`, `max`, and `clamp`. Not on GPU targets or CIRCT: `wrapping_add`, `wrapping_sub`, `wrapping_mul` (keep the low bits), `saturating_add`, `saturating_sub`, `saturating_mul` (stop at the limits of the type), `checked_add`, `checked_sub`, `checked_mul` (`?Self`, none on overflow), and `swap_bytes` from 16 bits up.
- **Floats (`f32`, `f64`):** `abs`, `sqrt`, `min`, `max`, `clamp`, `floor`, `ceil`, `sin`, `cos`, `to_radians`, and `to_degrees` (`to_radians`/`to_degrees` are not declared on GPU targets).
- **Raw Pointers (`^T`, `^mut T`):** Support `==`, `!=`, `<`, `<=`, `>`, `>=` via `PartialEq`/`PartialOrd` (not on GPU targets).
- **Safety & Literals:** `ptr`, `mut_ptr`, and `from_raw` require an `unsafe` block. On a literal (e.g. `(-5).abs()`, `3.min(x)`), the method of the literal's final inferred type is used.

---

### Non-zero values, registers and atomics

Not available on GPU targets or CIRCT.

- **`core::num::NonZero<T>`** holds an integer other than zero (`E008d` for other types): `new(value) -> ?NonZero<T>` and `get`. `?NonZero<T>` is as large as `T`.
- **`core::ptr::NonNull<T>`** holds a `^mut T` other than null: `new(ptr) -> ?NonNull<T>`, `from_ref` and `as_ptr`. `?NonNull<T>` is one pointer.
- **`core::ptr::Volatile<T>`** is a device register, with `read(&self) -> T` and `write(&self, val)`, for structs laid over registers. They need no `volatile` block:
  ```qw
  struct UartRegs { data: Volatile<u32>; status: Volatile<u32>; }
  ```
- **`core::sync::atomic::Atomic<T>`** is shared between threads through `&Atomic<T>`. `T` is an 8- to 64-bit integer, `bool` or a raw pointer (`E008d`).
  - `new`, `load`, `store`, `swap`, `fetch_add`, `fetch_sub` (integers), `fetch_and`, `fetch_or`, `fetch_xor` (integers and `bool`); all but `store` give the value they found.
  - `compare_exchange(expected, new, success, failure) -> <T ! T>` gives the value found, as an error if it was not `expected`.
  - Each takes an `Ordering` (`Relaxed`, `Acquire`, `Release`, `AcqRel`, `SeqCst`), which must be a constant (`E008b`) that suits the operation (`E008c`). `fence(order)` orders the accesses around it.

---

## 4. Type Size & Layout Queries (`core::size_of`, `core::align_of`)

> **Generic call syntax:** In expressions, type arguments are written with the turbofish `::<...>`:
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
- **Shader Stage Functions (GPU targets: SPIR-V & HLSL):** Built-ins `vertex_id`, `instance_id`, `frag_coord`, `front_facing`, `global_invocation_id`, `local_invocation_id`, `local_invocation_index`, `workgroup_id`, `num_workgroups`, `subgroup_size`, `subgroup_invocation_id`, `discard`, `barrier`, `storage_barrier`, and `elect`; atomic methods on `u32`/`i32`; subgroup methods; and derivatives (`fwidth`, `dpdx`, `dpdy`) on `f32` and `vecN<f32>`. See [Type System](type-system.md) §5 for entry points.

---

## 6. Direct System Calls (`core::syscallN`)

Direct system call intrinsics (`syscall0` through `syscall6`, not available on the CIRCT target):

```qw
pub fun syscall0(nr: usize) -> isize;
pub fun syscall1(nr: usize, a1: usize) -> isize;
// ... up to
pub fun syscall6(nr: usize, a1: usize, a2: usize, a3: usize, a4: usize, a5: usize, a6: usize) -> isize;
```

Each function issues the system call `nr` with `N` word-sized arguments and returns the raw kernel result (negative values are error codes on Linux):
```qw
let pid = core::syscall0(SysCall::NR_getpid as usize);
core::syscall1(SysCall::NR_exit as usize, 42 as usize);
```
