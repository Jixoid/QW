[![CI](https://github.com/Jixoid/QW/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Jixoid/QW/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Jixoid/QW)](https://github.com/Jixoid/QW/releases/latest)
[![License](https://img.shields.io/github/license/Jixoid/QW)](LICENSE)
![Rust](https://img.shields.io/badge/rust-nightly-orange?logo=rust)

QW is a minimalist, modern systems programming language and modular compiler toolchain written in Rust. It uses a clean, arena-allocated multi-pass architecture with multi-target backends: LLVM for native machine code, SPIR-V (Vulkan) and HLSL SM 6.6 / DXIL (DirectX) for GPU shaders, and CIRCT/MLIR for hardware.

Other languages: [tr](README.tr.md)

Documentation: [index](docs/README.md)

---

## Key Features

- **Minimalist & Explicit Syntax:** Prefix pointers (`^T`, `^mut T`), safe references (`&T`, `&uniq T`), option (`?T`), result (`<T ! E>`), `if let` / `let .. else` / `else`, closures, properties (`prop`), arbitrary-width integers (`i1`–`i128`, `u1`–`u128`), and fixed-endian integer types.
- **Unified Expression Model:** Tail-expression blocks, pattern matching (`match`), and expression-oriented control flow (`if`/`else if`/`else`, `loop`/`else`, `while`/`else`, `for`/`in`/`else`).
- **Ownership, Borrowing & Linear Types:** Move semantics, borrow checking, deterministic `Drop` at scope exit, and `![linear]` types—without a garbage collector.
- **Traits, Generics & Dynamic Dispatch:** Monomorphized `generic<...>` blocks and generic methods with `reqs` bounds, default trait methods, `![derive(...)]`, and `&dyn Trait` dynamic dispatch via VMTs.
- **SIMD & GPU Shaders:** Fixed (`[T * N]`) and scalable (`[T *]`) vectors, GPU vector/matrix types (`core::gpu`), and shader entry points targeting SPIR-V (Vulkan) and HLSL SM 6.6 / DXIL (DirectX).
- **High-Performance Multi-Pass Compiler:** Contiguous memory arenas, lightweight 32-bit node IDs, global string interning, compile-time evaluation (`qwc_comptime`), and incremental `.qwu` unit compilation.
- **Integrated Toolchain & Libraries:** Full `qw` CLI (`init`, `build`, `run`, `check`, `test`, `clean`, `compile`, `explain`, `fmt`, `lsp`), companion `qw-compiler`, `qw-fmt`, and `qw-lsp` binaries, a VS Code extension (`lsp/`), and bundled `core`, `sys`, `std`, and `rtl` libraries.

---

## Quick Example

```qw
variant Shape {
  Circle(f32),
  Rectangle(f32, f32),
}

fun area(s: Shape) -> f32 {
  match s {
    Shape::Circle(r) => 3.14159 * r * r,
    Shape::Rectangle(w, h) => w * h,
  }
}

![entry]
pub fun main() -> i32 {
  let _ = area(Shape::Circle(2.0));
  ret 0;
}
```

---

## Compiler Architecture

The toolchain ships as four cooperating binaries: `qw` (`qwc_cli`, package manager and driver), `qw-compiler` (`qwc_compiler`), `qw-fmt` (`qwc_fmt`), and `qw-lsp` (`qwc_lsp`). Each crate passes through five compilation stages:

```
Source (.qw) ──> Pass 1: Parse & Scope ──> Pass 2: HIR & Types ──> Pass 3: MIR & Borrows ──> Pass 4: LIR & Layout ──> Pass 5: Backends (LLVM / SPIR-V / HLSL & DXIL / CIRCT)
```

1. **Pass 1 (Front-end):** Byte-level tokenization (`qwc_lexer`), Pratt parsing (`qwc_parse`), AST arena construction (`qwc_ast`), lexical scope/import resolution (`qwc_resolve`), and building `libs/core` via `qwc_intrinsic::CoreKrate`.
2. **Pass 2 (Semantic Analysis):** HIR lowering (`qwc_hir_gen` / `qwc_hir`), type checking and inference, monomorphization, compile-time evaluation (`qwc_comptime`), `ExportMap` generation, and incremental `.qwu` unit serialization (`qwc_unit`, `qwc_serial`).
3. **Pass 3 (Moves & Borrows):** Function bodies lowered to basic blocks over places (`qwc_mir_gen` / `qwc_mir`), move and borrow checking, and drop elaboration (`qwc_borrow`).
4. **Pass 4 (Low-Level IR & Layout):** SSA control-flow graph (`qwc_lir_gen` / `qwc_lir`), target layout and niche optimization (`qwc_target`), VMT generation, fat-pointer lowering, and the optimizer (`qwc_opt`).
5. **Pass 5 (Backends & Linking):** Native LLVM object generation via Inkwell (`qwc_cgen_llvm`) linked with `ld.lld` against `libs/rtl/<triple>/`, SPIR-V (`qwc_cgen_spirv`), HLSL SM 6.6 / DXIL via DXC (`qwc_cgen_hlsl`), and CIRCT/MLIR (`qwc_cgen_circt`).

For detailed information, see [Compiler Architecture](docs/internals/architecture.md).

---

## Quick Start

### Prerequisites

- **Rust nightly** (pinned in [`rust-toolchain.toml`](rust-toolchain.toml))
- **LLVM 22** (set `LLVM_SYS_221_PREFIX`, e.g. `/usr/lib/llvm-22`)
- **`ld.lld`** for linking native executables and shared libraries

Prebuilt packages are also available on [GitHub Releases](https://github.com/Jixoid/QW/releases/latest). Packaging definitions live in [`packaging/arch/qw-bin/`](packaging/arch/qw-bin/PKGBUILD) (Arch Linux) and [`packaging/windows/`](packaging/windows/qw.iss) (Windows).

### Build the Toolchain

```bash
cargo build --release -p qwc_cli -p qwc_compiler -p qwc_lsp -p qwc_fmt
```

`qw` invokes sibling `qw-compiler`, `qw-fmt`, and `qw-lsp` executables from the same directory. Adding `target/release` to your `PATH` lets you run `qw` directly.

### Create and Run a QW Project

```bash
# Initialize a new package
qw init --path my_project

# Build and run natively
qw run --path my_project

# Build native artifact (or pass --target for SPIR-V / HLSL / DXIL / CIRCT)
qw build --path my_project

# Fast type & borrow check without codegen
qw check --path my_project

# Run tests, format code, or inspect an error code
qw test --path my_project
qw fmt
qw explain E000c
```

Without modifying `PATH`, you can invoke the driver via `cargo run -p qwc_cli -- <command> --path my_project` (after building the sibling binaries).

---

## Libraries & Editor Support

- **`libs/core`:** Core language primitives, operator/comparison traits, `Option`, slices, iterators, and GPU helpers bound with `![lang]`.
- **`libs/sys`:** Low-level OS syscall and platform wrappers.
- **`libs/std`:** Standard library (`io`, `fmt`, `alloc`, `vec`, `string`, `map`, `fs`, `env`, `process`, `math`, `rand`, `time`, `test`).
- **`libs/rtl`:** Per-target runtime start objects linked into native binaries.
- **`lsp/`:** VS Code extension (`qw-vscode`) providing syntax highlighting and `qw-lsp` integration.

---

## Documentation

Full documentation is available in [`docs/`](docs/README.md):

### Language Documentation (`docs/lang/`)
- [**Language Docs Index (`docs/lang/README.md`)**](docs/lang/README.md) - Entry point for QW developers.
- [**Syntax & Grammar (`docs/lang/syntax.md`)**](docs/lang/syntax.md) - Formal PEG specification, keywords, operators, and expressions.
- [**Type System (`docs/lang/type-system.md`)**](docs/lang/type-system.md) - Primitives, structs, traits, generics, variants, pointers, and vectors.
- [**Core Library & Built-ins (`docs/lang/core-and-libs.md`)**](docs/lang/core-and-libs.md) - `core::*` APIs, primitive methods, `size_of`/`align_of`, GPU helpers, and `libs/`.
- [**CLI & Configuration (`docs/lang/cli-and-config.md`)**](docs/lang/cli-and-config.md) - `qw` commands, diagnostic flags, and `qw.conf`.

### Compiler Internals (`docs/internals/`)
- [**Internals Index (`docs/internals/README.md`)**](docs/internals/README.md) - Entry point for compiler and toolchain contributors.
- [**Compiler Architecture (`docs/internals/architecture.md`)**](docs/internals/architecture.md) - Pipeline phases, workspace crates map, and memory model.
- [**Lang Items & Intrinsics (`docs/internals/lang-items.md`)**](docs/internals/lang-items.md) - `CoreKrate`, `![lang]` bindings, and backend lowering.
- [**VMT & Fat Pointer ABI (`docs/internals/abi-vmt.md`)**](docs/internals/abi-vmt.md) - Method tables and dynamic dispatch.
- [**Name Mangling (`docs/internals/mangling.md`)**](docs/internals/mangling.md) - Symbol names of functions, methods, and instances.

---

## License

The compiler and toolchain are licensed under the GNU General Public License version 3 only ([GPLv3](LICENSE)).

Copyright Kadir Aydın.

> **Note:** The bundled `core`, `rtl`, `sys`, and `std` libraries under `libs/` are licensed separately under the Mozilla Public License version 2.0 ([MPL-2.0](LICENSE-MPL-2.0)).

---

## QAOS

Built with ❤️ by the open source community.
