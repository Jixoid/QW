# QW Compiler Intrinsics & `core::*` Specification

This document defines the built-in compiler intrinsics, the `core` library type registration, and compile-time layout functions available under the `core::*` namespace in QW.

---

## 1. Overview of Intrinsics in QW

The `core` crate is not written in QW source; `qwc_intrinsic` generates it during Phase 1. It provides:

1. **Primitive Type System (`core::types`):** Low-level hardware types (`i8`..`i128`, `u8`..`u128`, `b8`..`b128`, `f16`..`f128`, `bool`).
2. **Operator & Conversion Traits (`core::ops`, `core::convert`):** The traits that operators, indexing and conversions resolve to (e.g. `core::ops::PartialEq`, `core::convert::From`, `core::convert::TryFrom`).
3. **Layout Queries (`core::size_of`, `core::align_of`):** Generic functions folded to constants during MIR lowering. They carry zero runtime cost.
4. **Direct System Calls (`core::syscall0` .. `core::syscall6`):** Raw syscall entry points (not available on the CIRCT target).

> **Generic call syntax:** In expressions, type arguments are written with the turbofish `::<...>`:
> `core::size_of::<i32>()`. Writing `core::size_of<i32>()` parses as the comparison
> `(core::size_of < i32) > ()` and is rejected with `E0033`. In type positions the plain form is
> used (`Box<i32>`).

---

## 2. Type Size & Layout Queries

### `core::size_of::<T>() -> usize`
Returns the byte size of type `T` according to the target architecture's data layout, including trailing padding:
```qw
let int_size = core::size_of::<i32>();   // 4
```

### `core::align_of::<T>() -> usize`
Returns the byte alignment requirement of type `T`:
```qw
let ptr_align = core::align_of::<^u8>(); // 8 on 64-bit platforms
```

Both functions accept any type, including user-defined structs and specialized generics (`core::size_of::<Box<i32>>()`).

---

## 3. Direct System Calls (`core::syscallN`)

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
