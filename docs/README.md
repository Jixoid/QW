# QW Language Documentation

Welcome to the official documentation for the **QW Programming Language** and its modular compiler toolchain.

QW is a modern, minimalist systems programming language designed for predictable execution, high performance, and explicit memory and type semantics. Its reference compiler is written in Rust as part of the QAOS ecosystem, using a custom arena-allocated multi-pass architecture with multi-target backends (LLVM, SPIR-V, HLSL SM 6.6, and CIRCT/MLIR).

---

## Documentation Index

The documentation is organized into two tracks:

### For QW Developers ([`lang/`](lang/README.md))

| Document | Description |
| :--- | :--- |
| [**Language Docs Index (`lang/README.md`)**](lang/README.md) | Entry point for QW programmers. |
| [**Syntax & Grammar (`lang/syntax.md`)**](lang/syntax.md) | Complete Parsing Expression Grammar (PEG), lexical rules, declarations, types, statements, expressions, precedence tables, and attributes. |
| [**Type System (`lang/type-system.md`)**](lang/type-system.md) | Primitive types, compound types (`struct`, `iface`, `trait`, `enum`, `flags`, `variant`), pointer/reference semantics, slices, arrays, vectors, and casting rules. |
| [**Core Library & Built-ins (`lang/core-and-libs.md`)**](lang/core-and-libs.md) | `core::*` types, traits, primitive methods, `size_of` / `align_of`, GPU shader helpers, `syscall0..6`, and bundled libraries under `libs/`. |
| [**CLI & Configuration (`lang/cli-and-config.md`)**](lang/cli-and-config.md) | The `qw` command-line tool (`init`, `build`, `run`, `check`), inspection flags (`--timings`, `--usages`, `--dump`), and `qw.conf` package configuration. |

### For Compiler Contributors ([`internals/`](internals/README.md))

| Document | Description |
| :--- | :--- |
| [**Internals Index (`internals/README.md`)**](internals/README.md) | Entry point for compiler and toolchain contributors. |
| [**Compiler Architecture (`internals/architecture.md`)**](internals/architecture.md) | Multi-pass compiler pipeline (AST → Scope → HIR → MIR → Backends), memory and arena layout, workspace crates map, and diagnostics engine. |
| [**Lang Items & Intrinsics (`internals/lang-items.md`)**](internals/lang-items.md) | How `CoreKrate` compiles `libs/core/`, binds `![lang = "..."]` items, and lowers intrinsic operations across backends. |
| [**Virtual Method Tables & ABI (`internals/abi-vmt.md`)**](internals/abi-vmt.md) | Runtime ABI specification, negative-offset metadata headers, Fat Pointer layout for dynamic dispatch, and zero-cost upcasting. |
| [**Name Mangling (`internals/mangling.md`)**](internals/mangling.md) | Linker compatibility rules, current runtime mangling implementation (`qwc_mangling`), and the complete formal EBNF ABI mangling specification. |

---

## Quick Tour of QW

A minimal QW program starts with `main`:

```qw
fun main() -> i32 {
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

- **Object-Oriented & Polymorphic Abstractions:**
  ```qw
  iface Drawable {
    fun draw();
  }

  struct Circle {
    radius: f32;

	impl: Drawable {
		fun draw() {
	      // Draw circle implementation
	    }
	}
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
  let status = if count > 0 { 1 } else if count == 0 { 0 } else { -1 };

  while condition {
    // Loop body
  } else {
    // Optional else block when loop finishes naturally
  }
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
1. Verify changes against the source in `crates/qwc_lexer`, `crates/qwc_parse`, `crates/qwc_hir_gen`, and `crates/qwc_mir_gen`.
2. Keep the formal PEG and EBNF grammars synchronized with parser changes.
3. Ensure cross-links between documentation files remain valid.
