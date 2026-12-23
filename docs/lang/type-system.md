# QW Type System Specification

This document provides a comprehensive reference for the QW type system, detailing primitive types, compound user-defined structures, pointer and reference semantics, collections, vectors, and casting rules.

---

## 1. Type System Principles

The QW type system is designed for high-performance systems programming:

- **Static and Explicit:** All types are resolved at compile time during semantic analysis (`qwc_hir_gen`).
- **Predictable Layouts:** Primitive and structural layouts follow deterministic alignment rules compatible with the C ABI and LLVM data layouts.
- **Prefix Modifier Syntax:** Modifiers (`^`, `&`, `?`, `!`, `..`) are placed before the base type, ensuring clean readability from left to right.
- **Duality of Dispatch:** Direct static calls on structures versus dynamic virtual dispatch via Fat Pointers (`{ data_ptr, vmt_ptr }`) on interfaces.

---

## 2. Primitive Types

All primitive types are declared in the `core` library (`libs/core/src/types.qw`) with `![lang = "type::…"]` and are in scope everywhere through the `core::types` prelude:

| Type | Bit Width | Description | Example Literal |
| :--- | :---: | :--- | :--- |
| **`bool`** | 1 | Boolean value (`true` or `false`) | `true`, `false` |
| **`char`** | 32 | Unicode scalar value | `'a'`, `'\n'` |
| **`str`** | unsized | UTF-8 string slice (typically used as `&str`) | `"hello"` |
| **`i8`** | 8 | 8-bit signed two's-complement integer | `127_i8`, `-12` |
| **`i16`** | 16 | 16-bit signed integer | `32000_i16` |
| **`i32`** | 32 | 32-bit signed integer (default integer) | `42`, `-100` |
| **`i64`** | 64 | 64-bit signed integer | `10000000000_i64` |
| **`i128`** | 128 | 128-bit signed integer | `10000000000000000000_i128` |
| **`u8`** | 8 | 8-bit unsigned integer | `255_u8` |
| **`u16`** | 16 | 16-bit unsigned integer | `65535_u16` |
| **`u32`** | 32 | 32-bit unsigned integer | `4000000_u32` |
| **`u64`** | 64 | 64-bit unsigned integer | `18446744073709551615_u64` |
| **`u128`** | 128 | 128-bit unsigned integer | `..._u128` |
| **`isize` / `usize`**| 32/64 | Target platform pointer-sized signed/unsigned int | `0_usize` |
| **`f16`** | 16 | IEEE 754 half-precision float *(not on `circt`)* | `1.5_f16` |
| **`f32`** | 32 | IEEE 754 single-precision float *(not on `circt`)* | `3.14159_f32` |
| **`f64`** | 64 | IEEE 754 double-precision float *(not on `circt`)* | `2.718281828459` |
| **`f128`** | 128 | IEEE 754 quad-precision float *(not on `circt`)* | `1.0_f128` |
| **`()` (Unit)** | 0 | Zero-sized type representing the absence of a value | `()` |

### Integers of any width (`i1`–`i128`, `u1`–`u128`)

- Every width from 1 to 128 bits is a type of its own (`u12`, `i48`, `5_u12`); another width is `E008a`. An item of the same name in scope comes first. GPU targets have only the widths of the table.
- In memory a value takes the next power of two of bytes: `u12` is 2 bytes, `i48` is 8, `u100` is 16.
- The widths outside the table have the operators and inline methods of `i32` / `u32`. They have no `cmp` and `partial_cmp`, whose bodies `core` writes per type; `<` and `==` work.

### Integers of a fixed byte order

`u16be`, `u32be`, `u64be`, `u128be`, their `i…` and `…le` forms are held in memory in the named byte order, for network headers and file formats:

```qw
struct IpHeader { len: u16be; checksum: u16be; }
let len: u16 = header.len.to_native();
let raw = u16be::from_native(20);
```

They are structs of `core::endian` (in the prelude, not on GPU targets or CIRCT): copyable and comparable with `==`, without arithmetic and without conversion to native integers other than `to_native` and `from_native`. Those are inline, and swap bytes only where the target's byte order differs.

---

## 3. Compound & User-Defined Types

### Structures (`struct`)
Structures represent value-type product records. They support single inheritance of state, field definitions, constructors (`init`), destructors (`fini`), methods, and inline trait implementations:

```qw
struct Point {
  x: f32;
  y: f32;
}

impl Point {
  init new(x: f32, y: f32): x(x), y(y) {}

  fun distance(other: Point) -> f32 {
    let dx = self.x - other.x;
    let dy = self.y - other.y;
    ret (dx * dx + dy * dy);
  }
}
```

A struct, tuple or `variant` may hold a reference or pointer to its own type (`struct List { v: i32; next: ^List; }`), but not a value of it, which would have no end.

### Traits (`trait`)

A trait names methods and associated types that any type can be given with an `impl`:

```qw
trait Shape {
  fun area(&self) -> i32;
  fun twice(&self) -> i32 { self.area() * 2 }   // default body
}

trait Named: Shape { fun id(&self) -> i32; }

impl Square: Shape { fun area(&self) -> i32 { self.a * self.a } }
impl Square: Named { fun id(&self) -> i32 { 1 } }
```

- **Default methods:** a method with a body may be left out of an impl, which then has it as written in the trait. The body knows of `Self` only that it implements the trait and those the trait requires; it is checked once, even if no impl uses it. A trait open in its receiver (`generic<self>`) has none.
- **One impl:** a type has at most one impl of a trait. An impl that another one covers is an error (`E00a7`): `impl S: A` beside `generic<T> { impl T: A }`, unless `reqs` keep the types apart. What a parameter does not require counts as possible, so two impls for every `T: B` and every `T: C` overlap.

#### Dynamic dispatch (`&dyn Trait`)

`x.& as &dyn Shape` is a fat pointer: the address of the value and that of the method table of its type (see [`abi-vmt.md`](../internals/abi-vmt.md)). Any type with a size that implements the trait can stand behind it; `&uniq dyn Shape` is made of a `&uniq`.

- **Methods:** those of the trait and of every trait it requires. Two required traits with a method of the same name make it ambiguous (`E0021`). Each method must take `&self` or `&uniq self` and name `Self` nowhere else (`E0085`).
- **Associated types** are named by what the method of the trait returns: `&dyn Add(&self, i32) -> i32`, `&uniq dyn Iterator(&uniq self) -> ?i32`. One that is left open is an error (`E00a6`), as is a value whose impl has another (`E000c`).
- **Operators** and `for` work through such a reference: `d + 1`, `for x in it`.

### Enums & Bit Flags (`enum`, `flags`)
- **`enum`**: Enumerated constants with implicit or explicit discriminant values:
  ```qw
  enum Status {
    Pending,
    Running,
    Completed = 10,
    Failed,
  }
  ```
- **`flags`**: Type-safe bitflags designed for bitwise operations:
  ```qw
  flags Permissions {
    Read = 1,
    Write = 2,
    Execute = 4,
  }
  ```
- Operators on enums and flags come from trait impls, like any other type. `![derive(...)]` writes them: for each listed trait it adds an impl whose methods are bound to the operations `fn::enum::<method>` or `fn::flags::<method>`, with `Self`, the trait's parameters and its associated types all being the type itself. The operations are `eq`/`ne` for enums and `eq`/`ne`/`bitand`/`bitor`/`bitxor`/`not` (and the `_assign` forms) for flags; a trait with any other method cannot be derived (`E0048`). `!` on flags clears the bits no value defines. The overlap test `a >< b` is built in.
  ```qw
  ![derive(BitOr, BitAnd, Not, PartialEq)]
  flags Permissions { Read, Write, Execute }

  ![derive(PartialEq)]
  enum Status { Pending, Running }
  ```
- **Ordering of primitives:** `core` implements `PartialOrd` for the integers, floats, `char` and raw pointers, and `Ord` for all of them but the floats. `lt`/`le`/`gt`/`ge` are bound to operations; `partial_cmp` and `cmp` have QW bodies (`libs/core/src/prim.qw`). On floats `partial_cmp` gives no value when either side is NaN.

### Variants (`variant`)
Variants represent tagged unions (sum types) capable of carrying tuple payloads:

```qw
variant WebEvent {
  PageLoad,
  KeyPress(u8),
  Click(i32, i32),
}

fun handle_event(e: WebEvent) {
  match e {
    WebEvent::PageLoad => {},
    WebEvent::KeyPress(key) => {},
    WebEvent::Click(x, y) => {},
  }
}
```

### Function values (`fun(A, B) -> R`)

The name of a function is a value of a function type: a pointer to it that can be copied, stored and passed on. Names of parameters may be written, and mean nothing.

```qw
fun twice(f: fun(i32) -> i32, x: i32) -> i32 { f(f(x)) }

let OPS: [fun(i32, i32) -> i32; 2] = [add, sub];
let n = twice(inc, 5) + OPS[0](1, 2) + (table.apply)(3);
```

- A method is a function whose first parameter is `self`: `S::get` is a `fun(&S) -> i32`.
- A function fits a type with the same parameters and result. What it returns may live longer than the type says, not shorter.
- An instance of a generic function is a value, `id::<i32>`; the generic function itself is not.
- Functions the compiler builds in, such as `core::size_of`, can only be called (`E00a9`), and so can all functions in shaders.

### What can be called (`core::ops::Call`)

`f(a)` calls the method `call` of any other value. The arguments are one: `a` itself, the tuple `(a, b)` for two or more, and `()` for none.

```qw
use core::ops::*;

generic<F, R> reqs F: Call(&self, (i32, i32)) -> R {
	fun apply(f: F) -> R { f(3, 4) }
}

let n = apply(add);
```

Functions of up to eight parameters implement `Call`. What implements it for `&self` also does for `&uniq self` and `self`, and what does for `&uniq self` also for `self`, so a function asks for the least it needs: `self` to call once, `&uniq self` to call something that changes, `&self` otherwise.

### Closures (`|x| x + n`)

A closure is a function written in place that uses the variables around it. Each has a type of its own that implements `Call`.

```qw
let n = 5;
let add = |x: i32| x + n;
let m = add(2);                            // 7

var sum = 0;
each(items, |x| { sum += x; });            // `x` as `each` calls it
let neg = |x: i32| -> i32 { if x < 0 { ret x; } -x };
```

- **Parameters** without a type take it from where the closure is given: a parameter `F: Call(&self, T) -> R` of the called function, once the other arguments fix `T`, or a type `fun(A) -> R`. Elsewhere the type has to be written (`E00aa`). With another number of parameters than it is called with, it is an error (`E000f`).
- **`ret`** leaves the closure, which then has to say what it returns (`E00ab`).
- **What it holds** depends on what it does with a variable. One that it reads is borrowed with `&`, or copied if it is a `Copy` value in a `let`; one that it changes is borrowed with `&uniq`; one whose value it takes is moved in. The borrow lasts as long as the closure (`E0075`, `E0076`).
- **`move |x| ...`** holds every variable it uses itself, so it can outlive them.
- **Calls:** a closure that only reads implements `Call(&self, ..)`, one that changes something `Call(&uniq self, ..)`, so it has to be in a `var`, and one that gives a value away `Call(self, ..)`: it can be called once.
- A closure is `Copy` if all it holds is, and drops what it holds.
- Where a `fun(..)` value is expected, a closure that uses no variables is one; one that does is an error (`E00ac`).
- In a default method of a generic trait a closure cannot use values of the type `Self` (`E00ad`). In SPIR-V shaders only closures that are `fun(..)` values are available (`E0069`).

---

## 4. Pointers & References

QW distinguishes between non-owning raw pointers and references:

Address-of and dereference are postfix operators written after a dot: `x.&`, `x.&uniq` and `x.^`.

### References (`&T`, `&uniq T`)
- **`&T`**: Safe, immutable reference.
- **`&uniq T`**: Safe, mutable reference.
- References guarantee proper alignment and are non-null by contract.
- **Address-of:** `x.&` yields `&T`, `x.&uniq` yields `&uniq T`:
  ```qw
  var num: i32 = 100;
  let r: &i32 = num.&;
  let val: i32 = r.^;           // Read through the reference
  ```
- **Field access auto-dereferences:** `r.field` on a reference (`&T`, `&uniq T`, also nested `&&T`) is the same as `r.^.field`. Assigning through `&T` is rejected; `&uniq T` is required:
  ```qw
  fun move_right(p: &uniq Point) {
    p.x = p.x + 1.0;            // same as p.^.x = p.^.x + 1.0
  }
  ```
  Raw pointers are **not** auto-dereferenced; use `p.^.field` inside `unsafe`.

### Ownership, moves and `Drop`
- A value has one owner. Using a value whose type is not `Copy` moves it, and the place it was in cannot be read again (`E0071`) until it is given a new value. A field, a tuple field and an array element at a constant index are moved on their own; the rest stays usable.
- `Copy` can be implemented only if every field is `Copy` (`E0016`) and the type has no `Drop` impl (`E0074`).
- A value cannot be moved out of a reference (`E007b`), a global (`E009f`), an array element whose index is known only at run time (`E009e`), or a type with a `Drop` impl.
- A local is dropped at the end of its block, the last one first: its `Drop` impl runs, then its fields in the order they are declared. Parts that were moved away are left out, also when they were moved on some paths only.
- Assigning drops the old value of the place: a local, a field, an element, a global, or what a reference points at. **Not** through a raw pointer, whose target may not hold a value yet.
- A temporary lives until the end of its statement, or of the condition of an `if` or `while`. In `let r = f().&;` it lives as long as `r`.
- `drop(self)` takes its value, so `x.drop()` drops `x` there and only there.

### Address Spaces (`&:S T`, `^:S T`)
- A reference or pointer may name the address space it points into: `&:1 i32`, `^:0 mut f32`. The space is a `u16` constant. On CPU targets there are no address spaces; a written one is ignored with a warning.
- On SPIR-V every reference has a space. `x.&` takes the space of the place `x` names: a local or temporary is `Function`, a global `Private`, and a path through a reference (`r.^`, `r.field`, `a[i]`) stays in that reference's space.
- **Hidden spaces.** In a function or method signature, a reference written without a space is a hidden generic parameter. Each call fixes it from its argument and calls the instance for that space, so code written for the CPU runs on the GPU unchanged:
  ```qw
  fun read(p: &i32) -> i32 { p.^ }

  var G: i32 = 7;

  ![compute]
  pub fun cs_main() {
    var x = 5;
    let a = read(x.&);          // instance for Function
    let b = read(G.&);          // instance for Private
  }
  ```
- An unwritten space in the return type takes the space of `&self`, or else of the only reference among the inputs; with none or several, it must be written (E002d).
- The space must be written (E002d) in struct fields, globals, function types, entry points and `![C]` functions. Trait method signatures leave it open; each impl's method is instantiated for the spaces it is called with.
- SPIR-V's logical addressing does not let a function return a reference. A reference into space 5 (`PhysicalStorageBuffer`) is an address, so a function may return it.
- **`Deref`.** On a type that is not a reference or raw pointer, `x.^` goes through `core::ops::Deref`. Where it is read it takes the impl of `Deref(&self)`; where it is written (`x.^ = v`, `x.^.f = v`, `x.^.&uniq`) it takes that of `Deref(&uniq self)`, which needs a mutable place. `x[i]` does the same through `Index`. See "Receivers" in §6 for how a type gives them.

### Raw Pointers (`^T`, `^mut T`)
- **`^T`**: Constant raw pointer.
- **`^mut T`**: Mutable raw pointer.
- Raw pointers are obtained by casting (see §8) and dereferenced with postfix `.^`. Both require `unsafe`:
  ```qw
  var num: i32 = 100;
  let p: ^i32 = unsafe { num.& as ^i32 };
  let val: i32 = unsafe { p.^ };
  ```
- **`volatile { ... }`**: Every load and store through a pointer or reference inside the block (`p.^`, `p.^.field`, `p.^[i]`) is volatile: it happens once, in order, and is not optimized away. Locals are not affected, nor are the functions the block calls. The block has the value of its last expression and does not replace `unsafe`. Not available in shaders.
  ```qw
  let status = unsafe { volatile { reg.^ } };
  ```

---

## 5. Sequences, Arrays & Vectors

| Syntax | Category | Description | Memory Representation |
| :--- | :--- | :--- | :--- |
| **`[T]`** | Slice | Dynamically-sized slice view | Fat Pointer: `{ ptr: ^T, len: usize }` |
| **`[T; N]`** | Fixed Array | Contiguous array of `N` elements | Inlined array of `N * sizeof(T)` bytes |
| **`[T * N]`** | SIMD Vector | Fixed SIMD vector of `N` lanes | Hardware vector register (`<N x T>`) |
| **`[T *]`** | Scalable Vector | Architecture-scalable vector | Scalable vector register (`<vscale x N x T>`) |

Every `let` / `var` requires an initializer (`E000b`); there are no uninitialized variables.

```qw
// Fixed-size array initialized with propagate syntax `[value; N]`:
var buffer: [u8; 1024] = [0_u8; 1024];

// Repeating a pattern: [1, 2, 1, 2]
let pattern: [i32; 4] = [1, 2; 2];

// The same literals fill a SIMD vector where one is expected:
let v: [i32 * 2] = [0, 0];
let w: [f32 * 8] = [1.0; 8];
```

`[x; N]` evaluates `x` once, also when `N` is 0, and copies it. For `N` other than 1 the type of `x` must therefore be `Copy` (`E0094`); write the elements out (`[a, b]`) otherwise. `N` is a constant, which may be a value parameter: `[x; N]` in a `generic<T; N: usize>` block is a `[T; N]`.

An index past the end of an array or slice stops the program. If the index is a constant and the length is known, it is an error (`E00a1`) instead. Inside `unsafe`, behind a raw pointer and in shaders there is no run-time check.

A reference to an array becomes one to a slice where a slice is expected: `&[T; N]` is taken for `&[T]`, `&uniq [T; N]` for `&uniq [T]`. An array also has the methods of its slice (`a.len()`).

`a[1..3]` is the part of an array or slice from index 1 up to but not including 3, a place of type `[T]`: `a[1..3].&` is a `&[T]`, `a[1..3].&uniq` a `&uniq [T]`. A part that does not lie inside stops the program. Two literals there are of type `usize`.

A `[...]` literal takes its type from its target: a variable's type, a parameter, a field, a return type, an operand. It is a `[T * N]` vector if the target is one, otherwise a `[T; N]` array. This holds for the literal only: `let a = [1, 2];` is an array, and an array is never converted to a vector (`E000c`; use `[T * N]::from_array`).

### GPU vectors and matrices (`core::gpu`)

`vec2`..`vec4` and `mat2`..`mat4` are ordinary generic structs in `core::gpu` (`generic<T = f32>`, so a bare `vec3` is `vec3<f32>`), bound to `type::vecN` / `type::matN`. A `vecN` has `N` fields of one scalar type (`x y z w`); a `matN` has `N` `vecN` columns (`c0`..). Their instances lower to a hardware vector `<N x T>` and to `N` column vectors, so `vec3<f32>` takes 16 bytes and `mat3<f32>` 48. The aliases `dvecN`, `ivecN`, `uvecN`, `bvecN` and `dmatN` name the other element types. `[T * N]` gains none of this.

```qw
use core::gpu::*;

let n = vec3::new(0.0, 1.0, 0.0);
let v = 2.0 * vec3::splat(1.0) + n;      // operators through core::ops impls
let m = mat3::new(n, n, n);
let p = m * v;                           // fn::mat::mul_vec
let l = v.reflect(n).normalize().dot(n);
var c = vec4::new(1.0, 0.5, 0.25, 1.0);
c.:rg = c.:gr;                           // swizzle properties: xyzw, rgba, stpq
```

Swizzles are generated properties (`libs/core/gen/swizzle.py`); those without a repeated component can be assigned. On GPU shader targets (`cfg(arch = "gpu")`: SPIR-V and HLSL SM 6.6), the column index `m[i]` and `matN::identity()` are not declared (shader modules do not include `core`'s non-generic bodies, and SPIR-V cannot return references); use `m.c0` ….

### Shader entry points and the pipeline interface
A `![vertex]`, `![fragment]` or `![compute]` function is an entry point. It is an ordinary function: its parameters are the values the pipeline passes in, and its result is what it passes on. Each parameter carries one pipeline attribute, written before its name. A single result carries its attribute on the return type. Several results are the fields of a returned struct, each with its own attribute.

```qw
use core::gpu::*;

![layout: std430]
struct Params { pub tint: vec4; pub scale: f32; }

struct VsOut {
  ![builtin: position, invariant] pub pos: vec4;
  ![loc = 0] pub uv: vec2;
  ![loc = 1, flat] pub id: u32;
}

![vertex]
pub fun vs_main(![builtin: vertex_index] vid: u32, ![push_constant] p: Params) -> VsOut { … }

![fragment]
pub fun fs_main(![loc = 0] uv: vec2, ![loc = 1, flat] id: u32) -> ![loc = 0] vec4 { … }

![compute(64, 1, 1)]                     // workgroup size; missing sizes are 1
pub fun cs_main(![builtin: global_invocation_id] gid: uvec3) { … }
```

- **Attributes.**
  - `loc = N`: a user value. It is a scalar or vector of integers or floats, not `bool`. An integer fragment input needs `flat`.
  - `builtin: name`: one of `position`, `point_size`, `vertex_index`, `instance_index`, `frag_coord`, `front_facing`, `frag_depth`, `sample_index`, `global_invocation_id`, `local_invocation_id`, `local_invocation_index`, `workgroup_id`, `num_workgroups`. Each built-in has a fixed type and belongs to one stage, as an input or an output.
  - `push_constant`: a struct.
  - Modifiers: `flat`, `no_perspective` and `invariant`.
  - `group = G, binding = B`: a buffer, taken by reference. Without a written space, `&T` (not a slice) is a uniform buffer (std140), and `&uniq T`, `&[T]` and `&uniq [T]` are storage buffers (std430); a shared reference is read-only. A slice is the buffer's runtime array, and `.len()` is its length.
- **Errors.** A location, built-in or push constant may appear once among the inputs and once among the outputs. Diagnostics: E0063–E0068 for the attributes themselves, E006a–E006d for the rules above.
- **Struct layout.** `![layout: scalar | std430 | std140]` and `![matrix: row_major | column_major]` on a struct set the layout it has in memory shared with the host. A nested struct without its own rule takes the rule of the struct around it, and a push constant without one is std430. The CPU layout of the struct is not affected.
- **Stage functions (`core::gpu`, GPU targets: SPIR-V & HLSL).**
  - Built-in inputs: `vertex_id()`, `instance_id()`, `frag_coord()`, `front_facing()`, `global_invocation_id()`, `local_invocation_id()`, `local_invocation_index()`, `workgroup_id()`, `num_workgroups()`.
  - `discard()`.
  - The derivatives `fwidth()`, `dpdx()` and `dpdy()` on `f32` and on `vecN<f32>`.

  A call is rejected (E0069) when an entry point of another stage reaches it.
- **Textures (`core::gpu`, GPU targets: SPIR-V & HLSL).**
  - Types: `Texture2D`, `TextureCube`, `Sampler`, and the storage image `RWTexture2D<F>` with a format `F` from `core::gpu::format` (`rgba8`, `rgba8_snorm`, `rgba16f`, `rgba32f`, `r32f`, `r32ui`, `r32i`; E006e otherwise).
  - A `![group, binding]` parameter takes one by value, or an array of them by reference (`&[Texture2D]`, `&[Texture2D; 4]`). A runtime array has no `.len()`.
  - Index an array with a value that differs between invocations through `i.nonuniform()` (on `u32`, `i32`, `usize`).
  - Methods: `sample`, `sample_lod`, `sample_lod_offset` (constant offset), `sample_grad`, `sample_cmp`, `gather` (constant component), `fetch` and `size`; `load`, `store` and `size` on storage images. `sample` and `sample_cmp` belong to fragment shaders (E0069).
  - A local holding a texture is set once.
- **Compute shaders.**
  - Workgroup memory is a module `![workgroup] var` without a value.
  - `barrier()` waits for the workgroup and makes its writes to workgroup memory visible; `storage_barrier()` does so for buffers too. Both are compute-only, like workgroup memory (`E0069`).
  - `u32` and `i32` places have atomic methods: `atomic_load`, `atomic_store`, `atomic_add`, `atomic_sub`, `atomic_min`, `atomic_max`, `atomic_and`, `atomic_or`, `atomic_xor`, `atomic_exchange`, and `atomic_compare_exchange(expected, new)`. All but load and store give the old value.
  - Subgroup operations:
    - `subgroup_size()`, `subgroup_invocation_id()` and `subgroup_elect()`;
    - `x.subgroup_add/min/max/broadcast_first/shuffle(id)` on `u32`, `i32` and `f32`;
    - `b.subgroup_all/any()` on `bool`.
- **Methods on places reached through traits.** When a method takes `&uniq self` and its receiver was read through `Index` or `Deref` (`buf[i].atomic_add(1)`, `p.^.count.bump()`), the receiver is built again through the `&uniq self` impl.
- **Helper functions.** A function that takes or returns a reference to a uniform or storage buffer is inlined into each call on SPIR-V, which cannot pass such a pointer to a call; it must not call itself.
- **Buffer device addresses.** `core::gpu::BufPtr<T>` is a `u64` device address seen as a pointer to `T` in space 5: `BufPtr::<T>::from_addr(a)`, `p.addr()`, `p.^` through `Deref`, and `p[i]` on a `BufPtr<[T]>`. It is plain QW over `^:5 mut T`. Accesses through it state their alignment, and the module uses the `PhysicalStorageBuffer64` addressing model. A pointer in another space cannot be made from an integer.

---

## 6. Generics

Generic items are declared inside a `generic<...> { ... }` block. Every item in the block can use the block's type parameters:

```qw
generic<T> {
  pub struct Pair {
    pub a: T;
    pub b: T;
  }
}
```

Type arguments are written differently depending on position:

- **Type position:** plain angle brackets, `Pair<i32>`.
- **Expression position:** turbofish `::<...>`, e.g. `Pair::<i32> { a: 1, b: 2 }` or `core::size_of::<Pair<i64>>()`. Without `::`, `name<T>` parses as a comparison and is rejected with `E0033`.
- **In a call** they may be left out when the arguments give them: `max(a, 5)` is `max::<u8>(a, 5)` for a `u8`. A number takes the type the other arguments give, else `i32` or `f32`. A parameter no argument mentions has to be written, unless it has a default (`E0033`).

```qw
let p: Pair<i64> = Pair::<i64> { a: 3, b: 4 };
```

Functions are made generic the same way; each distinct set of type arguments produces a separate, fully specialized copy (monomorphization):

```qw
generic<T> {
  pub fun first(p: &Pair<T>) -> &T { ret p.a.&; }
  pub fun elem_size(p: &Pair<T>) -> usize { ret core::size_of::<T>(); }
}

let a: i64 = first::<i64>(p.&).^;
let s: usize = core::size_of::<Pair<i64>>();
```

- **Items of the same `generic` block** already use the block's parameters: call them without type arguments (`pass(x)`, not `pass::<T>(x)`, which is rejected with `E0034`). Recursion works the same way (`count(n - 1)`).
- **Other generics** are called with explicit arguments, which may use the block's parameters: `id::<T>(x)`.
- **Across crates:** generic functions of a dependency are instantiated in the crate that uses them.
- **Default type arguments:** a type parameter can have a default, `generic<T = f32>`. Parameters with defaults come last (`E0039`), and a default may use earlier parameters only (`generic<A, B = A>`; otherwise `E003a`). Value parameters (`N: usize`) cannot have defaults (`E003b`). Missing trailing arguments are filled from the defaults, so `Pair` and `Pair<f32>` are the same type, and `size()` means `size::<f32>()` when every parameter has a default. Inside the generic block, bare names keep meaning the block's own parameters (`Box` is `Box<T>`), except in the header of an `impl`. Defaults work across crates.

```qw
generic<T = f32> {
  pub struct Vec2 { pub x: T; pub y: T; }
}

generic<A, B = A> {
  pub struct Two { pub a: A; pub b: B; }
}

let v: Vec2 = Vec2 { x: 1.0, y: 2.0 };   // Vec2<f32>
let t = Two::<i16> { a: 1, b: 2 };       // Two<i16, i16>
```

- **Generic impls:** an `impl` written in a `generic` block is generic over the block's parameters. Its type is a pattern: a generic with the parameters as arguments (`impl Box<T>`, `impl Arr<T, N>`), or a type built from them (`impl [T]`). The arguments are always written, also for a type of the same block: `impl Box` is rejected with `E0033`. A method call on a value whose type fits the pattern fixes the arguments and calls that instance, and so does a call through the type, `Box::<i32>::new(1)`; trait impls work the same way, operators included. Generic impls of a dependency are instantiated in the crate that uses them.

```qw
generic<T> reqs T: Copy {
  impl [T] {
    pub fun first(&self) -> T { ret self[0]; }
  }
}

let b: u8 = "abc".as_bytes().first();   // the instance for `[u8]`
```

### Requirements (`reqs`)

`reqs` names the traits the arguments of a block must implement. Without a requirement a body may only move a `T`, store it, take references to it, and use `core::size_of::<T>()` / `core::align_of::<T>()`.

```qw
use core::ops::Add;

pub trait Area { fun area(&self) -> i32; }

generic<T> reqs T: Area {
  pub fun twice(shape: &T) -> i32 { shape.area() * 2 }
}

generic<T> reqs T: Add(self, T) -> T {
  pub fun sum(a: T, b: T) -> T { a + b }
}
```

- **Several:** `reqs T: A + B, U: A`. A requirement may use the block's parameters (`reqs T: Conv<U>`). An unknown parameter is `E0006`, and what is required must be a trait.
- **In the body:** the methods, static functions (`T::make()`) and operators of the required traits and of their super-traits. A method two required traits have is ambiguous (`E0021`).
- **Associated types:** `T: Add<T>` says nothing of what `a + b` is, which is then `T::Output`, a type of its own. `T: Add(self, T) -> T` also requires `Output` to be `T`.
- **Naming one:** `T::Out` is the associated type `Out` of the trait `T` is required to implement, and `Point::Out` that of the type `Point`. If more than one of the traits has the name, it is an error (`E00a3`).
- **Borrows:** an associated type is the same for every borrow of `self`, so what `next(&uniq self) -> ?Item` returns borrows nothing of the iterator: items may be kept while it goes on. A method that returns a borrow of `self` there is an error (`E00a4`); what a shared reference or raw pointer in `self` points at may be returned. In a trait open in its receiver the associated types belong to the receiver, and may borrow it.
- **Signature form:** `Trait(receiver, Args) -> Ret` names a trait with one method by the signature of that method. It gives the trait's type arguments and the associated types in what the method returns (`Iterator(&uniq self) -> ?i32` gives `Item`); without `-> Ret` that type stays open. The receiver is always written when the method has one (`E0099`). It repeats the one the trait declares (`E0088` if it differs; a `&?uniq self` method is named with `&`, `&uniq` or `&?uniq`), or chooses it when the trait leaves it open, as below.
- **At the use:** arguments that do not meet a requirement are rejected where they are written (`E0016`), also inside another generic, whose own `reqs` must promise the same.
- **On an `impl`:** the impl exists only for the arguments that meet its block's requirements: with `generic<T> reqs T: Copy { impl Box<T>: Copy {} }`, `Box<i32>` is `Copy` and `Box<File>` is not. `?T`, `<T ! E>` and `Range<T>` are `Copy` this way.
- **Copying:** a `T` is moved unless `reqs T: Copy`. Returning a field of `&self` by value or using a parameter twice needs it (`E007b`, `E0071`).

### Receivers (`generic<self>`)

A trait whose block has `self` as its first parameter leaves the receiver to each impl. `core::ops` declares `Add` to `Shr`, `Neg`, `Not`, `Deref` and `Index` this way:

```qw
generic<self, Rhs> {
  pub trait Add {
    type Output;
    fun add(self, rhs: Rhs) -> Output;
  }
}

impl Big: Add(self, Big) {          // `a + b` uses `a` up
  type Output = Self;
  fun add(self, o: Big) -> Output { ... }
}

impl Big: Add(&self, Big) {         // `a.& + b` borrows it
  type Output = Self;
  fun add(&self, o: Big) -> Output { ... }
}

impl Grid: Index(&self, usize) {
  type Output = &i32;
  fun index(&self, i: usize) -> &i32 { self.cells[i].& }
}

impl Grid: Index(&uniq self, usize) {
  type Output = &uniq i32;
  fun index(&uniq self, i: usize) -> &uniq i32 { self.cells[i].&uniq }
}
```

- **Separate impls:** each receiver has its own body and associated types. `Self` is always the type itself, never the reference. `Output` is the whole of what the method returns, so `Index(&self, usize)` gives `&T`. `impl T: Add<U>` and `T: Add<U>` mean `Add(self, U)`.
- **Which one an operator takes:** `a + b` takes `self`, then `&self`, then `&uniq self`. A place that is read (`a[i]`, `a.^`) takes `&self`, then `&uniq self`, then `self`; one that is written takes only `&uniq self`. If `Output` is a reference, `a[i]` and `a.^` name the place it refers to.
- **References:** `&T: Add(self, U)` holds when `T: Add(&self, U)` does, as they are the same method. So an impl is never for a reference (`E0095`): `impl [T]` with `&self`, not `impl &[T]`. `[T]`, `str` and `dyn Trait` have no size and cannot be taken as `self` (`E009a`).
- **The trait:** such a block holds only traits (`E0098`), each with exactly one method (`E0097`), whose receiver is written `self` (`E0096`). An impl cannot choose `&?uniq self` (`E0088`); that stays for methods of the type itself.

A generic body follows the ownership rules of any other: it is checked as written, once, and its values are dropped. A `Drop` impl in a `generic` block runs for every instance. What depends on the argument, as a `![linear]` value that is never consumed, is reported for the instance.

**Counts** of arrays and vectors compare as sums and products of value parameters: `[T; N * 2]`, `[T; N + N]` and the type of `[a, b; N]` are one type.

---

## 7. Wrapper Types: Option & Error Propagation

Both are ordinary generic `variant`s of `core::option`, bound with `![lang]`; the compiler knows them only through `type::Option`, `type::Result` and the `case::` keys of their cases.

```qw
generic<T> {
  ![lang = "type::Option"]
  pub variant Option { ![lang = "case::none"] None, ![lang = "case::some"] Some(T) }
}
generic<T, E> {
  ![lang = "type::Result"]
  pub variant Result { ![lang = "case::ok"] Ok(T), ![lang = "case::err"] Err(E) }
}
```

- **Option Type (`?T`):** `Option<T>`, an optional value:
  ```qw
  fun find_item(id: i32) -> ?Item;
  ```
- **Result Type (`<T ! E>`):** `Result<T, E>`, a value or an error:
  ```qw
  fun read_file(path: [u8]) -> <[u8] ! io::Error>;
  ```
- **Implicit options:** an `if` without `else` that has a value, and a loop left both with and without a value, are `?T`; the value is wrapped as `Some`, the missing one is `None`. A named parameter of type `?T` takes a `T` the same way.
- **Operators** (on any variant whose cases are bound to the `case::` keys):
  - **`?` (Try / Propagate):** if the value is the absent case (`case::none` / `case::err`), returns the same-keyed case of the function's return type (`E005b` if it has none, or if their values differ); otherwise it is the present value.
  - **`!!` (Force Unwrap):** the present value; traps if absent.
  - A type without a present case cannot use either (`E005a`).
- **Methods** (`libs/core/src/option.qw`): `Option` has `is_some`, `is_none` and `unwrap_or`; `Result` has `is_ok`, `is_err`, `unwrap_or`, `ok` (`?T`) and `err` (`?E`).
- **Layout:** `?&T` and `?NonNull<T>` are one pointer, `?NonZero<T>` is as large as `T`, `?bool` and `?Enum` one byte, `<i32 !!>` four bytes (an uninhabited case takes no room).

### Ranges and iterators (`core::iter`)

- `start..end` is a `Range<T>` (`type::Range`, a generic struct of `start` and `end`); both ends have one type, and two literals make a range of `i32` (or `f32`). `..=` is not supported yet (`E005f`).
- `for pattern in value { ... }` walks any value whose type implements `trait::Iterator` (`fun next(&uniq self) -> ?Item`), binding each item to the pattern; otherwise `E0016`. Its block has no value, and `break` and `continue` work as in `while`.
- A value that is no iterator is asked for one with `into_iter` of `trait::IntoIterator`, a trait open in its receiver. `core` implements it for references to arrays and slices: `for x in a.&` gives a `&T` for each element, `for x in a.&uniq` a `&uniq T`. An array itself is not walked, only a reference to it.
- `Range<T>` implements `Iterator` for every integer type.

---

## 8. Type Conversions & Casting (`as`)

Explicit type conversions are performed via the `as` operator:

```qw
let small: i16 = 500;
let wide: i64 = small as i64;         // Scalar integer extension

let raw_ptr: ^u8 = alloc(...) as ^u8; // Pointer type reinterpretation

// Interface upcasting (constructs a Fat Pointer):
let circle = Circle { radius: 10.0 };
let drawable: &Drawable = circle.& as &Drawable;
```

A cast between numbers never fails. An integer keeps the low bits of its value; a negative one, also of an `enum`, is sign-extended to a wider type. A float becomes an integer by dropping its fraction; on the CPU a value past the end of the integer type gives that end, and NaN gives 0.

Pointer and reference casts (all require `unsafe`):

| From | To | Notes |
| :--- | :--- | :--- |
| `&T` | `^T` | Same pointee type only. |
| `&T` | `^u8` | Any `T`; byte-pointer reinterpretation. |
| `&T` / `^T` | integer (`usize`, …) | The address as an integer. |
| `^T` | `^U` | Any pointee types. |
| integer | `^T` | Integer to address. |

```qw
let addr: usize = unsafe { player.& as usize };
let bytes: ^u8 = unsafe { player.& as ^u8 };
```

Interface casting verifies at compile time that the source structure implements all required methods and properties of the destination interface, constructing the proper VMT pointer in the emitted MIR.
