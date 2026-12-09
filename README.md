[![CI](https://github.com/Jixoid/Mochi/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Jixoid/Mochi/actions/workflows/ci.yml)
[![License](https://img.shields.io/github/license/Jixoid/Mochi)](LICENSE)
![Rust](https://img.shields.io/badge/rust-nightly-orange?logo=rust)

QW is a minimalist, modern systems programming language and modular compiler infrastructure written in Rust. It focuses on a clean, arena-allocated architecture with multi-target backends (LLVM for native machine code, SPIR-V for GPU shaders, and CIRCT/MLIR for hardware).

Other languages: [tr](README.tr.md) | [Documentation Index](doc/README.md)

---

## Key Features

- **Minimalist & Explicit Syntax:** Clean PEG-based grammar with prefix pointers (`^T`), safe references (`&T`), option (`?T`), and error (`!T`) types.
- **Unified Expression Model:** Tail-expression blocks, pattern matching (`match`), and expression-oriented control flow (`if/ef/else`, `loop/else`, `while/else`, `for/in/else`).
- **Polymorphism & Fat Pointers:** Value-layout structures with single data inheritance combined with zero-cost upcasting and dynamic interface dispatch via negative-offset Virtual Method Tables (VMT).
- **SIMD & Scalable Vectors:** First-class support for fixed SIMD vectors (`[T * N]`) and architecture-scalable vectors (`[T *]`).
- **High-Performance Multi-Pass Compiler:** Built on contiguous memory arenas, lightweight 32-bit node IDs, and global string interning.
- **Integrated Tooling & Multi-Backend:** Integrated CLI tool (`qw`) supporting native object compilation and `ld.lld` linking, SPIR-V and CIRCT codegen, fast checking (`check`), LSP (`lsp`), phase profiling (`--timings`, `--usages`), and native execution (`qw run`).

---

## Compiler Architecture

The compilation pipeline is divided into four distinct, decoupled passes:

```
Source (.qw) ──> Pass 1: Parse & Scope ──> Pass 2: HIR & Types ──> Pass 3: MIR & Layout ──> Pass 4: Backends (LLVM / SPIR-V / CIRCT)
```

1. **Pass 1 (Front-end):** Fast byte-level tokenization (`qwc_lexer`), Pratt parsing (`qwc_parse`), AST arena generation (`qwc_ast`), and lexical scope/import resolution (`qwc_resolve`).
2. **Pass 2 (Semantic Analysis):** High-level IR generation (`qwc_hir_gen`), type checking and signature validation, intrinsic type registration (`qwc_intrinsic`), export mapping, and QW Unit serialization (`.qwu`).
3. **Pass 3 (Mid-Level IR & Layout):** Control Flow Graph (CFG) construction (`qwc_mir`), memory layout calculation, VMT generation, and fat-pointer dynamic dispatch lowering.
4. **Pass 4 (Back-ends & Execution):** LLVM native object generation via Inkwell (`qwc_cgen_llvm`, `build/<variant>/out.o`) with `ld.lld` linking and native execution, plus SPIR-V (`qwc_cgen_spirv`) and CIRCT (`qwc_cgen_circt`) backends.

For detailed information, see [Compiler Architecture](doc/Architecture.md).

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

Full documentation is available in the [`/doc`](doc/README.md) directory:

- [**Documentation Index (`doc/README.md`)**](doc/README.md)
- [**Syntax & Grammar Reference (`doc/Syntax.md`)**](doc/Syntax.md) - Formal PEG specification, keywords, operators, and expressions.
- [**Compiler Architecture (`doc/Architecture.md`)**](doc/Architecture.md) - Pipeline phases, workspace crates map, and memory model.
- [**Type System Specification (`doc/TypeSystem.md`)**](doc/TypeSystem.md) - Primitives, structs, interfaces, traits, variants, pointers, and vectors.
- [**VMT & Fat Pointer ABI (`doc/VMT.md`)**](doc/VMT.md) - Virtual Method Tables, negative-offset headers, and dynamic dispatch.
- [**Name Mangling Specification (`doc/Mangling.md`)**](doc/Mangling.md) - Linker compatibility, runtime mangling, and EBNF ABI specification.
- [**CLI & Configuration (`doc/CLI_and_Config.md`)**](doc/CLI_and_Config.md) - `qw` command-line reference, diagnostic flags, and `qw.conf`.

---

## License

This project is licensed under the GNU General Public License version 3 only (GPLv3).

Copyright Kadir Aydın.

> **Note:** The `rtl`, `sys`, and `std` libraries for `qw` are licensed separately under the Mozilla Public License version 2.0 (MPL-2.0).

---

## QAOS

Built with ❤️ by the open source community.
