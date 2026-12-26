# QW CLI & Configuration Reference

This document covers the command-line interface (`qw`), compiler diagnostic and dumping flags, package configuration (`qw.conf`), and standard project structure.

---

## 1. CLI Commands Overview

The `qw` binary is the package manager and driver:

```bash
qw <command> [OPTIONS]
```

| Command | Description |
| :--- | :--- |
| **`init`** | Initializes a new QW package with `qw.conf` and a starter `src/main.qw`. |
| **`build`** | Compiles and links the package (or emits shader/HW artifacts for GPU/CIRCT targets) alongside its `.qwu` unit. |
| **`run`** | Builds the package and runs its program. |
| **`check`** | Reports the errors of the package without generating code. |
| **`test`** | Builds the package's tests and runs each in a process of its own. |
| **`clean`** | Removes generated build artifacts (`build/`). |
| **`compile`** | Compiles a single crate directly (forwards remaining arguments to `qw-compiler`). |
| **`explain`** | Displays detailed explanation and examples for an error code (e.g. `qw explain E000c`). |
| **`fmt`** | Writes QW code in its one style (forwards remaining arguments to `qw-fmt`). |
| **`lsp`** | Starts the QW language server (forwards remaining arguments to `qw-lsp`). |

---

## 2. Command Details & Flags

### 2.1 `qw init`
Initializes a new QW package in the target directory:

```bash
qw init [OPTIONS]
```

**Options:**
- `--path <PATH>`: Directory to initialize (default: current working directory `.`).
- `-n, --name <NAME>`: Package name (default: directory name).
- `-d, --desc <DESC>`: Package description string.
- `--no-git`: Skip automatic `git init` and `.gitignore` creation.
- `-f, --force`: Force initialization even if the destination directory is not empty.

**Example:**
```bash
qw init --name my_app --desc "Demo application" --path ./my_app
```

---

### 2.2 `qw build`
Orchestrates dependency resolution, compilation (`qw-compiler`), and linking (`ld.lld` for native targets) to produce binaries, shader/hardware outputs, and `.qwu` unit files:

```bash
qw build [OPTIONS]
```

**Options:**
- `--path <PATH>`: Path to the package root containing `qw.conf` (default: `.`).
- `-O<LEVEL>`: Optimization level: `-O0` (default), `-O1`, `-O2`, or `-O3`. The program does the same at each. For shaders `-O1` and up are alike.
- `--variant <VARIANT>`: Build variant: `debug` (default), `release`, or `rel-with-deb-info`.
- `--target <TRIPLE>`: Target triple (e.g. `x86_64-linux-gnu`, `aarch64-linux-android`, `spirv64-unknown-vulkan`, `hlsl-unknown-directx`, `dxil-unknown-directx`, `circt`).
- `--start-routine <ROUTINE>`: Start routine for native executables: `crt`, `qrt`, or `cqrt` (default).
- `--rtl <PATH>`: Override path to runtime start objects (`libs/rtl`).
- `--reloc <MODE>`: Relocation mode: `pic` (default) or `static`.
- `--mcmodel <MODEL>`: Code model: `small` (default), `medium`, `large`, or `kernel`.
- `--dump <STAGES>`: Comma-separated list of compiler stages to dump (see [Section 3](#3-intermediate-representation-dumps---dump)).
- `--timings`: Displays execution duration for each compilation phase.
- `--usages`: Displays memory allocation and node counts in the AST, HIR and LIR arenas.
- `-v, --verbose`: Enables verbose compiler output. Can be passed multiple times (`-vv`) for granular phase metrics.

---

#### Unchanged packages

Each package of the dependency graph is compiled once, after the packages it depends on. A package whose sources, `qw.conf`, options, compiler and dependencies are the same as in its last build is not compiled again; its warnings are shown again from `out.diag`. With `-v` such a package is listed as `Fresh`, and with `-vv` one that is compiled again is listed as `Stale` with the reason. The comparison uses file contents, not modification times. `qw clean` forces a full build.

#### Packages for the GPU

`qw build --target spirv64-unknown-vulkan` writes the shader module `out.spv`, `hlsl-unknown-directx` the source `out.hlsl`, and `dxil-unknown-directx` also has DXC compile each entry point to `out.<name>.dxil`; an entry point named like a word or function of HLSL, such as `floor`, is `floor_` in the source; `-o` takes the DXIL of a shader with one entry point. Nothing is linked: the module of a package holds a copy of each function and constant it uses from other packages, so shaders can share libraries like any other code.

Packages that depend on each other, and two packages with the same name, are errors.

---

### 2.3 `qw run`
Builds the package for this computer and runs its program, whose exit code is that of `qw run`. A program that crashes is an error:

```bash
qw run [OPTIONS]
```

Takes `--path`, `--timings`, `--usages`, `-v`/`--verbose`, and `--dump`.

---

### 2.4 `qw check`
Finds all errors a build would report, those of types, moves and borrows included, without generating code or linking. Dependencies are built first if they changed, because the crate is checked against their `.qwu` units:

```bash
qw check [OPTIONS]
```

Takes `--path`, `--timings`, `--usages`, `-v`/`--verbose`, and `--dump`. Use `qw check` in editor integrations and CI/CD pipelines for fast feedback on syntax and type errors.

---

### 2.5 `qw test`
Runs the functions with `![test]`:

```qw
use std::test::*;

fun double(x: i32) -> i32 { x * 2 }

![test]
fun doubles() { assert_eq(double(2), 4); }
```

```bash
qw test [FILTER] [OPTIONS]
```

A test is a function of a module without parameters, result and generics; it may be private, and libraries have tests as well as programs. Each runs in a process of its own and fails if that ends with an error or crashes, so a failed test does not stop the others. The output of a test is shown if it fails. `FILTER` runs only the tests with this text in their path (`vec::`).

**Options:**
- `--path <PATH>`: Path to the package (default: `.`).
- `-O<LEVEL>`: Optimization level, as for `qw build`.
- `-j, --jobs <N>`: Tests running at once (default: the number of cores).
- `--list`: Only lists the tests.
- `-v, --verbose`: Enables verbose compiler output.

Tests, and items with `![cfg(test)]`, are part of the crate only here and in the editor; `qw build` and `qw check` leave them out. The `![entry]` function is not started, but tests can call it. The program with the tests is in `build/test/`; it runs the test whose number, by the order in `out.tests`, is in the environment variable `QW_TEST`.

---

### 2.6 `qw clean`, `qw compile`, `qw explain`, `qw lsp`
- **`qw clean [--path <PATH>]`**: Cleans generated `build/` outputs.
- **`qw compile [ARGS...]`**: Passes all remaining arguments directly through to `qw-compiler` (useful for compiling standalone files or shaders with `--target`, `--link`, `--no-link`, `-o/--out`, `--dep NAME=PATH`, etc.). A unit that only a dependency needs is given with `--indirect-dep NAME=PATH`; the crate cannot name it.
- **`qw explain <CODE>`**: Explains an error code and shows code that gives it (e.g. `qw explain E000c` or `qw explain 000c`).
- **`qw fmt [ARGS...]`**: Launches the `qw-fmt` formatter (see [Section 8](#8-formatter)).
- **`qw lsp [ARGS...]`**: Launches the `qw-lsp` Language Server Protocol binary (see [Section 7](#7-language-server)).

#### Shared libraries

`qw compile --link shared` builds a shared library. The output name must carry the target's extension: `.so` on Linux and Android, `.dll` on Windows.

```bash
qw compile --path mylib.qw --target x86_64-windows-gnu --link shared --rtl libs/rtl -o mylib.dll
```

A Windows build also writes the import library `mylib.dll.a` next to the DLL. The DLL exports only the crate's `pub` functions and globals, under their mangled names; mark a function `![C]` to export it under its plain name. The Windows runtime in `libs/rtl/x86_64-windows-gnu/` provides the DLL entry point, the import libraries (`kernel32`, `msvcrt` and `m`, the math functions of `ucrtbase`) and the compiler-rt builtins; its `build.sh` regenerates them. For Linux, `libs/rtl/build-builtins.sh` builds the compiler-rt builtins (128-bit division, `f128` arithmetic).

---

## 3. Intermediate Representation Dumps (`--dump`)

The compiler allows inspecting internal state at each compilation phase via `--dump`:

```bash
qw build --dump ast,hir,lir
```

| Stage | Output | Description |
| :--- | :--- | :--- |
| **`ast`** | AST Tree | Formatted Abstract Syntax Tree with span locations and node IDs. |
| **`scope`** | Scope Map | Lexical scopes, identifier bindings, and resolved import paths. |
| **`hir`** | HIR Representation | High-level IR with resolved types, expressions, and namespace roots. |
| **`export`** | Export Map | Public, private, and internal symbol visibility table. |
| **`mir`** | MIR Bodies | Functions as basic blocks over places, with drops made explicit, as the borrow checker sees them. |
| **`lir`** | LIR Control Flow Graph | Low-level SSA IR basic blocks, instructions, and memory layouts. |
| **`opt`** | Optimized LIR | LIR as the backend gets it. |
| **`target`** | Target Backend Output | Emitted backend IR/source (textual LLVM IR `out.ll`, SPIR-V disassembly, HLSL, or CIRCT MLIR). |

---

## 4. Compiler Performance Profiling

### Timing Diagnostics (`--timings`)
`--timings` shows how long the compilation took; with `-v` also each pass, and with `-vv` its parts:

```
timings: 2.62ms
  pass 1: 50.04µs
    parse: 36.66µs
    scope: 13.38µs
  pass 2: 34.10µs
    hgen: 32.27µs
    export: 1.83µs
  pass 3: 74.96µs
    mgen: 74.96µs
  pass 4: 39.73µs
    lgen: 39.73µs
  pass 5: 2.42ms
    cgen: 2.42ms
```

### Memory & Arena Usage (`--usages`)
`--usages` shows how much of the arenas is used, with `-v` and `-vv` in the same steps:

```
usages: 2.54kb / 23.00mb
  ast: 563.00b / 9.00mb
    type: 180.00b
    expr: 96.00b
    item: 224.00b
  hir: 891.00b / 7.00mb
  lir: 1.12kb / 7.00mb
```

---

## 5. Package Configuration (`qw.conf`)

QW projects are configured using a `qw.conf` file placed at the root of the project. The configuration format uses the Data Structure (`qwc_ds`) syntax:

```conf
name: "demo_project"
desc: "A high-performance systems service"
vers: "0.1.0"

deps: {
  std: "default"
  utils: { path: "../utils" }
  subpkg: { wspace: "subpkg" }
  external: {
    git: { repo: "https://example.com/pkg.git", tag: "v1.0.0" }
    feat: ["simd"]
  }
}
```

### Top-Level Configuration Keys
- **`name`** *(String, Required)*: Package identifier.
- **`vers`** *(String, Required)*: Semantic version string (e.g. `"0.1.0"`).
- **`desc`** *(String, Optional)*: Package description.
- **`arch`** *(String, Optional)*: Default target architecture (defaults to host architecture).
- **`feat`** *(Array of Strings, Optional)*: Enabled feature flags for this package.
- **`deps`** *(Struct, Optional)*: Package dependencies. Each entry accepts `"default"` (supported for `sys` and `std`), or a struct with one source (`default: true`, `path: "..."`, `wspace: "..."`, or `git: { repo: "...", branch/tag/rev: "..." }`) and optional `feat: [...]`.

---

## 6. Standard Package Directory Layout

A standard QW project follows this structure:

```
my_project/
├── qw.conf              # Package manifest
├── src/
│   ├── main.qw          # Application entry point (or lib.qw for libraries)
│   ├── utils.qw         # Submodule (declared via `mod utils;`)
│   └── network/
│       └── mod.qw       # Nested directory module (declared via `mod network;`)
└── build/               # Generated build artifacts (ignored in git)
    └── debug/           # Variant directory; `<target>/debug/` with `--target` (`debug`, `release`, ...)
        ├── out.o        # Native object file (LLVM backend)
        ├── out.ll       # Emitted textual LLVM IR (when --dump target is passed)
        ├── out.qwu      # Compiled binary QW Unit
        ├── out.diag     # Warnings of the last build, shown again while it is unchanged
        ├── .stamp       # What the last build was made from
        └── ...          # Linked executable, or `out.spv` / `out.hlsl` / `out.<entry>.dxil` / `out.mlir`
```

---

## 7. Language Server

`qw lsp` speaks the Language Server Protocol over standard input and output. A file is analysed as part of the nearest package above it, or on its own if there is none; several packages can be open at once.

- **While typing:** diagnostics, completion, signature help, inlay hints, quick fixes.
- **Navigation:** definition, type definition, implementations, references, highlights, call hierarchy, document and workspace symbols.
- **Display:** hover with types and `///` comments, semantic colors, folding, selection ranges.
- **Formatting:** the whole document, in the style of `qw fmt`.
- **Rename:** the crate is analysed again with the new name before the edit is offered. A name that would change what the code means, a name declared in another crate, and the name of a module file are refused.

A crate whose entry file uses `core::gpu` is analysed for a GPU, any other for the machine it is written on.

Built-in types such as `i32` have no declaration, so they have no references. References are found within one package.

A program that compiles single files with a library of its own, such as a game engine, starts `qw-lsp` with
`initializationOptions`. They hold for files that belong to no project: `deps` names the folders of the crates (`"default"`
for `std` and `sys`), and `gpu_deps` those for files that use `core::gpu`.

```json
{ "deps": { "engine": "/path/to/engine", "std": "default" }, "gpu_deps": { "engine": "/path/to/shader_library" } }
```

The VS Code extension is in `lsp/`; the setting `qw.lsp.serverPath` gives the path of `qw-lsp`.

---

## 8. Formatter

`qw fmt` writes code in the one QW style; there are no settings.

```bash
qw fmt [PATHS...]          # files, or folders with all .qw files in them; the current folder by default
qw fmt --check [PATHS...]  # changes nothing; lists the files not in the style and fails if there are any
qw fmt --stdin             # from the standard input to the standard output
```

Folders named `build` and hidden folders are skipped. A file with syntax errors is left as it is, and the command fails.

**The style:** tabs (counted as 2 columns), lines of up to 100 columns, at most two blank lines between items and one inside braces. A list that does not fit has an element on each line and a comma after the last. What is too long at signs like `&&` breaks before them, and a chain of method calls before each `.`. An attribute `![..]` has its own line above the item, member or case it belongs to; those of parameters and types stay beside them. In an `enum` or `flags` over several lines, the `=` stand under each other.

**What the writer decides:** a block or a list in braces stays on one line if it is written so and fits, and stays open if there is a line break after its `{`.

The words of the code and its comments never change, except the comma at the end of a list. The formatter compares both before it writes a file, and leaves it alone if they differ.
