# QW Compiler Architecture

This document describes the high-level architecture, pipeline phases, crate organization, and internal subsystems of the reference QW compiler.

---

## 1. Overview & Architectural Philosophy

The QW compiler is designed around four foundational principles:

1. **Strictly Decoupled Phases:** Each compilation stage (AST, HIR, MIR, target codegen) has a distinct Intermediate Representation (IR) and isolated lowering pass.
2. **Compact Arena-Allocated Graph:** AST, HIR, and MIR nodes are stored in contiguous arena memory buffers, indexed by strongly typed, lightweight 32-bit IDs (`ItemId`, `TypeId`, `ExprId`, `SymbId`).
3. **Interned String Representation:** All identifiers and textual symbols are mapped to 32-bit `Sid` values in `StrInterner` for fast hashing and comparison.
4. **Multi-Backend Code Generation:** Targets native machine code via LLVM (`qwc_cgen_llvm`), GPU shaders via SPIR-V (`qwc_cgen_spirv`) and HLSL SM 6.6 (`qwc_cgen_hlsl`), and hardware synthesis via CIRCT/MLIR (`qwc_cgen_circt`), all implementing `qwc_cgen::ICGen`.

```
                      +-----------------------------+
                      |       Source (*.qw)         |
                      +-----------------------------+
                                     |
                                     v
                       [ Phase 1: Lexer & Parser ]
                        (qwc_lexer, qwc_parse)
                                     |
                                     v
                         [ AST (qwc_ast) + Scopes ]
                        (qwc_resolve::ScopeMap)
                                     |
                                     v
                       [ Phase 2: HIR Generation ]
                        (qwc_hir_gen, qwc_hir)
                                     |
                          +----------+---------------+
                          |          |               |
                          v          |               v
                  [ ExportMap ]      |     [ QW Unit Serializer ]
               (Symbol Resolution)   |      (.qwu / qwc_unit + qwc_serial)
                          |          |
                          v          v
                       [ Phase 3: MIR Generation ]
                        (qwc_mir_gen, qwc_mir)
                     (CFG, Layout, VMT Generation)
                                     |
                                     v
                      [ Phase 4: Code Generation ]
                 (LLVM / SPIR-V / HLSL SM 6.6 / CIRCT)
                                     |
             +---------------+-------+-------+---------------+
             |               |               |               |
             v               v               v               v
      [ Native Object ]  [ SPIR-V ]      [ HLSL ]      [ CIRCT MLIR ]
     (out.o + ld.lld)   (out.spv)       (out.hlsl)      (out.mlir)
```

---

## 2. Multi-Pass Compilation Pipeline

`qwc_cli` (`qw`) is the package manager and driver: it reads `qw.conf` (`qwc_config`), resolves dependencies (`qwc_deps`), and invokes the sibling `qw-compiler` (`qwc_compiler`), `qw-fmt` (`qwc_fmt`) and `qw-lsp` (`qwc_lsp`) binaries. Inside `qwc_compiler::compile`, each crate goes through four successive passes:

### Pass 1: Lexing, Parsing & Scope Resolution

- **Lexer (`qwc_lexer`):** Reads source files via `qwc_arena::Files` / `qwc_vfs`. Emits strongly-typed tokens (`Word`) consisting of `(offset, length, file_id, WK)` without heap allocations.
- **Parser (`qwc_parse`):** Uses recursive descent and Pratt parsing for expressions with operator precedence. Builds the `ast::Krate` tree inside the AST arena.
- **Module Loader:** Recursively resolves `mod <name>;` declarations into matching `<name>.qw` or `<name>/mod.qw` files on disk.
- **Core Library:** Before the crate itself, the compiler builds the `core` library from `libs/core/src/lib.qw` (`qwc_intrinsic::CoreKrate`). The primitive types, the operator, comparison and conversion traits and `Ordering` are declared there with `![lang]`, as are `size_of`, `align_of` and the syscalls. Items bound to `trait::` keys are lowered first, since the impls are collected before anything else. When the crate is linked (LLVM targets), `core`'s functions with bodies are lowered to their own object, `<outdir>/core/out.o`, and linked with `--gc-sections`.
- **Scope Collector (`qwc_resolve`):** Traverses the AST to establish lexical scopes, registers declared symbols, resolves imports (`use crate::...`, `use super::...`), and produces a `ScopeMap` and list of `impl` blocks.

### Pass 2: High-Level Intermediate Representation (HIR) & Type Checking

- **HIR Lowering (`qwc_hir_gen`):** Converts the AST into the typed `hir::Krate`, including monomorphization (`specialize.rs`) and compile-time constant evaluation (`qwc_comptime`).
- **Type Checking:** Validates function signatures, enforces type compatibility on expressions (including union-find + zonking for literal inference), resolves method calls, and checks trait compliance for `impl` blocks.
- **Type Casting (`as`):** Validates scalar conversions and interface upcasting.
- **Trait queries (`bounds.rs`):** `Bounds::implements` answers whether a type implements a trait, from the impls of the crate, its `derive`s and its dependencies, generic ones included, and from the `reqs` of a type parameter. Super-trait checks, `&dyn` casts, `reqs` and `Copy` all ask it. In a generic body a method of a requirement is an `ExprKind::TraitMethod`; specialization replaces it with the method of the impl. Later stages look impls up by exact type, so `Bounds::materialize` pushes an `Impl` item for each generic instance that has a `Drop` or `Copy` impl or is cast to `&dyn`.
- **Default methods (`item_p/default_p.rs`):** the default bodies of a trait are functions of a hidden generic over `Self: Trait` and the parameters of the trait's block, `ItemTrait::defaults`. An impl that leaves one out gets an instance as its own method, in any crate. Instances of a function whose body is not lowered yet wait in `CacheMap::open_fn_insts` until it is.
- **Method tables:** `hir::DynMethod::all` gives the methods of `dyn Trait` in the order of their slots: the trait's own, then those of each trait it requires. Type checking and `qwc_lir_gen` both use it. A table is made only for a type and trait that a cast needs.
- **Export Resolution (`qwc_resolve::ExportMap`):** Determines the visibility of all top-level items (Internal, Export, Import).
- **Unit Serialization (`qwc_unit`):** Encodes the compiled HIR crate and its `ExportMap` into a binary unit file (`build/<variant>/out.qwu`) using `qwc_serial` / `qwc_serial_macro`. The header has the name of the crate and the name and hash of each unit it was compiled against, so units load in the right order whatever numbers the crates had, and one built against another version of a dependency is refused.
- **Uses of names (`ScopeMap::keep_uses`):** for the language server, resolving a name also records its span and what it refers to. The compiler does not turn this on.

### Pass 3: Low-Level Intermediate Representation (LIR) & Layout

- **LIR Lowering (`qwc_lir_gen`):** Translates high-level language constructs into a linear, control-flow graph (CFG) representation with explicit basic blocks (`lir::Block`) and instructions (`lir::Inst`).
- **Control Flow Linearization:** Transforms `if/else`, `match`, `while`, `for`, and `loop` into basic block jumps and conditional branch terminators.
- **Memory & Type Layouting:** Computes the byte size, alignment, and niche optimizations (`niche.rs`) of all structures using target layout configurations (`qwc_target`, `lir::LayoutInfo`).
- **VMT Construction:** Generates Virtual Method Tables for types that implement interfaces, allocating negative metadata slots and positive method pointer tables.
- **Fat Pointer Generation:** Lowers dynamic interface casts (`struct as Iface`) into `{ data_ptr, vmt_ptr }` fat pointer tuples.

### Pass 4: Code Generation & Linking

- **LLVM Backend (`qwc_cgen_llvm`):** Lowers LIR into LLVM IR via `inkwell`, writes native object files (`build/<variant>/out.o`, and optionally textual `out.ll` with `--dump target`), and links them with `ld.lld` against the per-target runtime start objects in `libs/rtl/<triple>/`. `qw run` compiles, links, and executes the resulting native binary.
- **SPIR-V Backend (`qwc_cgen_spirv`):** Emits SPIR-V shader modules (`out.spv`) for Vulkan targets (`spirv*-unknown-vulkan`).
- **HLSL Backend (`qwc_cgen_hlsl`):** Emits HLSL Shader Model 6.6 source (`out.hlsl`) for DirectX targets (`hlsl-unknown-directx`).
- **CIRCT Backend (`qwc_cgen_circt`):** Emits MLIR/CIRCT output (`out.mlir`) for hardware targets (`circt-unknown-mlir`).

---

## 3. Workspace Crates Map

The repository is organized as a Cargo workspace with the root `qw` re-export crate (`src/lib.rs`) and 31 crates under `crates/`:

| Crate | Directory | Purpose |
| :--- | :--- | :--- |
| **`qw`** (Root) | `src/` | Re-exports the compiler and tooling crates as a single library crate. |
| **`qwc_arena`** | `crates/qwc_arena` | Arena allocation infrastructure, file management (`File`, `Files`), and contiguous ID-indexed storage. |
| **`qwc_ast`** | `crates/qwc_ast` | Abstract Syntax Tree node definitions (`Item`, `Type`, `Expr`, `Patt`, `Field`, `Visibility`, `Attribute`). |
| **`qwc_cgen`** | `crates/qwc_cgen` | Abstract backend interface trait (`ICGen`). |
| **`qwc_cgen_circt`** | `crates/qwc_cgen_circt` | CIRCT/MLIR hardware code generation backend. |
| **`qwc_cgen_hlsl`** | `crates/qwc_cgen_hlsl` | HLSL Shader Model 6.6 (DirectX) code generation backend. |
| **`qwc_cgen_llvm`** | `crates/qwc_cgen_llvm` | Native LLVM code generation backend using Inkwell. |
| **`qwc_cgen_spirv`** | `crates/qwc_cgen_spirv` | SPIR-V GPU shader code generation backend. |
| **`qwc_cli`** | `crates/qwc_cli` | `qw` CLI driver and package manager (`init`, `build`, `run`, `test`, `check`, `clean`, `compile`, `explain`, `fmt`, `lsp`). |
| **`qwc_compiler`** | `crates/qwc_compiler` | Standalone `qw-compiler` driver orchestrating the pipeline and `ld.lld` linking. |
| **`qwc_comptime`** | `crates/qwc_comptime` | Constant evaluator for compile-time expressions. |
| **`qwc_config`** | `crates/qwc_config` | Parser and schema for `qw.conf` package manifests. |
| **`qwc_deps`** | `crates/qwc_deps` | Dependency resolver (`default`, `path`, `wspace`, `git`) and `DefaultDep` (`core`, `sys`, `std`) lookup. |
| **`qwc_diagnostic`** | `crates/qwc_diagnostic` | Compiler diagnostics, span tracking, error codes (`CodedMsg`), and formatted snippet rendering. |
| **`qwc_ds`** | `crates/qwc_ds` | Data structure loader and parser for `qw.conf` and structured metadata. |
| **`qwc_dump`** | `crates/qwc_dump` | Pretty printers and textual dumpers for AST, Scope, HIR, and LIR representations. |
| **`qwc_explain`** | `crates/qwc_explain` | Diagnostic error code explanation database backing `qw explain`. |
| **`qwc_hir`** | `crates/qwc_hir` | High-level Intermediate Representation structures and types. |
| **`qwc_hir_gen`** | `crates/qwc_hir_gen` | AST-to-HIR lowering, semantic analysis, type inference, and generic specialization. |
| **`qwc_intrinsic`** | `crates/qwc_intrinsic` | `CoreKrate` builder and `![lang]` intrinsic item registrations. |
| **`qwc_lexer`** | `crates/qwc_lexer` | High-throughput lexical analyzer producing `Word` tokens and `WK` word kinds. |
| **`qwc_fmt`** | `crates/qwc_fmt` | `qw-fmt` formatter. The words and comments come from the lexer (`source.rs`); the AST only says what they are (`guide.rs`), and `layout.rs` decides the spaces and possible line breaks, which `print.rs` fits to the width. New syntax needs an arm in `guide.rs` if a sign, brace or break depends on it. |
| **`qwc_lsp`** | `crates/qwc_lsp` | `qw-lsp` Language Server Protocol implementation. |
| **`qwc_mangling`** | `crates/qwc_mangling` | ABI name mangling engine for symbols, method implementations, and VMTs. |
| **`qwc_lir`** | `crates/qwc_lir` | Low-level Intermediate Representation (CFG, basic blocks, SSA instructions, layouts). |
| **`qwc_lir_gen`** | `crates/qwc_lir_gen` | HIR-to-LIR lowering pass, VMT/niche layout, and control-flow graph builder. |
| **`qwc_parse`** | `crates/qwc_parse` | Recursive descent and Pratt parser constructing AST nodes from tokens. |
| **`qwc_resolve`** | `crates/qwc_resolve` | Lexical scope resolution, module import binding, and symbol export mapping. |
| **`qwc_self_test`** | `crates/qwc_self_test` | Workspace CI gate runner (`cargo self-test`). |
| **`qwc_serial`** | `crates/qwc_serial` | Binary serialization primitives for `.qwu` unit files. |
| **`qwc_serial_macro`** | `crates/qwc_serial_macro` | Derive macros for `qwc_serial`. |
| **`qwc_string_interner`**| `crates/qwc_string_interner`| Global string interner mapping string slices to compact `Sid` keys. |
| **`qwc_target`** | `crates/qwc_target` | Target triples, architecture/dialect flags, and data layout definitions. |
| **`qwc_unit`** | `crates/qwc_unit` | Binary serialization for compiled package units (`.qwu`). |
| **`qwc_vfs`** | `crates/qwc_vfs` | Virtual filesystem overlay used by the compiler and LSP. |

---

## 4. Memory Management & Node Arenas

To maximize cache locality and eliminate pointer-chasing overhead:

- Nodes of each IR type (`ast::Item`, `hir::Expr`, `lir::Block`, etc.) are held in separate continuous vectors inside their respective `Krate` structures.
- References between nodes use strongly typed identifiers rather than heap pointers:
  ```rust
  pub struct ItemId(NonZeroU32);
  pub struct TypeId(NonZeroU32);
  pub struct ExprId(NonZeroU32);
  ```
- Contiguous sequences of nodes (such as function argument lists or block statements) are stored as contiguous slice ranges (`ItemRng`, `TypeRng`, `ExprRng`).
- Source spans are represented as compact `(offset: u32, len: NonZeroU16, fid: u16)` structures, allowing any node to track its precise origin in source code with minimal memory overhead.

---

## 5. Diagnostic Architecture

The compiler features a modern diagnostic engine in `qwc_diagnostic`:

- **Structured Diagnostic Codes:** Errors and warnings are cataloged as reusable `CodedMsg` constants with documentation (`qwc_explain`).
- **Source Underlining:** Emits compiler messages with terminal color highlighting, multi-line span indicators (`^~~~`), and context notes.
- **Suggestions with Levenshtein Distance:** When an unresolved identifier is encountered in `qwc_resolve`, the diagnostic engine uses Damerau-Levenshtein distance against active scope symbols to provide "Did you mean?" suggestions.
- **Crash Protection (`ICE`):** Internal Compiler Error handling catches panics and formats actionable bug report templates for compiler developers.
