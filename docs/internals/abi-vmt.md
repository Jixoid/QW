# Trait Objects & Method Tables

How `&dyn Trait` is laid out, what is in a method table (VMT), and how a call through one works. What a trait object can do is in [`../lang/type-system.md`](../lang/type-system.md#dynamic-dispatch-dyn-trait).

---

## 1. `&dyn Trait`

`&dyn Trait` and `&uniq dyn Trait` are two pointers, 16 bytes on 64-bit targets:

| Field | Content |
| :---: | :--- |
| **0** | The address of the value |
| **1** | The address of the method table for the type of the value and `Trait` |

`x.& as &dyn Trait` puts the two together. A function takes it as one argument of the LLVM type `{ ptr, ptr }`.

---

## 2. The Method Table

There is a table for each pair of a type and a trait that a cast needs; the pair is looked up in `CacheMap::cache_vmt`, so it is made once in a crate. The address of a table is that of its first field:

| Field | LLVM type | Content |
| :---: | :---: | :--- |
| **0** | `i64` | Size of the type in bytes |
| **1** | `i64` | Alignment of the type |
| **2** | `ptr` | Unused, always null |
| **3 + k** | `ptr` | Method `k` |

The methods are those of the trait in the order they are declared, then those of each trait it requires. `hir::DynMethod::all` gives this order both to the type checker, which picks `k` for a call, and to `qwc_lir_gen`, which fills the table.

```qw
pub trait Reader { fun read(&self) -> i32; }
pub trait Stream: Reader { fun write(&self, n: i32) -> i32; }

pub struct File { fd: i64; mode: i32; }

impl File: Reader { fun read(&self) -> i32 { self.mode } }
impl File: Stream { fun write(&self, n: i32) -> i32 { n } }

fun copy(s: &dyn Stream) -> i32 { s.write(s.read()) }

pub fun run() -> i32 { copy(File { fd: 1, mode: 2 }.& as &dyn Stream) }
```

In the crate `app`, the table of `File` for `Stream` is

```llvm
@vmt_qw_impl_3app6Stream_3app4File = private constant { i64, i64, ptr, ptr, ptr } {
  i64 16, i64 8, ptr null,
  ptr @qw_impl_3app6Stream_3app4File5write,
  ptr @qw_impl_3app6Reader_3app4File4read
}
```

A table is private to the crate that makes it, so the address of a table does not identify a type.

---

## 3. A Call

`s.read()` reads field 1 of the reference, loads the pointer in field `3 + k` of the table, and calls it with field 0 of the reference as `self`:

```
f      = s.vmt[3 + k]
result = f(s.data, args...)
```

`self` is a plain pointer there, as in the method itself, so the table can point straight at the methods. That is why every method of the trait has to take `&self` or `&uniq self` (`E0085`).

---

## 4. In the Compiler

- `qwc_hir_gen` checks the cast. For an instance of a generic impl it pushes the `Impl` item (`Bounds::materialize`), since later stages look impls up by exact type.
- `qwc_lir_gen` makes the table (`SymbLow::get_or_low_vmt`) as a symbol of the kind `SymbolKind::Vmt { size, align, table }`, and lowers casts and calls in `mir_body.rs`.
- `qwc_cgen_llvm` writes the symbol as a constant. The GPU and CIRCT targets have no trait objects.
