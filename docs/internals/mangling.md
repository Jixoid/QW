# QW Name Mangling

The names of the symbols in the object files the QW compiler writes. `qwc_mangling` makes them from the path of an item (`hir::DefPath`).

---

## 1. General Principles and Linker Compatibility

All symbols produced by the QW compiler must be 100% compatible with standard operating system linkers (GNU `ld`, LLVM `lld`, and MSVC `link.exe`).

### Character Set Rules
Symbols may contain:
- **Alphabetic & Identifier Characters:** `A-Z`, `a-z`, and valid UTF-8 identifier characters conforming to Unicode Standard Annex #31 (`XID_Start` / `XID_Continue`)
- **Numeric:** `0-9`
- **Linker-Safe Delimiters:** `_` (underscore), `$` (dollar sign), `@` (at sign)

> **Prohibited Characters:** Addressing or template characters such as `[`, `]`, `<`, `>`, `*`, `&`, `^`, or `:` must never appear in raw emitted linker symbols.

### UTF-8 Byte Length Encoding
All length specifiers prefixing names represent the **exact number of bytes in UTF-8 encoding**, not source character counts.
- *Example:* For identifier `café`, the byte count is `5` (since `é` takes 2 bytes in UTF-8), resulting in `5café`.

---

## 2. Names

### 2.1 Functions and Globals
The prefix `qw_`, the name of the crate, each module or type on the way, and the name of the item, all with their length before them:

| Item | Symbol |
| :--- | :--- |
| `fun main` of the crate `app` | `qw_3app4main` |
| `fun half` in the module `math` of `app` | `qw_3app4math4half` |
| `fun open` in `impl File` | `qw_3app4File4open` |
| What the runtime starts: calls the `![entry]` function and gives the exit code | `qw_entry` |

An item with `![C]` or `![mangling: bare]` has its plain name as symbol. Parameters and results are not part of a name: functions cannot be overloaded.

### 2.2 Methods of Trait Impls
```
qw_impl_<path of the trait>_<path of the type><method>
```

`write` of `impl File: Stream` in `app` is `qw_impl_3app6Stream_3app4File5write`. Methods of an `impl` without a trait are named like functions.

### 2.3 Method Tables
```
vmt_<name of the impl>
```

The table of `File` for `Stream` is `vmt_qw_impl_3app6Stream_3app4File` (see [`abi-vmt.md`](abi-vmt.md)).

### 2.4 Generic Instances
The path of the generic item, followed by a hash of its arguments in 16 hex digits:
```
qw_spec_<path of the item>_<hash>
```

- `id::<i32>` of `app` is `qw_spec_3app2id_2af2b3192b419145`, and the method `get` of `impl Pair<T>` for `Pair<i32>` is `qw_spec_3app4Pair3get_2af2b3192b419145`.
- The hash is FNV-1a over a description of the arguments that depends on nothing else (`app::Pair<i64>`), so every crate gives the same instance the same name.

### 2.5 Closures
The name of the function around it, `_closure_`, and its number there.

---

## 3. Linkage

`lir::SymbolStat` says who can use a symbol:

| Status | LLVM linkage | Which |
| :--- | :--- | :--- |
| `Private` | `private` | Private items, method tables, and instances that no other crate can name |
| `Internal` | `external` | What other crates of the program can reach, also private functions that the body of a `pub` generic uses |
| `Export` | `external` | `pub` items; a shared library exports them |
| `Shared` | `weak_odr` | Exported instances. Several crates may have the same one, and the linker keeps one of them |
| `Import` | declaration | Items of other crates, and `![C]` functions without a body |

Targets without a linker (`DialectOption::NO_LINKER`: SPIR-V, HLSL, DXIL, CIRCT) import nothing from other crates. There the crate gets a private copy of each function and constant it uses.
