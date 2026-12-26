# The error codes

What `qw explain` says. Each code has a section with a text and, if it can be shown in a few lines, code
that gives the error; the word after `qw` is the target it is for. A test of `qwc_cli` checks both.

## E0001

Two attributes of the item ask for opposite things. Keep only one of them.

```qw
![C]
![mangling: qw]
fun f();
```

## E0002

`::` names something in a module or type, not in a value. Write the type name before `::`, or call a method with `.`; its type arguments go after the name, `s.get::<i32>()`.

```qw
struct S { x: i32; }
fun f(s: S) { s.x::new; }
```

## E0003

The compiler has no attribute of this name.

```qw
![fast]
fun f() {}
```

## E0004

The number does not fit the integer type, or its digits do not belong to its base.

```qw
fun f() -> u8 { 300 }
```

## E0005

`mod name;` loads `name.qw` or `name/mod.qw` from the folder of the module it stands in, and neither exists.

```qw
mod missing;
```

## E0006

Nothing of this name is visible here. Check the spelling, bring the name in with `use`, or write its whole path.

```qw
fun f() -> i32 { total }
```

## E0007

The module or type exists, but has nothing of this name.

```qw
trait Shape { type Unit; }
generic<T> reqs T: Shape { fun f(x: T::Size) {} }
```

## E0008

All branches of an `if`, `match` or loop that gives a value must give the same type.

```qw
fun f(a: bool) { let x = if a { 1 } else { true }; }
```

## E0009

A `let` variable, a parameter and what is behind a `&` reference cannot change. Declare the variable with `var`, or take a `&uniq` reference.

```qw
fun f() { let x = 1; x = 2; }
```

## E000a

Only a place can be assigned to: a variable, a field, an element or what a reference points to. The result of a call or an operator is not a place.

```qw
fun f() { 1 + 2 = 3; }
```

## E000b

A local variable gets its value where it is declared.

```qw
fun f() { let x: i32; }
```

## E000c

The value has another type than the one expected here. Convert it with `as`, or change one of the types.

```qw
fun f() { let a: i32 = 1.0; }
```

## E000d

`[T]`, `str` and `dyn Trait` have no size known to the compiler, so a variable, field or element cannot hold one. Hold a reference to it: `&[T]`.

```qw
struct S { name: str; }
```

## E000e

This type is used only by the compiler; no variable can hold a value of it.

## E000f

The call gives another number of arguments than the function takes, or the wrong number of type arguments.

```qw
fun add(a: i32, b: i32) -> i32 { a + b }
fun f() -> i32 { add(1) }
```

## E0010

`Name { field: value }` makes a value of a struct, so `Name` must be a struct type.

```qw
enum Color { Red, Green }
fun f() { let c = Color { x: 1 }; }
```

## E0011

Each field gets its value once.

```qw
struct S { x: i32; }
fun f() { let s = S { x: 1, x: 2 }; }
```

## E0012

The type has no field or method of this name. If a trait has the method, the type must implement it, and the trait must be in scope.

```qw
struct S { x: i32; }
fun f(s: S) -> i32 { s.y }
```

## E0013

Every field needs a value.

```qw
struct S { x: i32; y: i32; }
fun f() { let s = S { x: 1 }; }
```

## E0014

The impl leaves out a method or type of the trait that has no default.

```qw
trait Area { fun area(&self) -> i32; }
struct S { x: i32; }
impl S: Area {}
```

## E0015

An impl of a trait holds only what the trait declares. Put other methods into an impl of the type itself.

```qw
trait Area { fun area(&self) -> i32; }
struct S { x: i32; }
impl S: Area {
	fun area(&self) -> i32 { self.x }
	fun twice(&self) -> i32 { self.x * 2 }
}
```

## E0016

An operator, a loop, a conversion or a `reqs` list needs a trait that the type does not implement.

```qw
struct S { x: i32; }
fun f(a: S, b: S) -> S { a + b }
```

## E0017

`as` converts between numbers, from `enum`, `bool` and `char` to integers, between pointers, and from `&T` to `&dyn Trait`. Other conversions are functions, such as those of `core::convert::From`.

```qw
struct S { x: i32; }
fun f(s: S) -> i32 { s as i32 }
```

## E0018

`Self` is the type of the impl or trait around it, so it has no meaning elsewhere.

```qw
fun f(x: Self) {}
```

## E0019

Only a function of an `impl` or `trait` has a receiver.

```qw
fun f(&self) {}
```

## E001a

The same attribute stands twice on one item.

```qw
![C]
![C]
fun f();
```

## E001b

The function with `![entry]` starts the program, so it must be `pub`.

```qw
![entry]
fun main() {}
```

## E001c

The method does not have the signature the trait gives it: its receiver, its parameters and its result must be the same.

```qw
trait Area { fun area(&self) -> i32; }
struct S { x: i32; }
impl S: Area { fun area() -> i32 { 1 } }
```

## E001d

The function has no receiver, so it is called on the type: `Type::name()`.

```qw
struct S { x: i32; }
impl S { pub fun new() -> S { S { x: 1 } } }
fun f(s: S) -> S { s.new() }
```

## E001e

This code never runs, because the code before it always leaves the block. It is a warning.

```qw
fun f() -> i32 {
	ret 1;
	2
}
```

## E001f

An associated type of an impl says which type it is: `type Output = i32;`.

```qw
trait Get { type Out; fun get(&self) -> Out; }
struct S { x: i32; }
impl S: Get { type Out; fun get(&self) -> i32 { 1 } }
```

## E0020

A method of an impl needs a body.

```qw
struct S { x: i32; }
impl S { fun f(&self); }
```

## E0021

More than one method fits the call. Name the trait or the types that you mean.

```qw
trait A { fun f(&self); }
trait B { fun f(&self); }
generic<T> reqs T: A + B { fun g(x: &T) { x.f(); } }
```

## E0022

The text of the number is not a floating-point value.

## E0023

A number may end in the name of its type, such as `5_u8` or `1.5_f32`; no number type has this name.

```qw
fun f() { let x = 5_q8; }
```

## E0024

A `char` literal holds exactly one character. Text stands between double quotes.

```qw
fun f() { let c = 'ab'; }
```

## E0025

`ret` leaves a function, and there is none around it.

```qw
let X: i32 = { ret 1; };
```

## E0026

`continue` starts the next round of a loop, and there is no loop around it.

```qw
fun f() { continue; }
```

## E0027

`break` leaves a loop, and there is no loop around it.

```qw
fun f() { break; }
```

## E0028

The length of an array, an argument of a generic and the value of an `enum` case must be known when compiling: numbers, operators and `let` globals, but no calls of ordinary functions.

```qw
fun len() -> usize { 3 }
fun f(a: [i32; len()]) {}
```

## E0029

The value of a global must be known when compiling. A `variant` value can be one if at most one of its cases carries data, as in `?T`.

```qw
fun one() -> i32 { 1 }
let X: i32 = one();
```

## E002a

The operation can break the rules of memory, so it stands in an `unsafe` block: reading a `^T` pointer, pointer casts and calls of some functions.

```qw
fun f(p: ^i32) -> i32 { p.^ }
```

## E002b

The type is not generic, so it takes no arguments.

## E002c

`Self` and `crate` stand only at the start of a path.

## E002d

On a GPU, memory is divided into address spaces, and a struct cannot leave open in which one its reference points. Write it: `&:5 T`.

```qw spirv64-unknown-vulkan
struct S { x: &f32; }
```

## E002e

Only GPU targets have address spaces; here the address space of a reference is ignored. It is a warning.

```qw
fun f(x: &:1 i32) {}
```

## E002f

The target has no address space of this number.

## E0030

Hardware has no variables that change. Use `let`.

```qw circt
pub fun f(x: i32) -> i32 { var y = x; y }
```

## E0031

Hardware has no memory addresses, so there are no pointers and references. Pass the value itself.

```qw circt
pub fun f(x: &i32) -> i32 { x.^ }
```

## E0032

The target has no floating-point numbers.

```qw circt
pub fun f() { let x = 1.5; }
```

## E0033

The generic type is used without its arguments, and they do not follow from anything around it. Write them: `Vec<i32>` in a type, `Vec::<i32>` in an expression.

```qw
generic<T> { struct Box { v: T; } }
fun f(b: Box) {}
```

## E0034

The function or type has no generic parameters.

```qw
fun f() {}
fun g() { f::<i32>(); }
```

## E0035

A GPU or hardware target has no call stack, so a function cannot call itself, directly or through others. Use a loop.

```qw spirv64-unknown-vulkan
fun f(x: i32) -> i32 { if x == 0 { 0 } else { f(x - 1) } }
```

## E0036

On this target a type cannot refer to itself, not even through a pointer.

## E0037

On a GPU a reference must always name the same place, so a variable that changes cannot hold one. Use `let`.

```qw spirv64-unknown-vulkan
fun f(x: i32) { var r = x.&; }
```

## E0038

A GPU has no references to references.

```qw spirv64-unknown-vulkan
fun f(x: &i32) { let r = x.&; }
```

## E0039

Arguments are given from left to right, so parameters with a default come last.

```qw
generic<T = i32, U> { struct S { a: T; b: U; } }
```

## E003a

A default can name only the parameters before it.

```qw
generic<T = U, U = i32> { struct S { a: T; b: U; } }
```

## E003b

Only type parameters have defaults, not values such as `N: usize`.

```qw
generic<N = i32: usize> { struct S { a: i32; } }
```

## E003c

The generic takes fewer or more arguments than given.

```qw
generic<T, U = i32> { struct S { a: T; b: U; } }
fun f(s: S<i32, i32, i32>) {}
```

## E003d

`![lang]` binds an item to one the compiler knows; there is none of this name.

```qw
![lang = "type::nope"]
struct S { x: i32; }
```

## E003e

`core` binds this item already, and it can be bound only once.

```qw
![lang = "type::i32"]
struct S { x: i32; }
```

## E003f

The item is of another sort than the one the name stands for.

```qw
![lang = "trait::Add"]
struct S { x: i32; }
```

## E0040

Write the name between quotes: `![lang = "type::i32"]`.

```qw
![lang = 5]
struct S { x: i32; }
```

## E0041

`using Name = Type;` gives a type another name, so it needs the type.

```qw
using Id;
```

## E0042

Only types built into the compiler can be declared by `using` without a type; the item of this name is a struct, trait or enum.

```qw
![lang = "type::Ordering"]
using O;
```

## E0043

The compiler needs an item that `core` does not declare. The `core` library and the compiler are of different versions.

## E0044

The operation has no body that could be called here. Use the operator or method that is bound to it.

## E0045

A function without a body is declared elsewhere: `![C]` for one of a C library, `![lang]` for one the compiler knows. Any other needs a body.

```qw
fun f(x: i32);
```

## E0046

Name the traits: `![derive(PartialEq, Copy)]`.

```qw
![derive]
enum C { A, B }
```

## E0047

`derive` binds the methods of a trait to operations of the processor, so it works only on types that have them: numbers, `bool`, `char`, raw pointers, enums, flags and structs. Implement the trait for other types. A trait without methods, such as `Copy`, can be derived for any type.

```qw
use core::cmp::PartialEq;
![derive(PartialEq)]
variant V { A, B(i32) }
```

## E0048

The type has no built-in operation for a method of the trait.

```qw
use core::ops::*;
![derive(Neg)]
enum C { A, B }
```

## E0049

Parameters given by name (`?name`) come after the others.

```qw
fun f(?a: i32, b: i32) {}
```

## E004a

The function has no parameter `?name` of this name.

```qw
fun f(a: i32, ?b: i32) {}
fun g() { f(1, b: 2, d: 3); }
```

## E004b

Each named argument is given once.

```qw
fun f(a: i32, ?b: i32) {}
fun g() { f(1, b: 2, b: 3); }
```

## E004c

A named argument may be left out only if its type is `?T`; it is `None` then.

```qw
fun f(a: i32, ?b: i32) {}
fun g() { f(1); }
```

## E004d

The parameter is declared as `?name`, so the call names it.

```qw
fun f(a: i32, ?b: i32) {}
fun g() { f(1, 2); }
```

## E004e

Arguments without a name come first.

```qw
fun f(a: i32, ?b: i32) {}
fun g() { f(b: 2, 1); }
```

## E004f

A property has a `get` and a `set`, nothing else.

```qw
struct S { v: i32; }
impl S { prop p: i32 { take(&self) { self.v } } }
```

## E0050

A property has at most one `get` and one `set`.

```qw
struct S { v: i32; }
impl S { prop p: i32 { get(&self) { self.v } get(&self) { self.v } } }
```

## E0051

`get` takes the receiver and nothing else.

```qw
struct S { v: i32; }
impl S { prop p: i32 { get(&self, x: i32) { self.v } } }
```

## E0052

`set` takes the receiver and the new value.

```qw
struct S { v: i32; }
impl S { prop p: i32 { set(&uniq self) {} } }
```

## E0053

The type has no property of this name. Fields and methods are reached with `.`, properties with `.:`.

```qw
struct S { v: i32; }
fun f(s: S) -> i32 { s.:v }
```

## E0054

The property has no `set`.

```qw
struct S { v: i32; }
impl S { prop p: i32 { get(&self) { self.v } } }
fun f(s: &uniq S) { s.:p = 1; }
```

## E0055

The property has no `get`.

```qw
struct S { v: i32; }
impl S { prop p: i32 { set(&uniq self, x: i32) { self.v = x; } } }
fun f(s: &S) -> i32 { s.:p }
```

## E0056

A property is a pair of functions, so it has no address and cannot be changed in place. Read it, change the value and assign it.

```qw
struct S { v: i32; }
impl S { prop p: i32 { get(&self) { self.v } set(&uniq self, x: i32) { self.v = x; } } }
fun f(s: &uniq S) { s.:p += 1; }
```

## E0057

`_` stands for a value that is not needed, which only a pattern can say.

```qw
fun f() -> i32 { _ }
```

## E0058

A `match` has an arm for every value. Add the missing cases, or `_` for all others.

```qw
variant V { A, B(i32) }
fun f(v: V) -> i32 { match v { A => 1 } }
```

## E0059

The pattern has one part for each value the case carries; `_` skips one.

```qw
variant V { A, B(i32) }
fun f(v: V) -> i32 { match v { A => 1, B(x, y) => x } }
```

## E005a

`?` and `!!` take the value out of a `?T`, a `<T ! E>` or a variant whose cases are bound the same way.

```qw
variant V { A, B(i32) }
fun f(v: V) -> i32 { v!! }
```

## E005b

`?` returns the missing value or the error to the caller, so the function must return a type with that case.

```qw
fun f(x: ?i32) -> i32 { x? }
```

## E005c

The pattern is for another sort of type: `(a, b)` for tuples, `[a, b]` for arrays, `S { x }` for structs.

```qw
fun f() { let (a, b) = 5; }
```

## E005d

The pattern has another number of parts than the value. `..` skips the rest.

```qw
fun f() { let (a, b) = (1, 2, 3); }
```

## E005e

`..` skips any number of values, so a list can have only one.

```qw
fun f() { let (a, .., b, ..) = (1, 2, 3); }
```

## E005f

The language has this syntax, but the compiler cannot build it yet.

```qw
fun f() {
  var a = 1;
  var b = 2;
  a <- b;
}
```

## E0060

The item is bound to a type whose fields the compiler knows, and has other fields.

## E0061

The vectors and matrices of `core::gpu` hold integers, floats or `bool`.

```qw
use core::gpu::*;
struct S { x: i32; }
fun f(v: vec3<S>) {}
```

## E0062

The operation is not defined for this type.

```qw
use core::gpu::*;
fun f(v: ivec3) { v.normalize(); }
```

## E0063

The attribute has another form than the one written.

```qw
![linear = 1]
struct S { x: i32; }
```

## E0064

There is no pipeline value of this name. They are listed in the type system reference, under shader entry points.

```qw spirv64-unknown-vulkan
![vertex]
pub fun vs(![builtin: vertex] id: u32) {}
```

## E0065

`loc`, `builtin`, `push_constant`, `group` and `binding` say where a value of a shader entry point comes from. Other functions get theirs from the caller.

```qw spirv64-unknown-vulkan
fun f(![loc = 0] x: f32) {}
```

## E0066

A value comes from one place: `loc`, `builtin`, `push_constant`, or `group` together with `binding`.

```qw spirv64-unknown-vulkan
use core::gpu::*;
![fragment]
pub fun fs(![loc = 0, builtin: frag_coord] p: vec4) {}
```

## E0067

The pipeline passes the parameters of an entry point, so each says which value it is.

```qw spirv64-unknown-vulkan
![fragment]
pub fun fs(x: f32) {}
```

## E0068

The result of an entry point goes on to the pipeline, so it says to where: `-> ![loc = 0] vec4`.

```qw spirv64-unknown-vulkan
![fragment]
pub fun fs() -> f32 { 1.0 }
```

## E0069

The function or attribute works only in another stage.

```qw spirv64-unknown-vulkan
![vertex]
pub fun vs() { core::gpu::discard(); }
```

## E006a

Two inputs, or two outputs, name the same place.

```qw spirv64-unknown-vulkan
![fragment]
pub fun fs(![loc = 0] a: f32, ![loc = 0] b: f32) {}
```

## E006b

The type cannot be passed this way: only numbers and vectors go through `loc`, and what a buffer holds has a layout.

```qw spirv64-unknown-vulkan
![fragment]
pub fun fs(![loc = 0] a: bool) {}
```

## E006c

The pipeline has this value only as input or only as output, or only in another stage.

```qw spirv64-unknown-vulkan
![fragment]
pub fun fs(![builtin: vertex_index] id: u32) {}
```

## E006d

The type of a pipeline value is given.

```qw spirv64-unknown-vulkan
![vertex]
pub fun vs(![builtin: vertex_index] id: f32) {}
```

## E006e

The texels of a storage image have one of the formats in `core::gpu::format`.

```qw spirv64-unknown-vulkan
use core::gpu::*;
fun f(t: RWTexture2D<f32>) {}
```

## E006f

A `![workgroup]` variable is shared by the invocations of a workgroup and starts without a value: `![workgroup] var sum: u32;`.

```qw spirv64-unknown-vulkan
![workgroup]
var x: u32 = 1;
```

## E0070

A global gets its value where it is declared; only a `![workgroup]` variable of a shader has none.

```qw
var total: i32;
```

## E0071

A value that is not `Copy` moves when it is passed on, and the old place is empty then. Borrow it with `.&`, or implement `Copy` for its type if a copy of its bits is a value of its own.

```qw
struct S { x: i32; }
fun take(s: S) {}
fun f(s: S) { take(s); take(s); }
```

## E0072

A value of a `![linear]` type must be passed to a function that takes it; it is never dropped by itself.

```qw
![linear]
struct File { fd: i32; }
fun f() { let x = File { fd: 1 }; }
```

## E0073

A `![linear]` value is used up exactly once, so its type can be neither `Copy` nor `Drop`.

```qw
use core::marker::*;
![linear]
struct File { fd: i32; }
impl File: Copy {}
```

## E0074

The copies of a value would all be dropped, so a type is `Copy` or `Drop`, never both.

```qw
use core::marker::*;
use core::ops::*;
struct S { x: i32; }
impl S: Copy {}
impl S: Drop { fun drop(self) {} }
```

## E0075

While a `&uniq` reference is in use, there is no other reference to the same place.

```qw
fun both(a: &i32, b: &uniq i32) {}
fun f() { var x = 1; both(x.&, x.&uniq); }
```

## E0076

While a reference is in use, the value it points to cannot be changed or moved.

```qw
fun f() -> i32 { var x = 1; let r = x.&; x = 2; r.^ }
```

## E0077

A local variable ends with its function, so a reference to it cannot be returned. Return the value.

```qw
fun f() -> &i32 { let x = 1; x.& }
```

## E0078

The result borrows from a parameter that its type does not name: `&@x T` borrows from `x`, `&@(x, y) T` from both.

```qw
fun f(x: &i32, y: &i32) -> &@x i32 { y }
```

## E0079

`@name` in the result names a parameter of the function, and there is none of this name.

```qw
fun f(x: &i32) -> &@y i32 { x }
```

## E007a

The result can borrow only from a parameter that holds a reference.

```qw
fun f(x: &i32, y: bool) -> &@(x, y) i32 { x }
```

## E007b

The value belongs to somebody else, so it cannot be moved out through a reference. Borrow it, or copy it if its type is `Copy`.

```qw
struct S { x: i32; }
fun f(s: &S) -> S { s.^ }
```

## E007c

`drop` needs the whole value, so no part of it can be moved out.

```qw
use core::ops::*;
struct A { x: i32; }
struct S { a: A; }
impl S: Drop { fun drop(self) {} }
fun f(s: S) -> A { s.a }
```

## E007d

A `&` reference only reads. Take a `&uniq` reference to change what it points to.

## E007e

A reference is used after the value it points to has ended. Declare the value before the reference.

```qw
fun f() -> i32 {
	let zero = 0;
	var r = zero.&;
	{ let x = 1; r = x.&; }
	r.^
}
```

## E007f

`&{a, uniq b} T` borrows some fields of a struct; other types have no fields.

```qw
fun f(x: &{a} i32) {}
```

## E0080

Each field stands once in a partial borrow.

```qw
struct S { a: i32; b: i32; }
fun f(s: &{a, uniq a} S) {}
```

## E0081

The function borrowed only some fields, and this is not one of them. Add it to the list.

```qw
struct S { a: i32; b: i32; }
fun f(s: &{a} S) -> i32 { s.b }
```

## E0082

Only some fields are borrowed, so the whole struct cannot be used.

```qw
use core::marker::*;
struct S { a: i32; b: i32; }
impl S: Copy {}
fun f(s: &{a} S) { let t = s.^; }
```

## E0083

A partial borrow can name only the first 64 fields of a struct.

## E0084

`dyn` stands before a trait: `&dyn Draw`.

```qw
struct S { x: i32; }
fun f(s: &dyn S) {}
```

## E0085

A method called through `dyn` takes its receiver by reference, is not generic and does not return `Self`.

```qw
trait Eat { fun eat(self); }
fun f(x: &dyn Eat) {}
```

## E0086

`Trait(&self, i32) -> i32` names a trait by the signature of its method.

```qw
struct S { x: i32; }
fun f(x: &S(i32)) {}
```

## E0087

Only a trait with exactly one method can be named by its signature.

```qw
trait Two { fun a(&self); fun b(&self); }
fun f(x: &dyn Two(&)) {}
```

## E0088

The receiver between the parentheses is not the one the method of the trait has.

```qw
trait Draw { fun draw(&self); }
fun f(x: &uniq dyn Draw(&uniq)) {}
```

## E0089

A `&?uniq` reference is unique where the place allows it, so it needs a `var`, a `&uniq` reference or another `&?uniq`.

```qw
fun f() { let x = 1; let r = x.&?uniq; }
```

## E008a

An integer type is named by its width in bits: `i1` to `i128` and `u1` to `u128`.

```qw
fun f(x: u200) {}
```

## E008b

The ordering selects the instruction, so it is written at the call: `x.load(Ordering::Acquire)`.

```qw
use core::sync::atomic::*;
fun f(x: &Atomic<u32>, o: Ordering) -> u32 { x.load(o) }
```

## E008c

A load, or a failed `compare_exchange`, cannot be `Release` or `AcqRel`; a store cannot be `Acquire` or `AcqRel`; a fence cannot be `Relaxed`.

```qw
use core::sync::atomic::*;
fun f(x: &Atomic<u32>) -> u32 { x.load(Ordering::Release) }
```

## E008d

`NonZero<T>` takes integers, and `Atomic<T>` takes 8- to 64-bit integers, `bool` and raw pointers.

```qw
use core::sync::atomic::*;
fun f(x: &Atomic<f32>) {}
```

## E0090

The size of a scalable vector `[T *]` depends on the processor, so structs, tuples, variants, arrays and globals cannot hold one.

```qw
struct S { v: [i32 *]; }
```

## E0091

The size of a scalable vector is known only when the program runs. `[T *]::lanes()` gives the number of its elements.

```qw
fun f() -> usize { core::size_of::<[i32 *]>() }
```

## E0092

The elements of a vector `[T * N]` or `[T *]` are integers, floats or `bool`.

```qw
struct S { x: i32; }
fun f(v: [S * 4]) {}
```

## E0093

The operation needs other elements: `sqrt` needs floats, operations on bits need integers or `bool`.

```qw
use core::simd::*;
fun f(v: [i32 * 4]) -> [i32 * 4] { v.sqrt() }
```

## E0094

`[x; N]` makes `x` once and copies it, so its type must be `Copy`. Write the elements out: `[a, b]`.

```qw
struct S { x: i32; }
fun f() { let a = [S { x: 1 }; 2]; }
```

## E0095

`impl T` with `&self` or `&uniq self` covers references too, so there is no impl for `&T`. A trait whose receiver is open is written `impl T: Add(&self, T)`; for a slice it is `impl [T]`.

```qw
trait Area { fun area(&self) -> i32; }
impl &i32: Area { fun area(&self) -> i32 { 1 } }
```

## E0096

In a `generic<self>` block, `self` is the receiver that each impl chooses, so the method is written with `self` itself.

```qw
generic<self> { trait Eat { fun eat(&self); } }
```

## E0097

An impl chooses the receiver by the signature of the method, so a trait in a `generic<self>` block has exactly one.

```qw
generic<self> { trait Eat { fun eat(self); fun drink(self); } }
```

## E0098

The `self` of a `generic<self>` block is the receiver of a trait method, so other items stand outside of the block.

```qw
generic<self> { struct S { x: i32; } }
```

## E0099

`Trait(self, Args)` repeats the receiver of the method. Only a method without `self` has none.

```qw
trait Draw { fun draw(&self, x: i32); }
fun f(x: &dyn Draw(i32)) {}
```

## E009a

`[T]`, `str` and `dyn Trait` exist only behind a reference, so their methods take `&self` or `&uniq self`.

```qw
trait Eat { fun eat(self); }
impl [i32]: Eat { fun eat(self) {} }
```

## E009b

Source files are UTF-8. Save the file in this encoding.

## E009c

The file of the module is already being read, so its `mod` would load it without end. Remove the `mod` line in the inner file.

## E009d

The operating system refused to read the file; its reason stands after the path.

## E009e

The compiler must know which element is gone. Use a constant index, borrow the element with `.&`, or take the array apart with a pattern.

```qw
struct S { x: i32; }
fun f(a: [S; 2], i: usize) -> S { a[i] }
```

## E009f

A global has a value for the whole program. Borrow it with `.&`, or implement `Copy` for its type.

```qw
struct S { x: i32; }
let X: S = S { x: 1 };
fun f() -> S { X }
```

## E00a0

`break` and `continue` name a loop around them.

```qw
fun f() { loop { break `outer; } }
```

## E00a1

The indices of an array of `N` elements are `0` to `N - 1`. An index known only when the program runs is checked then, except in `unsafe`.

```qw
fun f(a: [i32; 2]) -> i32 { a[2] }
```

## E00a2

Without `pub`, an item, field or method can be used only in its module and the modules inside it.

```qw
mod m { fun hidden() {} }
fun f() { m::hidden(); }
```

## E00a3

Two traits that the type must have declare an associated type of this name, so `T::Name` could be either.

```qw
trait A { type Out; }
trait B { type Out; }
generic<T> reqs T: A + B { fun f(x: T::Out) {} }
```

## E00a4

An associated type is one type for every call, but this method returns a reference that lives only as long as the borrow of `self`. Return the reference itself, or leave the receiver of the trait open with `generic<self>`.

```qw
trait Get { type Out; fun get(&self) -> Out; }
struct S { x: i32; }
impl S: Get { type Out = &i32; fun get(&self) -> &i32 { self.x.& } }
```

## E00a5

Each instance of the function needs one with another type, without end.

```qw
generic<T> {
	struct V { x: ^T; }
	impl V<T> {
		fun m(&self) -> i32 { V::<V<T>> { x: unsafe { self as ^V<T> } }.m() }
	}
}
fun f(v: &V<i32>) -> i32 { v.m() }
```

## E00a6

What `dyn Trait` returns must be known, so its associated type is written with the signature: `dyn Trait(&self) -> i32`.

```qw
trait Get { type Out; fun get(&self) -> Out; }
fun f(x: &dyn Get) {}
```

## E00a7

A type implements a trait once. Two impls overlap here, one of them perhaps for all types.

```qw
trait A { fun a(&self); }
struct S { x: i32; }
impl S: A { fun a(&self) {} }
impl S: A { fun a(&self) {} }
```

## E00a8

The escapes are `\n`, `\r`, `\t`, `\0`, `\\`, `\'`, `\"`, `\x41` and `\u{1f600}`.

```qw
fun f() { let s = "\q"; }
```

## E00a9

A function without a body has no address, and GPU and hardware targets have no function pointers. Call it, or put the call into a closure.

```qw
fun f() { let g = core::trap; }
```

## E00aa

The type of a closure parameter follows from where the closure is passed. Here nothing says it, so write it: `|x: i32|`.

```qw
fun f() { let g = |x| x; }
```

## E00ab

A `ret` in a closure leaves the closure, so its type must be known: `|x: i32| -> i32 { ret x; }`.

```qw
fun f() { let g = |x: i32| { ret x; }; }
```

## E00ac

A `fun(A) -> R` value is only the address of a function, so it cannot hold a variable. Take a type with `core::ops::Call` instead.

```qw
fun call(f: fun(i32) -> i32) -> i32 { f(1) }
fun f(n: i32) -> i32 { call(|x| x + n) }
```

## E00ad

The closure of a default method is built for the trait and not for each type, so it cannot hold a value of the type `Self`.

## E00ae

`qw test` calls a test by itself, so a test is a function of a module without parameters, result and generics.

```qw
![test]
fun f() -> i32 { 1 }
```

## E00af

An `if`, `match` or block at the start of a statement ends with its `}`, so its value goes nowhere. Write `;` after it to drop the value, `let` or `ret` before it to use it, or parentheses around it to go on with an operator.

```qw
fun f(c: bool, x: i32) -> i32 { if c { 1 } else { 2 } - x }
```

## E00b0

The runtime starts the program by calling its `![entry]` function with nothing. The `i32` it may give is the exit code of the program; without one the code is 0.

```qw
![entry]
pub fun main() -> bool { true }
```

## E00b1

`let` in the condition of an `if` or `while` holds when the pattern fits. Other conditions may follow or precede it with `&&`, but behind `||` its names would have no value.

```qw
fun f(o: ?i32) -> bool { if let Some(x) = o || true { x > 0 } else { false } }
```

## E00b2

A pattern in `let`, `for` or a closure has to fit every value of the type, since nothing says what happens otherwise. Say it with `else`, or look at the value with `if let` or `match`.

```qw
fun f(o: ?i32) -> i32 {
  let Some(x) = o;
  x
}
```

## E00b3

After `let pattern = value else { .. }` the names of the pattern have values, so the `else` cannot go on to what follows it.

```qw
fun f(o: ?i32) -> i32 {
  let Some(x) = o else { 5 };
  x
}
```

## E00b4

What follows a pattern with `|` uses its names whichever side fits, so both sides bind the same ones.

```qw
variant Shape { Circle(i32), Square(i32) }
fun f(s: Shape) -> i32 { match s { Circle(r) | Square(side) => r } }
```

## E00b5

The pattern of a struct names each field, so that a new one is not overlooked. `..` at the end stands for the others.

```qw
struct Point { x: i32; y: i32; }
fun f(p: Point) -> i32 {
  let Point { x } = p;
  x
}
```

## E00b6

A pattern with parentheses is a case of the matched `variant`, and there is none of this name.

```qw
fun f(o: ?i32) -> i32 { match o { Som(x) => x, _ => 0 } }
```

## E00b7

The offset of `sample_lod_offset` and the component of `gather` are written into the instruction itself, so they are literals: `ivec2 { x: 1, y: 0 }`.

```qw spirv64-unknown-vulkan
use core::gpu::*;
fun f(t: Texture2D, s: Sampler, uv: vec2, o: ivec2) -> vec4 { t.sample_lod_offset(s, uv, 0.0, o) }
```

## E00b8

A shader reads the memory behind a reference by the layout it has there. A field or variable that holds references knows one layout: that of the type itself. Pass the reference to a function instead, or give the struct it points to a `![layout: ...]` of its own.

```qw spirv64-unknown-vulkan
use core::gpu::*;
struct Inner { a: f32; b: vec3; }
![layout: scalar] struct Outer { n: f32; i: Inner; }
struct Keep { r: &:5 Inner; }
![layout: scalar] struct Push { p: BufPtr<Outer>; }
![compute]
pub fun main(![push_constant] pc: Push) {
  let k = Keep { r: pc.p.i.& };
  let _a = k.r.a;
}
```

## E00b9

The numbers of a column are apart in a `row_major` matrix, so there is no address for all of them. Assign to the column, or borrow the matrix.

```qw spirv64-unknown-vulkan
use core::gpu::*;
![layout: scalar, matrix: row_major] struct Rows { m: mat3; }
![layout: scalar] struct Push { p: BufPtr<Rows>; }
fun clear(v: &uniq vec3) { v.^ = vec3::splat(0.0); }
![compute]
pub fun main(![push_constant] pc: Push) {
  var p = pc.p;
  clear(p.^.m.c1.&uniq);
}
```
