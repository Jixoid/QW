# QW Compiler & Toolchain Internals (For Contributors)

Technical specifications and architecture notes for developers working on the **QW compiler, standard libraries, and tooling**.

> Looking to write code in QW? See [`../lang/README.md`](../lang/README.md) or return to the [main documentation index](../README.md).

---

## Contents

| Document | Description |
| :--- | :--- |
| [**Compiler Architecture (`architecture.md`)**](architecture.md) | Multi-pass compiler pipeline (AST → HIR → MIR → LIR → Backends), memory and arena layout, workspace crates map, and diagnostics engine. |
| [**Lang Items & Intrinsics (`lang-items.md`)**](lang-items.md) | How `CoreKrate` compiles `libs/core/`, binds `![lang = "..."]` items, and lowers intrinsic operations across LLVM, SPIR-V, HLSL/DXIL, and CIRCT. |
| [**Virtual Method Tables & ABI (`abi-vmt.md`)**](abi-vmt.md) | The layout of `&dyn Trait` and of method tables, and how a call through them works. |
| [**Name Mangling (`mangling.md`)**](mangling.md) | The symbol names of functions, methods, instances and method tables (`qwc_mangling`). |
