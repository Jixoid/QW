[![CI](https://github.com/Jixoid/QW/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Jixoid/QW/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Jixoid/QW)](https://github.com/Jixoid/QW/releases/latest)
[![License](https://img.shields.io/github/license/Jixoid/QW)](LICENSE)
![Rust](https://img.shields.io/badge/rust-nightly-orange?logo=rust)

QW is a minimalist, modern systems programming language and modular compiler infrastructure written in Rust. It focuses on a clean, arena-allocated architecture with multi-target backends (LLVM for native machine code, SPIR-V and HLSL SM 6.6 for GPU shaders, and CIRCT/MLIR for hardware).

Other languages: [tr](README.tr.md)

Documentation: [index](docs/README.md)

---

## Key Features

- **Minimalist & Explicit Syntax:** Clean PEG-based grammar with prefix pointers (`^T`), safe references (`&T`), option (`?T`), and result (`<T ! E>`) types.
- **Unified Expression Model:** Tail-expression blocks, pattern matching (`match`), and expression-oriented control flow (`if/else`, `loop/else`, `while/else`, `for/in/else`).
- **Ownership & Borrowing:** Moves, drops at the end of a scope, and references checked by the borrow checker, without a garbage collector.
- **Traits & Generics:** Generic code is specialized for each type; `&dyn Trait` dispatches through a method table where the type is only known at run time.
- **SIMD & Scalable Vectors:** First-class support for fixed SIMD vectors (`[T * N]`) and architecture-scalable vectors (`[T *]`).
- **High-Performance Multi-Pass Compiler:** Built on contiguous memory arenas, lightweight 32-bit node IDs, and global string interning.
- **Integrated Tooling & Multi-Backend:** Integrated CLI tool (`qw`) supporting native object compilation and `ld.lld` linking, SPIR-V, HLSL SM 6.6, and CIRCT codegen, fast checking (`check`), tests (`test`), formatting (`fmt`), LSP (`lsp`), phase profiling (`--timings`, `--usages`), and native execution (`qw run`).

---

## Compiler Architecture

The compilation pipeline is divided into five passes:

```
Source (.qw) ──> Pass 1: Parse & Scope ──> Pass 2: HIR & Types ──> Pass 3: MIR & Borrows ──> Pass 4: LIR & Layout ──> Pass 5: Backends (LLVM / SPIR-V / HLSL / CIRCT)
```

1. **Pass 1 (Front-end):** Fast byte-level tokenization (`qwc_lexer`), Pratt parsing (`qwc_parse`), AST arena generation (`qwc_ast`), and lexical scope/import resolution (`qwc_resolve`).
2. **Pass 2 (Semantic Analysis):** High-level IR generation (`qwc_hir_gen`), type checking and signature validation, intrinsic type registration (`qwc_intrinsic`), export mapping, and QW Unit serialization (`.qwu`).
3. **Pass 3 (Moves & Borrows):** Function bodies as basic blocks over places (`qwc_mir`), move and borrow checking, and drops (`qwc_borrow`).
4. **Pass 4 (Low-Level IR & Layout):** SSA control flow graph (`qwc_lir`), memory layout calculation, VMT generation, and fat-pointer dynamic dispatch lowering.
5. **Pass 5 (Back-ends & Execution):** LLVM native object generation via Inkwell (`qwc_cgen_llvm`, `build/<variant>/out.o`) with `ld.lld` linking and native execution, plus SPIR-V (`qwc_cgen_spirv`), HLSL SM 6.6 (`qwc_cgen_hlsl`), and CIRCT (`qwc_cgen_circt`) backends.

For detailed information, see [Compiler Architecture](docs/internals/architecture.md).

---

## Quick Start

### Build the Compiler

```bash
cargo build --release
```

### Create and Run a QW Project

```bash
# Initialize a new project
cargo run -- init --path my_project
cd my_project

# Build and run natively
cargo run -- run

# Build native artifact
cargo run -- build
```

---

## Documentation

Full documentation is available in the [`/docs`](docs/README.md) directory ([Documentation Index](docs/README.md)):

### Language Documentation (`docs/lang/`)
- [**Language Docs Index (`docs/lang/README.md`)**](docs/lang/README.md) - Entry point for QW developers.
- [**Syntax & Grammar Reference (`docs/lang/syntax.md`)**](docs/lang/syntax.md) - Formal PEG specification, keywords, operators, and expressions.
- [**Type System Specification (`docs/lang/type-system.md`)**](docs/lang/type-system.md) - Primitives, structs, traits, generics, variants, pointers, and vectors.
- [**Core Library & Built-ins (`docs/lang/core-and-libs.md`)**](docs/lang/core-and-libs.md) - `core::*` APIs, primitive methods, `size_of`/`align_of`, GPU helpers, and `libs/`.
- [**CLI & Configuration (`docs/lang/cli-and-config.md`)**](docs/lang/cli-and-config.md) - `qw` command-line reference, diagnostic flags, and `qw.conf`.

### Compiler Internals (`docs/internals/`)
- [**Internals Index (`docs/internals/README.md`)**](docs/internals/README.md) - Entry point for compiler and toolchain contributors.
- [**Compiler Architecture (`docs/internals/architecture.md`)**](docs/internals/architecture.md) - Pipeline phases, workspace crates map, and memory model.
- [**Lang Items & Intrinsics (`docs/internals/lang-items.md`)**](docs/internals/lang-items.md) - `CoreKrate`, `![lang]` bindings, and backend lowering.
- [**VMT & Fat Pointer ABI (`docs/internals/abi-vmt.md`)**](docs/internals/abi-vmt.md) - Method tables and dynamic dispatch.
- [**Name Mangling Specification (`docs/internals/mangling.md`)**](docs/internals/mangling.md) - The symbol names of functions, methods, and instances.

---

## License

This project is licensed under the GNU General Public License version 3 only (GPLv3).

Copyright Kadir Aydın.

> **Note:** The `rtl`, `sys`, and `std` libraries for `qw` are licensed separately under the Mozilla Public License version 2.0 (MPL-2.0).

---

## QAOS

Built with ❤️ by the open source community.
