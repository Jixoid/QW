# QW Language Documentation

Welcome to the official documentation for the **QW Programming Language** and its modular compiler toolchain.

QW is a modern, minimalist systems programming language designed for predictable execution, high performance, and explicit memory and type semantics. Its reference compiler is written in Rust as part of the QAOS ecosystem, using a custom arena-allocated multi-pass architecture with multi-target backends (LLVM, SPIR-V, HLSL SM 6.6 / DXIL, and CIRCT/MLIR).

---

## Documentation Index

The documentation is organized into two tracks:

### For QW Developers ([`lang/`](lang/README.md))

| Document | Description |
| :--- | :--- |
| [**Language Docs Index (`lang/README.md`)**](lang/README.md) | Entry point for QW programmers. |
| [**Syntax & Grammar (`lang/syntax.md`)**](lang/syntax.md) | Complete Parsing Expression Grammar (PEG), lexical rules, declarations, types, statements, expressions, precedence tables, and attributes. |
| [**Type System (`lang/type-system.md`)**](lang/type-system.md) | Primitive types, compound types (`struct`, `trait`, `enum`, `flags`, `variant`), references, ownership and borrowing, slices, arrays, vectors, generics, and casting rules. |
| [**Core Library & Built-ins (`lang/core-and-libs.md`)**](lang/core-and-libs.md) | `core::*` types, traits, primitive methods, `size_of` / `align_of`, GPU shader helpers, `syscall0..6`, and bundled libraries under `libs/`. |
| [**CLI & Configuration (`lang/cli-and-config.md`)**](lang/cli-and-config.md) | The `qw` command-line tool (`init`, `build`, `run`, `check`, `test`, `clean`, `compile`, `explain`, `fmt`, `lsp`), inspection flags (`--timings`, `--usages`, `--dump`), and `qw.conf` package configuration. |

### For Compiler Contributors ([`internals/`](internals/README.md))

| Document | Description |
| :--- | :--- |
| [**Internals Index (`internals/README.md`)**](internals/README.md) | Entry point for compiler and toolchain contributors. |
| [**Compiler Architecture (`internals/architecture.md`)**](internals/architecture.md) | Multi-pass compiler pipeline (AST → HIR → MIR → LIR → Backends), memory and arena layout, workspace crates map, and diagnostics engine. |
| [**Lang Items & Intrinsics (`internals/lang-items.md`)**](internals/lang-items.md) | How `CoreKrate` compiles `libs/core/`, binds `![lang = "..."]` items, and lowers intrinsic operations across backends. |
| [**Virtual Method Tables & ABI (`internals/abi-vmt.md`)**](internals/abi-vmt.md) | The layout of `&dyn Trait` and of method tables, and how a call through them works. |
| [**Name Mangling (`internals/mangling.md`)**](internals/mangling.md) | The symbol names of functions, methods, instances and method tables (`qwc_mangling`). |

---

## Quick Tour of QW

A program starts at its `![entry]` function:

```qw
![entry]
pub fun main() -> i32 {
  ret 0;
}
```

### Key Language Highlights

- **Explicit Pointers & References:**
  ```qw
  var value: i32 = 42;
  let r: &i32 = value.&;                  // Reference via postfix '.&'
  let ptr: ^i32 = unsafe { value.& as ^i32 }; // Raw pointer via cast
  let val: i32 = unsafe { ptr.^ };         // Dereferenced via postfix '.^'
  ```

- **Traits:**
  ```qw
  trait Drawable {
    fun draw(&self) -> i32;
  }

  struct Circle { radius: i32; }

  impl Circle: Drawable {
    fun draw(&self) -> i32 { self.radius }
  }

  fun draw_all(shapes: &[&dyn Drawable]) {
    for shape in shapes { shape.^.draw(); }
  }
  ```

- **Algebraic Data Types & Match Expressions:**
  ```qw
  variant Shape {
    Circle(f32),
    Rectangle(f32, f32),
  }

  fun area(s: Shape) -> f32 {
    ret match s {
      Shape::Circle(r) => 3.14159 * r * r,
      Shape::Rectangle(w, h) => w * h,
    };
  }
  ```

- **Modern Control Flow with Expressions:**
  ```qw
  let count = 3;
  let status = if count > 0 { 1 } else if count == 0 { 0 } else { -1 };

  let items = [4, 8, 15];
  var idx = 0;
  let found = while idx < 3 {
    if items[idx] == 8 { break true; }
    idx += 1;
  } else { false };               // when the loop ends by itself
  ```

- **FFI & Low-Level Control:**
  ```qw
  mod clib {
    ![C]
    fun malloc(size: usize) -> ^u8;
    ![C]
    fun free(ptr: ^u8);
  }
  ```

---

## Contributing to Documentation

When updating the language specification or compiler behavior:
1. Verify changes against the source in `crates/qwc_lexer`, `crates/qwc_parse`, and `crates/qwc_hir_gen`.
2. Write what is true now, not what it was before or will be.
3. Give `qw` blocks code that compiles: `cargo test -p qwc_cli --test docs` checks each. The word after `qw` is the target; lines that are no items are put in a function.
4. Keep the PEG grammar synchronized with parser changes.
5. Ensure cross-links between documentation files remain valid.
