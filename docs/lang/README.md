# QW Language Documentation (For QW Developers)

Documentation for writing programs, libraries, and GPU shaders in the **QW Programming Language**.

> Looking to work on the QW compiler or toolchain? See [`../internals/README.md`](../internals/README.md) or return to the [main documentation index](../README.md).

---

## Contents

| Document | Description |
| :--- | :--- |
| [**Syntax & Grammar (`syntax.md`)**](syntax.md) | Complete Parsing Expression Grammar (PEG), lexical rules, declarations, types, statements, expressions, precedence tables, and attributes. |
| [**Type System (`type-system.md`)**](type-system.md) | Primitive types, compound types (`struct`, `trait`, `enum`, `flags`, `variant`), references, ownership and borrowing, slices, arrays, vectors, generics, and casting rules. |
| [**Core Library & Built-ins (`core-and-libs.md`)**](core-and-libs.md) | `core::*` types, traits, primitive methods, `size_of` / `align_of`, GPU shader helpers, `syscall0..6`, and bundled libraries under `libs/`. |
| [**CLI & Configuration (`cli-and-config.md`)**](cli-and-config.md) | The `qw` command-line tool (`init`, `build`, `run`, `check`, `test`, `clean`, `compile`, `explain`, `fmt`, `lsp`), inspection flags (`--timings`, `--usages`, `--dump`), and `qw.conf` package configuration. |
