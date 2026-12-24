# Lang Items & Core Intrinsic Bindings

This document describes how the QW compiler builds the `core` crate (`libs/core/`), binds language primitives and traits via `![lang = "..."]`, and lowers intrinsic operations across backends.

> For the user-facing `core::*` APIs, see [`../lang/core-and-libs.md`](../lang/core-and-libs.md).

---

## 1. `CoreKrate` Discovery & Compilation

The `core` crate is a QW library in `libs/core/`. The compiler builds it from source before every crate (see `CoreKrate` in `qwc_intrinsic`) and locates it via `qwc_deps::DefaultDep::find("core")`:
1. `QW_CORE` environment variable
2. `/usr/lib/qwc/core`
3. Executable-relative `libs/core` (both packaged `<pkg>/libs/core` and dev `<repo>/libs/core`)

Everything is declared in QW source and bound with `![lang]`: the primitive types, the traits, `Ordering`, `Option`/`Result`, and the bodiless functions `size_of`, `align_of`, and `syscall0..6`, whose calls the compiler emits inline.

---

## 2. `![lang = "..."]` Bindings by Subsystem

1. **Primitive Types (`core::types`):** `bool`, `char`, `str`, `isize`, `usize`, `i8`..`i128`, `u8`..`u128`, and `f16`..`f128` (floats omitted under `circt`) bound with `![lang = "type::…"]`.
2. **Operator, Comparison & Conversion Traits (`core::ops`, `core::cmp`, `core::convert`):** Written in QW and bound with `![lang = "trait::…"]`; operators, indexing, comparisons, and conversions resolve to them only through that binding (e.g. `core::ops::Add`, `core::cmp::PartialEq`, `core::cmp::Ordering`, `core::convert::From`).
   - `core::option` declares `Option` and `Result` as generic variants bound to `type::Option` / `type::Result`, with their cases bound to `case::none`, `case::some`, `case::ok`, and `case::err`; `?T`, `<T ! E>`, `?`, and `!!` resolve through those bindings.
   - On CIRCT (no references) the traits that take references are not declared; on GPU targets (`cfg(arch = "gpu")`: SPIR-V and HLSL) their methods are instantiated for each address space they are called with (see [`../lang/type-system.md`](../lang/type-system.md) §4).
   - The primitive types implement them in `core::prim` through `![derive(Add, …)]`, which binds the methods to operations (`fn::int::add` …) that the compiler emits inline.
3. **Methods of the Primitive Types (`core::prim`):** Bodiless methods bound to operations (`fn::str::len`, `fn::int::min`, `fn::ptr::*`, etc.) that the compiler emits inline.
   - `floor`, `ceil`, `sin`, `cos`, `to_radians`, and `to_degrees` on `f32`/`f64`, and `partial_cmp`/`cmp` on the primitives, have QW bodies.
   - A string literal's length does not count the NUL that ends its data for C functions. On a literal (`(-5).abs()`, `3.min(x)`), the method of the literal's final type is used.
4. **Layout Queries (`core::size_of`, `core::align_of`):** Bodiless generic functions bound to `fn::size_of` / `fn::align_of`; each call becomes the type's size or alignment, folded to a constant during LIR lowering.
5. **Vectors & Matrices (`core::gpu`):** `type::vec2..4` / `type::mat2..4` types (see [`../lang/type-system.md`](../lang/type-system.md) §5). Their operators and methods are bound to `fn::vec::*` (`add sub mul div rem neg`, the `_assign` forms, `splat dot cross length normalize distance reflect`), `fn::mat::*` (`mul_vec vec_mul mul transpose`), component-wise `fn::float::*` (`abs sqrt min max clamp`, and `floor ceil sin cos` on GPU targets), plus `fn::float::to_bits` / `fn::int::bits_to_float`. An operation bound on a vector of the wrong element type is rejected with `E0062`.
6. **Shader Stage Functions (`core::gpu`, GPU targets: SPIR-V & HLSL):** Bodiless functions bound to `fn::gpu::vertex_id`, `instance_id`, `frag_coord`, `front_facing`, `global_invocation_id`, `local_invocation_id`, `local_invocation_index`, `workgroup_id`, `num_workgroups`, `subgroup_size`, `subgroup_invocation_id`, `discard`, `barrier`, and `storage_barrier`, plus `fn::subgroup::elect`.
   - Each built-in becomes a stage input read shared with an entry point parameter of the same built-in (see [`../lang/type-system.md`](../lang/type-system.md) §5).
   - `fn::atomic::*` on `u32`/`i32`, `fn::subgroup::*`, and `fn::gpu::*` (`fwidth`, `dpdx`, `dpdy`) lower directly to target shader instructions/intrinsics.
   - On other targets `fn::atomic::*` are the methods of `type::Atomic`, whose last arguments are `type::AtomicOrdering` constants, and `fn::atomic::fence` is a function. `qwc_hir_gen/src/atomic.rs` checks them; the enum's values are the indices of `hir::AtomicOrdering::ALL`.
7. **Integers, Niches & Byte Order:** `fn::int::{wrapping,saturating,checked}_{add,sub,mul}` set the `IntArithmeticFlg` of the operation; `Checked` gives a `(T, bool)` pair that `LangOp` turns into an option. `fn::endian::{pack,unpack}` and their `_swapped` forms wrap and unwrap the structs of `core::endian`, which `libs/core/gen/endian.py` writes; `cfg(endian = "little" | "big")` picks the form. `type::NonZero` and `type::NonNull` give their struct the niche 0 (`qwc_lir_gen/src/niche.rs`).
   - Integer types that `core` does not declare (`u12`) are named in `qwc_hir_gen/src/type_p/int_p.rs` and take the bodiless operations of `i32` / `u32`.
8. **Direct System Calls (`core::syscall0` .. `core::syscall6`):** Bodiless functions bound to `fn::syscall0..6`; each call becomes a system call instruction (not available on the CIRCT target).

---

## 3. Backend Codegen & Linking Model

- **LLVM Targets (`qwc_cgen_llvm`):** The compiler builds `core`'s functions with bodies into its own object (`<outdir>/core/out.o`), one section per function, and links it with `--gc-sections`, so unused ones cost nothing. Vector/matrix ops lower to LLVM vector instructions and intrinsics.
- **SPIR-V Target (`qwc_cgen_spirv`):** Has no `out.o` object. `floor`/`ceil` (and `sin`/`cos` on `f32`) are bound to `fn::float::*` and become `GLSL.std.450` instructions (`from_raw` is not declared under `cfg(arch = "gpu")`). Functions of `core` with QW bodies are copied into the shader module that uses them. Vector/matrix ops become component-wise arithmetic, `OpDot`, `OpMatrixTimes*`, `OpTranspose`, `OpBitcast`, and `GLSL.std.450` instructions; `discard` becomes `OpDemoteToHelperInvocation`, barriers `OpControlBarrier`, atomics `OpAtomic*`, subgroups `OpGroupNonUniform*`, and derivatives `OpFwidth`/`OpDPdx`/`OpDPdy`.
- **HLSL Target (`qwc_cgen_hlsl`):** Emits HLSL Shader Model 6.6 source (`hlsl-unknown-directx`) without an `out.o` object. Shares the `cfg(arch = "gpu")` `core::gpu` declarations with SPIR-V and lowers vectors, matrices, textures, barriers, atomics, subgroup operations, derivatives, and buffer device addresses (`BufPtr`) to HLSL SM 6.6 constructs.
- **CIRCT Target (`qwc_cgen_circt`):** Has no references and no floats. Traits that take references, `core::iter`, `core::gpu`, `core::ptr`, `core::num`, `core::slice`, `core::sync`, `core::simd`, `core::endian`, `trap` and `syscall0..6` are not declared.
