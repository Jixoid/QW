# QW Compiler Architecture

This document describes the high-level architecture, pipeline phases, crate organization, and internal subsystems of the reference QW compiler.

---

## 1. Overview & Architectural Philosophy

The QW compiler follows four principles:

1. **Strictly Decoupled Phases:** Each compilation stage (AST, HIR, MIR, LIR, target codegen) has a distinct Intermediate Representation (IR) and isolated lowering pass.
2. **Compact Arena-Allocated Graph:** AST, HIR, and LIR nodes are stored in contiguous arena memory buffers, indexed by strongly typed, lightweight 32-bit IDs (`ItemId`, `TypeId`, `ExprId`, `SymbId`).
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
                       [ Phase 3: MIR & Borrows ]
                  (qwc_mir_gen, qwc_mir, qwc_borrow)
                      (Moves, Borrows, Drops)
                                     |
                                     v
                       [ Phase 4: LIR Generation ]
                        (qwc_lir_gen, qwc_lir)
                   (SSA CFG, Layout, Method Tables)
                                     |
                                     v
                      [ Phase 5: Code Generation ]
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

`qwc_cli` (`qw`) is the package manager and driver: it reads `qw.conf` (`qwc_config`), resolves dependencies (`qwc_deps`), and invokes the sibling `qw-compiler` (`qwc_compiler`), `qw-fmt` (`qwc_fmt`) and `qw-lsp` (`qwc_lsp`) binaries. Inside `qwc_compiler::compile`, each crate goes through five passes:

### Pass 1: Lexing, Parsing & Scope Resolution

- **Lexer (`qwc_lexer`):** Reads source files via `qwc_arena::Files` / `qwc_vfs`. Emits strongly-typed tokens (`Word`) consisting of `(offset, length, file_id, WK)` without heap allocations.
- **Parser (`qwc_parse`):** Uses recursive descent and Pratt parsing for expressions with operator precedence. Builds the `ast::Krate` tree inside the AST arena.
- **Module Loader:** Recursively resolves `mod <name>;` declarations into matching `<name>.qw` or `<name>/mod.qw` files on disk.
- **Core Library:** Before the crate itself, the compiler builds the `core` library from `libs/core/src/lib.qw` (`qwc_intrinsic::CoreKrate`). The primitive types, the operator, comparison and conversion traits and `Ordering` are declared there with `![lang]`, as are `size_of`, `align_of` and the syscalls. Items bound to `trait::` keys are lowered first, since the impls are collected before anything else. When the crate is linked (LLVM targets), `core`'s functions with bodies are lowered to their own object, `<outdir>/core/out.o`, and linked with `--gc-sections`.
- **Tests (`qwc_compiler/src/harness.rs`):** for `qw test`, `Harness` adds an entry function to the AST that calls the `![test]` function whose number is in `QW_TEST`. In other builds these functions are left out like those of a `![cfg]` that does not hold.
- **Scope Collector (`qwc_resolve`):** Traverses the AST to establish lexical scopes, registers declared symbols, resolves imports (`use crate::...`, `use super::...`), and produces a `ScopeMap` and list of `impl` blocks.

### Pass 2: High-Level Intermediate Representation (HIR) & Type Checking

- **HIR Lowering (`qwc_hir_gen`):** Converts the AST into the typed `hir::Krate`, including monomorphization (`specialize.rs`) and compile-time constant evaluation (`qwc_comptime`).
- **Type Checking:** Validates function signatures, enforces type compatibility on expressions (including union-find + zonking for literal inference), resolves method calls, and checks trait compliance for `impl` blocks.
- **Type Casting (`as`):** Checks conversions between numbers, of pointers, and to `&dyn Trait`.
- **Trait queries (`bounds.rs`):** `Bounds::implements` answers whether a type implements a trait, from the impls of the crate, its `derive`s and its dependencies, generic ones included, and from the `reqs` of a type parameter. Super-trait checks, `&dyn` casts, `reqs` and `Copy` all ask it. In a generic body a method of a requirement is an `ExprKind::TraitMethod`; specialization replaces it with the method of the impl. Later stages look impls up by exact type, so `Bounds::materialize` pushes an `Impl` item for each generic instance that has a `Drop` or `Copy` impl or is cast to `&dyn`.
- **Default methods (`item_p/default_p.rs`):** the default bodies of a trait are functions of a hidden generic over `Self: Trait` and the parameters of the trait's block, `ItemTrait::defaults`. An impl that leaves one out gets an instance as its own method, in any crate. Instances of a function whose body is not lowered yet wait in `CacheMap::open_fn_insts` until it is.
- **Method tables:** `hir::DynMethod::all` gives the methods of `dyn Trait` in the order of their slots: the trait's own, then those of each trait it requires. Type checking and `qwc_mir_gen` both use it. A table is made only for a type and trait that a cast needs.
- **Export Resolution (`qwc_resolve::ExportMap`):** Determines the visibility of all top-level items (Internal, Export, Import).
- **Unit Serialization (`qwc_unit`):** Encodes the compiled HIR crate and its `ExportMap` into a binary unit file (`build/<variant>/out.qwu`) using `qwc_serial` / `qwc_serial_macro`. The header has the name of the crate and the name and hash of each unit it was compiled against, so units load in the right order whatever numbers the crates had, and one built against another version of a dependency is refused.
- **Uses of names (`ScopeMap::keep_uses`):** for the language server, resolving a name also records its span and what it refers to. The compiler does not turn this on.

### Pass 3: Moves, Borrows & Drops (MIR)

- **MIR Lowering (`qwc_mir_gen`):** Turns each function body into basic blocks of statements over places (`mir::Place`: a local with its fields, elements and dereferences). It makes no decisions about types; HIR has made them. What comes after needs no HIR: `mir::Krate` holds the types, the symbols, the constants and the method tables too, and the bodies of other crates' functions that a target without a linker has to hold. A value is computed before the place it is assigned to, for `=` and `+=` alike.
- **Types (`mir::Types`):** HIR makes a type of its own for each instance of a generic in each crate. `TypeConv` in `qwc_mir_gen` gives equal ones a single `mir::TypeId`: structs, enums, variants and traits are what their declaration and its arguments say, all others what their parts say. The table also answers whether a type is copied, dropped or `![linear]`. LIR types are made from these ids, so a type has one form in LIR too.
- **Moves (`qwc_borrow/src/move_check.rs`):** Finds uses of moved values and `![linear]` values that are not consumed, and writes out where each value is dropped, with a flag for what is moved on some paths only.
- **Borrows (`qwc_borrow/src/loan_check.rs`):** Finds conflicts between references that are in use, and references that outlive their value.
- What is wrong with a generic template is reported once, not again for each instance.
- `qw check` and the language server stop here.

### Pass 4: Low-Level Intermediate Representation (LIR) & Layout

- **LIR Lowering (`qwc_lir_gen`):** Turns the MIR of each function into SSA form, with explicit basic blocks (`lir::Block`) and instructions (`lir::Inst`). Every target takes this one road (`body.rs`). A local that is set once and that nothing points to is an SSA value; the others are stack slots. Functions are lowered as they are used, from `mir::Krate::roots` on. For hardware, which has no branches, both ways of an `if` are worked out and `Select` picks the values.
- **Layouts of shared memory:** A LIR pointer into memory that the host sees says how its target is laid out (`StructRule`), by one name for equal layouts (`ExplicitLayout::canonical`). A function is lowered once for each set of layouts its arguments have (`Instance` in `lgen.rs`); the SPIR-V and HLSL backends read the layout from the type.
- **Optimizer (`qwc_opt`):** Works on the LIR of the whole crate before the backend gets it. At every level it takes out the functions and variables that nothing uses, and for SPIR-V puts functions that take the address of a buffer in place of their calls, which its addressing needs. With `-O1` and up shaders get the rest: `inline` (small functions, and those called once), `vars` (variables become values, structs their parts), `fold` (what is known), `flow` (branches), `same` (one instruction for equal ones, and memory read once) and `dead`. They are repeated until nothing changes. Flow stays structured, and no result of a float changes. Processors have LLVM's passes instead. `--dump opt` shows the outcome; `qw compile --skip-pass NAME` leaves one pass out, to find the one at fault.
- **Checks:** Debug builds check the IR after each pass (`qwc_mir/src/verify.rs`, `qwc_lir/src/verify.rs`), LIR also after each pass of the optimizer.
- **Variants:** What the cases carry shares its memory after the tag. A shader cannot read part of a value as another type, so there each type has a field of its own (`make_tagged_struct` in `niche.rs`).
- **Memory & Type Layouting:** Computes the byte size, alignment, and niche optimizations (`niche.rs`) of all structures using target layout configurations (`qwc_target`, `lir::LayoutInfo`).
- **Verifier (`qwc_lir/src/verify.rs`):** Compilers built with debug assertions, as the tests use, check that every value has the type its instruction expects and is set before it is used. On shader targets two structs match only if they are the same type; they have their number in `--dump lir`.
- **Method Tables:** Makes the table of a type and trait where a cast to `&dyn Trait` needs it (see [`abi-vmt.md`](abi-vmt.md)).
- **Other crates:** A function of another crate is an `Import` symbol that the linker resolves, and an instance that several crates may have is `Shared`. With `-O1` and up a small one that names nothing hidden is a `Copy`: LLVM gets its body too, but only to put it in place of calls (`Others::Small` in `qwc_mir_gen`). Targets without a linker (`DialectOption::NO_LINKER`) get a private copy of its body instead: `SymbLow::low` changes to the HIR of the other crate and lowers the function from there.

### Pass 5: Code Generation & Linking

- **LLVM Backend (`qwc_cgen_llvm`):** Lowers LIR into LLVM IR via `inkwell`, runs LLVM's passes at `-O1` and up, writes native object files (`build/<variant>/out.o`, and optionally textual `out.ll` with `--dump target`), and links them with `ld.lld` against the per-target runtime start objects in `libs/rtl/<triple>/`. `qw run` starts the program.
- **SPIR-V Backend (`qwc_cgen_spirv`):** Emits SPIR-V shader modules (`out.spv`) for Vulkan targets (`spirv*-unknown-vulkan`).
- **HLSL Backend (`qwc_cgen_hlsl`):** Emits HLSL Shader Model 6.6 source (`out.hlsl`) for DirectX targets (`hlsl-unknown-directx`); for `dxil-unknown-directx`, DXC compiles each entry point to `out.<name>.dxil`.
- **CIRCT Backend (`qwc_cgen_circt`):** Emits MLIR/CIRCT output (`out.mlir`) for hardware targets (`circt`). It has no function calls, so each function has to stand alone.

---

## 3. Workspace Crates Map

The repository is organized as a Cargo workspace with the root `qw` re-export crate (`src/lib.rs`) and the crates under `crates/`:

| Crate | Directory | Purpose |
| :--- | :--- | :--- |
| **`qw`** (Root) | `src/` | Re-exports the compiler and tooling crates as a single library crate. |
| **`qwc_arena`** | `crates/qwc_arena` | Arena allocation infrastructure, file management (`File`, `Files`), and contiguous ID-indexed storage. |
| **`qwc_ast`** | `crates/qwc_ast` | Abstract Syntax Tree node definitions (`Item`, `Type`, `Expr`, `Patt`, `Field`, `Visibility`, `Attribute`). |
| **`qwc_borrow`** | `crates/qwc_borrow` | Move and borrow checking on the MIR, and drop elaboration. |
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
| **`qwc_dump`** | `crates/qwc_dump` | Pretty printers and textual dumpers for AST, Scope, HIR, MIR, and LIR representations. |
| **`qwc_explain`** | `crates/qwc_explain` | The texts and examples of the error codes (`codes.md`) that `qw explain` shows. |
| **`qwc_hir`** | `crates/qwc_hir` | High-level Intermediate Representation structures and types. |
| **`qwc_hir_gen`** | `crates/qwc_hir_gen` | AST-to-HIR lowering, semantic analysis, type inference, and generic specialization. |
| **`qwc_intrinsic`** | `crates/qwc_intrinsic` | `CoreKrate` builder and `![lang]` intrinsic item registrations. |
| **`qwc_lexer`** | `crates/qwc_lexer` | High-throughput lexical analyzer producing `Word` tokens and `WK` word kinds. |
| **`qwc_fmt`** | `crates/qwc_fmt` | `qw-fmt` formatter. The words and comments come from the lexer (`source.rs`); the AST only says what they are (`guide.rs`), and `layout.rs` decides the spaces and possible line breaks, which `print.rs` fits to the width. New syntax needs an arm in `guide.rs` if a sign, brace or break depends on it. |
| **`qwc_lsp`** | `crates/qwc_lsp` | `qw-lsp` Language Server Protocol implementation. |
| **`qwc_mangling`** | `crates/qwc_mangling` | ABI name mangling engine for symbols, method implementations, and VMTs. |
| **`qwc_lir`** | `crates/qwc_lir` | Low-level Intermediate Representation (CFG, basic blocks, SSA instructions, layouts). |
| **`qwc_mir`** | `crates/qwc_mir` | Mid-level Intermediate Representation: function bodies as basic blocks over places. |
| **`qwc_mir_gen`** | `crates/qwc_mir_gen` | HIR-to-MIR lowering, with the types, symbols and constants the later passes need. |
| **`qwc_opt`** | `crates/qwc_opt` | Optimizer of LIR. |
| **`qwc_ops`** | `crates/qwc_ops` | The operations and names that MIR and LIR share. |
| **`qwc_lir_gen`** | `crates/qwc_lir_gen` | MIR-to-LIR lowering pass, method tables, layout and niches, and control-flow graph builder. |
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

- **Structured Diagnostic Codes:** Errors and warnings are cataloged as reusable `CodedMsg` constants in `msg.rs`. Each code has a section with a text and an example in `qwc_explain/src/codes.md`; a test (`cargo test -p qwc_cli --test docs`) fails if one is missing or its example gives another error.
- **Source Underlining:** Emits compiler messages with terminal color highlighting, multi-line span indicators (`^~~~`), and context notes.
- **Suggestions with Levenshtein Distance:** When an unresolved identifier is encountered in `qwc_resolve`, the diagnostic engine uses Damerau-Levenshtein distance against active scope symbols to provide "Did you mean?" suggestions.
- **Crash Protection (`ICE`):** Internal Compiler Error handling catches panics and formats actionable bug report templates for compiler developers.
