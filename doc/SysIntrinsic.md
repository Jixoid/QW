# QW Compiler Intrinsics & `core::*` Specification

This document defines the built-in compiler intrinsics, the `core` library type registration, and compile-time layout functions available under the `core::*` namespace in QW.

---

## 1. Overview of Intrinsics in QW

The `core` crate is a QW library in `core/`. The compiler builds it from source before every crate (see `CoreKrate` in `qwc_intrinsic`) and finds it through `QW_CORE`, `/usr/lib/qwc/core` or the source tree next to the compiler. Everything is declared in the source and bound with `![lang]`: the primitive types, the traits, `Ordering`, and the bodiless functions `size_of`, `align_of` and `syscall0..6`, whose calls the compiler emits inline. It provides:

1. **Primitive Type System (`core::types`):** Low-level hardware types (`i8`..`i128`, `u8`..`u128`, `b8`..`b128`, `f16`..`f128`, `bool`).
2. **Operator, Comparison & Conversion Traits (`core::ops`, `core::cmp`, `core::convert`):** Written in QW and bound with `![lang = "trait::…"]`; operators, indexing, comparisons and conversions resolve to them only through that binding (e.g. `core::ops::Add`, `core::cmp::PartialEq`, `core::cmp::Ordering`, `core::convert::From`). `core::option` declares `Option` and `Result` as generic variants bound to `type::Option` / `type::Result`, with their cases bound to `case::none`, `case::some`, `case::ok` and `case::err`; `?T`, `<T ! E>`, `?` and `!!` resolve through those bindings. On CIRCT (no references) the traits that take references are not declared; on SPIR-V their methods are instantiated for each address space they are called with (see `TypeSystem.md` §4). The primitive types implement them in `core::prim` through `![derive(Add, …)]`, which binds the methods to operations (`fn::int::add` …) that the compiler emits inline.
3. **Methods of the primitive types (`core::prim`):** `len`, `ptr` and `as_bytes` on `str`; `len`, `ptr` and `mut_ptr` on `[T]` (a generic impl); `&[T]::from_raw(ptr, len)` and `&mut [T]::from_raw(ptr, len)` (not on SPIR-V); `abs` (signed only), `min`, `max` and `clamp` on the integers; `abs`, `sqrt`, `min`, `max` and `clamp` on the floats. They are bodiless methods bound to operations (`fn::str::len`, `fn::int::min` …) that the compiler emits inline; `ptr`, `mut_ptr` and `from_raw` need an `unsafe` block. Raw pointers (`^T`, `^mut T`) are compared with `==`, `!=`, `<` … through `PartialEq`/`PartialOrd` in `core` (`fn::ptr::*`); not on SPIR-V. `floor`, `ceil`, `sin`, `cos`, `to_radians` and `to_degrees` on `f32`/`f64`, and `partial_cmp`/`cmp` on the primitives, have QW bodies. The compiler builds `core`'s functions with bodies into its own object (`<outdir>/core/out.o`), one section per function, and links it with `--gc-sections`, so unused ones cost nothing. SPIR-V has no such object: there `floor`/`ceil` (and `sin`/`cos` on `f32`) are bound to `fn::float::*` and become `GLSL.std.450` instructions, and `to_radians`/`to_degrees` are not declared. A string literal's length does not count the NUL that ends its data for C functions. On a literal (`(-5).abs()`, `3.min(x)`), the method of the literal's final type is used.
4. **Layout Queries (`core::size_of`, `core::align_of`):** Bodiless generic functions bound to `fn::size_of`/`fn::align_of`; each call becomes the type's size or alignment, folded to a constant during MIR lowering. They carry zero runtime cost.
5. **Vectors and matrices (`core::gpu`):** `type::vec2..4` / `type::mat2..4` types (see `TypeSystem.md` §5). Their operators and methods are bound to `fn::vec::*` (`add sub mul div rem neg`, the `_assign` forms, `splat dot cross length normalize distance reflect`), `fn::mat::*` (`mul_vec vec_mul mul transpose`) and the component-wise `fn::float::*` (`abs sqrt min max clamp`, and `floor ceil sin cos` on SPIR-V), plus `fn::float::to_bits` / `fn::int::bits_to_float`. A scalar beside a vector is splatted. On SPIR-V they become component-wise arithmetic on vectors, `OpDot`, `OpMatrixTimes*`, `OpTranspose`, `OpBitcast` and `GLSL.std.450` instructions; on LLVM vector instructions and intrinsics. An operation bound on a vector of the wrong element type is rejected with `E0062`.
6. **Shader stage functions (`core::gpu`, SPIR-V only):** bodiless functions bound to `fn::gpu::vertex_id`, `instance_id`, `frag_coord`, `front_facing`, `global_invocation_id`, `local_invocation_id`, `local_invocation_index`, `workgroup_id`, `num_workgroups`, `subgroup_size`, `subgroup_invocation_id`, `discard`, `barrier` and `storage_barrier`, plus `fn::subgroup::elect`. Each built-in becomes a load from the stage's `Input` variable for it. That variable is shared with an entry point parameter of the same built-in. `discard` becomes `OpDemoteToHelperInvocation`, the barriers `OpControlBarrier`. The atomic methods on `u32`/`i32` (`fn::atomic::*`) become `OpAtomic*` on the place's pointer, and the subgroup methods (`fn::subgroup::*`) `OpGroupNonUniform*`. The methods `fwidth`, `dpdx` and `dpdy` on `f32` and `vecN<f32>` are bound to `fn::gpu::*` and become `OpFwidth`, `OpDPdx` and `OpDPdy`. See `TypeSystem.md` §5 for entry points.
7. **Direct System Calls (`core::syscall0` .. `core::syscall6`):** Bodiless functions bound to `fn::syscall0..6`; each call becomes a system call instruction (not available on the CIRCT target).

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
