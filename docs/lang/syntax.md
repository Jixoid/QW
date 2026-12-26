# QW Language Syntax Grammar (PEG)

This document defines the formal syntax and lexical grammar of the QW programming language in Parsing Expression Grammar (PEG) format, accurately reflecting the reference compiler implementation.

---

## 1. Lexical Rules

```peg
Whitespace     <- [ \t\n\r]+
LineComment    <- "//" (!'\n' .)* '\n'
BlockComment   <- "/*" (BlockComment / (!"*/" .))* "*/"
Spacing        <- (Whitespace / LineComment / BlockComment)*

Keyword        <- "pub" / "priv" / "prot" / "crate" / "super" / "mut" / "uniq"
                / "let" / "var" / "using" / "fun" / "prop" / "task" / "struct" / "trait"
                / "enum" / "flags" / "variant" / "impl" / "generic" / "reqs" / "dyn"
                / "use" / "mod" / "if" / "else" / "match" / "loop" / "while" / "for"
                / "in" / "ret" / "break" / "continue" / "as" / "unsafe" / "relaxed"
                / "volatile" / "move" / "true" / "false" / "undef" / "unreachable"
                / "Self" / "self" / "type"

IdentStart     <- [a-zA-Z_] / XID_Start
IdentContinue  <- [a-zA-Z0-9_] / XID_Continue
Identifier     <- !(Keyword !IdentContinue) IdentStart IdentContinue* Spacing
IntegerLiteral <- ("0x" Hex (Hex / '_')* / "0b" [01] [01_]* / "0o" [0-7] [0-7_]* / Digits) Suffix? Spacing
Digits         <- [0-9] [0-9_]*
Suffix         <- '_' Identifier                                           # the type: `5_u8`, `1.5_f16`
StringLiteral  <- '"' (!'"' (Escape / .))* '"' Spacing
CharLiteral    <- '\'' (!'\'' (Escape / .)) '\'' Spacing
Escape         <- '\\' ([nrt0\\'"] / 'x' [0-7] Hex / 'u{' Hex+ '}')        # any other is E00a8
Hex            <- [0-9a-fA-F]
FloatLiteral   <- Digits ('.' Digits Exponent? / Exponent) Suffix? Spacing
Exponent       <- [eE] [+-]? [0-9]+
EOF            <- !.
```

---

## 2. Keywords

| | |
| :--- | :--- |
| **Declarations** | `let` `var` `using` `fun` `prop` `task` `struct` `trait` `enum` `flags` `variant` `impl` `generic` `reqs` `use` `mod` |
| **Visibility** | `pub` `priv` `prot` `crate` `super` |
| **Types** | `mut` `uniq` `dyn` `type` `Self` |
| **Control flow** | `if` `else` `match` `loop` `while` `for` `in` `ret` `break` `continue` |
| **Expressions** | `as` `move` `unsafe` `relaxed` `volatile` `self` `true` `false` |
| **Reserved** | `undef` `unreachable` |

`task` can be parsed, but is not supported yet (`E005f`). `prot` means the same as `priv`.

In the grammar below, a word in quotes stands for that keyword with the `Spacing` after it, and each capitalized keyword (`Let`, `Fun`, `SelfS` for `self`, `SelfB` for `Self`) for the same.

---

## 3. Attributes

An attribute tells the compiler something about the item, field, parameter or type after it. Several stand in one `![ ... ]` or in one each:

```peg
Attributes    <- ( "![" Spacing AttributeList ']' Spacing )+
AttributeList <- ( Attribute ( ',' Spacing Attribute )* ','? Spacing )?

Attribute     <- Identifier ':' Spacing Identifier        # ![layout: std430]
               / Identifier '(' Spacing AttributeList ')' # ![derive(Copy, PartialEq)]
               / Identifier '(' Spacing Args ')'          # ![compute(64, 1, 1)]
               / Identifier '=' Spacing Expression        # ![loc = 0]
               / Identifier                               # ![entry]
```

An unknown attribute is an error (`E0003`).

- **`![entry]`**: The function the program starts with. It is `pub` (`E001b`), takes nothing, and gives nothing or an `i32`, the exit code (`E00b0`).
- **`![test]`**: A test that `qw test` runs (see [`cli-and-config.md`](cli-and-config.md#25-qw-test)).
- **`![cfg(...)]`**: Leaves the item, or the method of a trait or impl, out unless the condition holds: `os = "linux"`, `arch = "x86_64"` (`"gpu"` for all shader targets), `abi`, `vendor`, `pointer_width = "64"`, `endian = "little"`, `feature = "name"` (a `feat` of `qw.conf`), `unix`, `windows`, `test`, and `all(...)`, `any(...)`, `not(...)` of these.
- **`![C]`**: The function has the C calling convention and its plain name as symbol. Without a body it is one of another object or library.
- **`![mangling: bare]`**, **`![mangling: qw]`**: The symbol is the plain name, or the name with its path (the default; see [`mangling.md`](../internals/mangling.md)).
- **`![export]`**, **`![import]`**: The symbol can be used by other objects, or comes from one.
- **`![linear]`**: Values of the struct are never dropped by themselves (see [`type-system.md`](type-system.md#ownership-moves-and-drop)).
- **`![simd_dispatch]`**: On x86-64 the function is compiled for SSE2, AVX2 and AVX-512, and the first call picks what the processor has.
- **Shaders:** `![vertex]`, `![fragment]`, `![compute(x, y, z)]`, `![workgroup]`, `![layout: ..]`, `![matrix: ..]` and the attributes of parameters and fields are in [`type-system.md`](type-system.md#shader-entry-points-and-the-pipeline-interface).
- **`![lang = "ns::name"]`**: Binds the item to an item the compiler knows. `ns` is `type`, `trait`, `fn` or `case` (`![lang = "type::i32"]`, `![lang = "trait::Add"]`, `![lang = "fn::size_of"]`, `![lang = "case::some"]` on a variant case). A key can be bound once across all crates (`E003e`), the item must be of the key's kind (`E003f`), unknown keys are rejected (`E003d`) and the value must be a string (`E0040`). Using an operator whose trait no crate binds is an error (`E0043`). The compiler finds these items only through this binding, never by name or path.
- **Operations (`![lang = "fn::<class>::<op>"]`)**: A bodiless method in an `impl` may be bound to a primitive operation (`fn::int::add`, `fn::float::lt`, `fn::bool::not`, `fn::enum::eq`, `fn::flags::bitor` …). Unlike other keys, an operation can be bound to any number of methods; a call of such a method, through an operator or directly (`a.add(b)`), is emitted inline. A method bound to an operation that has no inline form for its arguments cannot be called (`E0044`). Every operator resolves through its trait; on literal operands (`1 + 2`) the trait is checked for the type inference picks.
- A function without a body must be `![C]` or bound with `![lang]` (`E0045`).
- **`![derive(Trait, ...)]`**: On a type with built-in operations (integers, floats, `bool`, `char`, raw pointers, `enum`, `flags`, `struct`, also through a `using` alias), implements each trait by binding its methods to the type's operations `fn::<class>::<method>` (`fn::int::add`, `fn::flags::bitor` …); see [`type-system.md`](type-system.md). A trait without methods, such as `Copy`, is derived for any type: `![derive(Copy)] struct P { x: f32; }`. It expects a list (`E0046`), needs such a type for a trait with methods (`E0047`), and every method of the trait needs an operation (`E0048`). `core` derives the primitive operators this way (`libs/core/src/prim.qw`); `PartialOrd` and `Ord`, whose `partial_cmp` and `cmp` have QW bodies, are written out there.

---

## 4. Top-Level Declarations & Routes

A QW source file consists of a sequence of top-level declarations (routes). Scope-wide default visibility can be set via block labels like `pub:` or `priv:`.

```peg
File        <- Spacing VisibilityBlock* EOF

VisibilityBlock <- ( Visibility ':' Spacing )? Route*

Visibility  <- Pub / Priv / Prot / Crate / Super

Route       <- Attributes? Visibility? Declaration

Declaration <- VarDecl
             / UsingDecl
             / FuncDecl
             / StructDecl
             / TraitDecl
             / EnumDecl
             / FlagsDecl
             / VariantDecl
             / ImplDecl
             / GenericDecl
             / UseDecl
             / ModDecl
```

---

## 5. Declarations

### Variable Declarations
```peg
VarDecl     <- ( Let / Var ) Identifier ( ':' Spacing Type )? ( '=' Spacing Expression )? ';' Spacing
```
- `let` introduces an immutable binding.
- `var` introduces a mutable binding.
- The value of a module-level binding is computed when compiling. It may use literals, operators, `as`, `if`, other module-level `let`s, constants of types, their fields and elements, in any order (`E0029` otherwise, `E0028` for a division by zero or a value that needs itself).
- A module-level binding needs a value (`E0070`), except shader workgroup memory: `![workgroup] var tile: [u32; 64];` has a type and no value, and is shared by the invocations of a compute workgroup (`E006f` otherwise).

### Type Aliases (`using`)
```peg
UsingDecl   <- Using Identifier ( '=' Spacing Type )? ';' Spacing
```

A `using` without a type is only valid when it is bound to a built-in type with `![lang]`, for example `![lang = "type::i32"] pub using i32;`; the compiler then defines the type. Otherwise it is an error (`E0041`), as is binding it to a key that has no built-in type (`E0042`).

### Functions
```peg
FuncDecl    <- Fun Identifier '(' Spacing ParamList? ')' Spacing ( "->" Spacing Type )? ( CodeBlock / ';' Spacing )

ParamList   <- ( SelfParam ','? Spacing )? ( ParamGroup ( ',' Spacing ParamGroup )* )?
SelfParam   <- ( '&' Spacing ( View / '?'? Uniq )? )? SelfS
View        <- '{' Spacing ( Uniq? Identifier ( ',' Spacing Uniq? Identifier )* ','? )? '}' Spacing
ParamGroup  <- NamedMark? Identifier ( ',' Spacing NamedMark? Identifier )* ':' Spacing Type
NamedMark   <- '?'
```

A parameter written `?name` is *named*: a call gives it as `name: value`. Named parameters come after the positional ones. A named parameter of type `?T` may be left out, and then it is `None`; a value given for it is wrapped as present. Any other named parameter must be given.

```qw
fun area(w, h: i32, ?scale: i32, ?label: ?u8) -> i32 { w * h * scale }

area(2, 3, scale: 2);             // label is None
area(2, 3, label: 7, scale: 2);   // named arguments in any order
```

### Structure Declarations (`struct`)
```peg
StructDecl    <- Struct Identifier '{' Spacing StructMember* '}' Spacing

StructMember  <- ( Visibility ':' Spacing )? Attributes? Visibility? ( MemberVar / FuncDecl / PropDecl / ConstDecl / InlineImpl )
MemberVar     <- Identifier ':' Spacing Type ( '=' Spacing Expression )? ';' Spacing
InlineImpl    <- Impl ':' Spacing Type '{' Spacing ImplMember* '}' Spacing
```

Functions, properties and constants inside a struct are the same as in an `impl` beside it, and `impl: Trait { ... }` as `impl Name: Trait { ... }`.

A field with a value, `x: T = value;`, may be left out where the struct is made (`E0013` for others). The value is made anew each time.

```qw
struct Window {
	title: &str;
	width: i32 = 1280;
	height: i32 = 720;
	parent: ?i32;
}

let main = Window { title: "Main", parent: None };
let wide = Window { width: 1920, ..main };
```

### Traits (`trait`)
```peg
TraitDecl     <- Trait Identifier ( ':' Spacing Type ( ',' Spacing Type )* )? '{' Spacing TraitMember* '}' Spacing
TraitMember   <- Attributes? ( FuncDecl / PropDecl / MemberType )
MemberType    <- TypeKwd Identifier ( '=' Spacing Type )? ';' Spacing
```

The types after `:` are the traits it requires.

### Enums, Flags & Variants
```peg
EnumDecl      <- Enum Identifier ( ':' Spacing Type )? '{' Spacing EnumList? '}' Spacing
EnumList      <- EnumItem ( ',' Spacing EnumItem )* ','? Spacing
EnumItem      <- Identifier ( '=' Spacing Expression )?

FlagsDecl     <- Flags Identifier ( ':' Spacing Type )? '{' Spacing EnumList? '}' Spacing

VariantDecl   <- Variant Identifier '{' Spacing VariantList? '}' Spacing
VariantList   <- VariantItem ( ',' Spacing VariantItem )* ','? Spacing
VariantItem   <- Attributes? Identifier ( '(' Spacing Type ( ',' Spacing Type )* ')' )?
```

A `variant` value is one of its cases; a case may carry values. A case without values is written `V::Case`, one with values is called like a function, `V::Case(a, b)`. A variant may be generic like any type. Its layout is chosen by the compiler: one case is the case's values alone, two cases reuse a niche of one case's values when there is room (`?&T` is one pointer), three or more cases are a tag followed by the values.

A case may be bound with `![lang = "case::none"]`, `"case::some"`, `"case::ok"` or `"case::err"`; `?` and `!!` (§10) find the present and absent cases only through these bindings. `core::option` binds `Option { None, Some(T) }` to `type::Option` and `Result { Ok(T), Err(E) }` to `type::Result`, and `?T` / `<T ! E>` name their instances.

### Implementations (`impl`)
```peg
ImplDecl      <- Impl Type ( ':' Spacing Type )? '{' Spacing ImplMember* '}' Spacing
ImplMember    <- Attributes? Visibility? ( FuncDecl / PropDecl / ConstDecl / MemberType )
ConstDecl     <- Let Identifier ':' Spacing Type ( '=' Spacing Expression )? ';' Spacing
```

An `impl` inside a `generic<...>` block is generic over the block's parameters, and its type is a pattern over them (`impl Box<T>`, `impl [T]`, `impl ^T: PartialOrd<^T>`). A method of a trait impl is public whether or not it is written `pub`.

`let NAME: T = value;` in an `impl` or a `struct` is a constant of the type, read as `Type::NAME`. It stands for its value: each use makes the value anew, so it may be of a type that is not `Copy`, and it can call functions. In a trait the value may be left to the impls, or be a default they can replace. Where the type's arguments are left out they follow from what is expected: `let v: Pair<i32> = Pair::NONE;`.

```qw
trait Bounded { let MIN: Self; let MAX: Self; }

struct Level { n: i32; }

impl Level {
	let GROUND: Self = Level { n: 0 };
}

impl Level: Bounded {
	let MIN: Self = Level { n: -4 };
	let MAX: Self = Level { n: 40 };
}

generic<T> reqs T: Bounded {
	fun range() -> (T, T) { (T::MIN, T::MAX) }
}
```

### Properties (`prop`)
```peg
PropDecl      <- Prop Identifier ':' Spacing Type ( PropBlock / "=>" Spacing CodeBlock )
PropBlock     <- '{' Spacing Accessor* '}' Spacing
Accessor      <- ( "get" / "set" ) '(' Spacing ParamList ')' Spacing ( CodeBlock / ';' Spacing )
```

A property is read with `x.:name` and assigned with `x.:name = value`; `x.name` stays a field access. `get` takes only `self` and returns the property's type; `set` takes `self` and one value. `prop name: T => { ... }` is a getter alone, with `&self`. A property is a value, not a place: `x.:name += v` and `x.:name.&` are errors.

```qw
struct Rect { w: i32; h: i32; }

impl Rect {
	pub prop width: i32 {
		get(&self) { self.w }
		set(&uniq self, val: i32) { self.w = val; }
	}
	pub prop area: i32 => { self.w * self.h }
}

var r = Rect { w: 2, h: 3 };
r.:width = 4;
let a = r.:area;
```

Each accessor is a method named `get:name` or `set:name`; no identifier can take such a name, so a trait declares a property the same way and an impl provides it.

### Generics
```peg
GenericDecl   <- Generic '<' Spacing ( "self" Spacing ( ',' Spacing / &'>' ) )? ( GenericGroup ( ',' Spacing GenericGroup )* )? '>' Spacing GenericReqs? ( '{' Spacing Route* '}' Spacing / Route )
GenericGroup  <- GenericName ( ',' Spacing GenericName )* ( ':' Spacing Type )?
GenericName   <- Identifier ( '=' Spacing Type )?
GenericReqs   <- Reqs ReqItem ( ',' Spacing ReqItem )*
ReqItem       <- Identifier ':' Spacing Type ( '+' Spacing Type )*
```

In a list of type arguments a `>` closes the list, so `f::<40>()` and `S<3>` need nothing after the value; a comparison there goes in braces, `f::<{ a > b }>()`.

### Modules & Imports
```peg
ModDecl       <- Mod Identifier ( ';' Spacing / '{' Spacing Route* '}' Spacing )
UseDecl       <- Use UsePath ';' Spacing
UsePath       <- UseStart ( "::" Spacing Identifier )* ( "::" Spacing ( '*' / UseList ) / As Identifier )? / UseList
UseStart      <- Crate / Super / SelfS / Identifier
UseList       <- '{' Spacing ( UsePath ( ',' Spacing UsePath )* ','? )? '}' Spacing
```

An item, field or method written without a visibility can be used in the module that declares it and in the modules inside it. `priv` says the same, `super` adds the module around it, `crate` the whole crate, and `pub` everything. Using it elsewhere is an error (`E00a2`), and `use m::*` leaves it out. A struct with a field that is private somewhere cannot be written there as `S { ... }`. `pub:` sets the visibility of the declarations after it.

`use` brings names of a module into scope, and the cases of an `enum`, `flags` or `variant`: `use shapes::Color::{Red, Green as Go};`, `use Color::*;`. Every module starts with the names of `core::types` in scope, the primitive types and `Some`, `None`, `Ok` and `Err` among them; a name declared or imported in the module goes before one of these.

A `pub use` re-exports what it imports: the names it binds are part of the module's exports, also for crates that depend on it (`pub use linux::{IO, Mem};` in `sys` makes `sys::IO` usable from `std`). A name defined in the module wins over a re-exported one. Only `pub` items and `pub use` names are exported: a crate that depends on another cannot name its private items or modules (`E0006`), though a `pub use` can export a private item under the module's own path.

---

## 6. Type Grammar

Types in QW are specified cleanly with prefix modifiers for pointers, references, options, and errors, and bracketed constructs for collections and vectors.

```peg
Type          <- Attributes? PrimaryType ( PostPath / PostSpecialize / PostSignature )*

PrimaryType   <- OptionType
               / ResultType
               / NeverType
               / RangeType
               / PtrType
               / RefType
               / SliceArrayVecType
               / TupleType
               / UnitType
               / FuncType
               / DynType
               / SelfB
               / Identifier

OptionType    <- '?' Spacing Type                         # ?T (core::option::Option<T>)
ResultType    <- '<' Spacing Type '!' Spacing Type '>' Spacing   # <T ! E> (core::option::Result<T, E>)
               / '<' Spacing Type "!!" Spacing '>' Spacing       # <T !!>, never an error
               / '<' Spacing "!!" Spacing Type '>' Spacing       # <!! E>, always one
NeverType     <- '!' Spacing                              # !, no value
RangeType     <- ".." Spacing Type                        # ..T (Range)

PtrType       <- '^' Spacing Space? Mut? Type                    # ^T or ^mut T (Raw Pointer)
RefType       <- '&' Spacing Origin? Space? ( View / '?'? Uniq )? Type   # &T or &uniq T (Reference)
Origin        <- '@' ( RefName / '(' Spacing RefName ( ',' Spacing RefName )* ')' ) Spacing   # what it borrows from
RefName       <- Identifier / SelfS
Space         <- ':' Spacing Expression                   # address space
DynType       <- Dyn Type                                 # dyn Trait

SliceArrayVecType <- '[' Spacing Type (
                    ']' Spacing                           # [T] (Slice)
                  / ';' Spacing Expression ']' Spacing    # [T; N] (Fixed Array)
                  / '*' Spacing Expression ']' Spacing    # [T * N] (SIMD Vector)
                  / '*' Spacing ']' Spacing               # [T *] (Scalable Vector)
                )

TupleType     <- '(' Spacing Type ( ',' Spacing Type )+ ','? ')' Spacing
UnitType      <- '(' ')' Spacing

FuncType      <- Fun '(' Spacing FuncTypeArgs? ')' Spacing ( "->" Spacing Type )?
FuncTypeArgs  <- FuncTypeArg ( ',' Spacing FuncTypeArg )*
FuncTypeArg   <- ( Identifier ':' Spacing )? Type

PostPath      <- "::" Spacing Identifier
PostSpecialize<- '<' Spacing TypeArgs? '>' Spacing
PostSignature <- '(' Spacing ( Receiver ( ',' Spacing Type )* / Type ( ',' Spacing Type )* )? ')' Spacing ( "->" Spacing Type )?   # Add(self, T) -> T
Receiver      <- ( '&' Spacing ( '?'? Uniq )? )? SelfS
TypeArgs      <- ( Type / Expression ) ( ',' Spacing ( Type / Expression ) )*
```

---

## 7. Statements & Expressions

In QW, expressions and statements are unified: almost every statement evaluates to an expression. Blocks evaluate to the value of their trailing expression (omitting `;`).

```peg
CodeBlock     <- ( '`' Identifier ':' Spacing )? '{' Spacing Statement* Expression? '}' Spacing

Statement     <- VarDecl
               / Expression ';' Spacing
               / CodeBlock
               / ControlExpr

Expression    <- AssignmentExpr

AssignmentExpr<- ElseExpr ( AssignOp Spacing ElseExpr )*
AssignOp      <- "="
               / "+=" / "-=" / "*=" / "/=" / "%=" 
               / "<<=" / ">>=" / "&=" / "|=" / "^=" / "&&=" / "||=" / "^^="

ElseExpr      <- LogicalOrExpr ( Else ElseExpr )?
LogicalOrExpr <- LogicalXorExpr ( "||" Spacing LogicalXorExpr )*
LogicalXorExpr<- LogicalAndExpr ( "^^" Spacing LogicalAndExpr )*
LogicalAndExpr<- EqualityExpr ( "&&" Spacing EqualityExpr )*
EqualityExpr  <- RelationalExpr ( ( "==" / "!=" / "><" ) Spacing RelationalExpr )*
RelationalExpr<- RangeExpr ( ( "<=" / ">=" / "<" / ">" ) Spacing RangeExpr )*
RangeExpr     <- BitOrExpr ( ( "..=" / ".." ) Spacing BitOrExpr )*
BitOrExpr     <- BitXorExpr ( '|' Spacing BitXorExpr )*
BitXorExpr    <- BitAndExpr ( '^' Spacing BitAndExpr )*
BitAndExpr    <- ShiftExpr ( '&' Spacing ShiftExpr )*
ShiftExpr     <- AdditiveExpr ( ( "<<" / ">>" ) Spacing AdditiveExpr )*
AdditiveExpr  <- MultiplicativeExpr ( ( "+|" / "-|" / "+" / "-" ) Spacing MultiplicativeExpr )*
MultiplicativeExpr <- UnaryExpr ( ( "*|" / "*" / "/" / "%" ) Spacing UnaryExpr )*

UnaryExpr     <- ( "-" / "+" / "!" ) Spacing UnaryExpr    # Prefix Unary
               / PostfixExpr

PostfixExpr   <- PrimaryExpr (
                   '.' Spacing Identifier                 # Member Access
                 / '.' Spacing [0-9]+                     # Tuple field (`t.0`)
                 / "::" Spacing Identifier                # Scope Access
                 / "::" '<' Spacing TypeArgs? '>' Spacing # Specialization
                 / '(' Spacing CallArgs? ')' Spacing      # Function Call
                 / '[' Spacing Args? ']' Spacing          # Indexing
                 / As Spacing Type                        # Type Cast
                 / '?' Spacing                            # Try / Propagate
                 / "!!" Spacing                           # Force Unwrap
                 / '.' '&' ( View / '?'? Uniq )? Spacing  # Address-of (`x.&`, `x.&uniq`, `x.&{a}`)
                 / '.' '^' Spacing                        # Dereference (`x.^`)
                 / '.' ':' Spacing Identifier             # Property (`x.:name`)
                 / StructInitBlock                        # Struct Field Init
                 )*

StructInitBlock <- '{' Spacing ( FieldInit ( ',' Spacing FieldInit )* ','? )? ( ".." Spacing Expression ','? )? '}' Spacing
FieldInit     <- Identifier ( ':' Spacing Expression )?    # `x` is `x: x`

PrimaryExpr   <- IntegerLiteral
               / FloatLiteral
               / StringLiteral
               / CharLiteral
               / True / False
               / ArrayLiteral
               / SelfB / SelfS
               / Identifier
               / '(' Spacing ( Expression ( ',' Spacing Expression )* ','? )? ')' Spacing   # (x) is x, (x,) a tuple
               / CodeBlock
               / ControlExpr
               / Closure

Closure       <- Move? ( "||" / '|' ( ClosureParam ( ',' ClosureParam )* ','? )? '|' ) Spacing
                 ( "->" Spacing Type CodeBlock / Expression )
ClosureParam  <- Pattern ( ':' Spacing Type )?

ArrayLiteral  <- '[' Spacing ( Args ','? ( ';' Spacing Expression )? )? ']' Spacing   # [a, b], [x; N]

Args          <- Expression ( ',' Spacing Expression )*
CallArgs      <- CallArg ( ',' Spacing CallArg )*
CallArg       <- NamedArg / Expression
NamedArg      <- Identifier ':' Spacing Expression
```

Operands, arguments and field initializers are evaluated from left to right, in the order they are written. An assignment evaluates its right side first, then what it assigns to: in `a[f()] = g()` and in `a[f()] += g()`, `g` is called before `f`. An index has the value it had when it was evaluated, and the bounds are checked right before the element is used.

`if`, `match`, a loop or a block at the start of a statement ends it: what follows its `}` begins the next one, so `if c { ret 0; } -x` returns `-x`. Only `.`, `::`, `!!`, `?` and `as` go on with it. Elsewhere such a block is a value like any other: `let a = if c { 1 } else { 2 } - x;`.

`S { x, y: 2, ..old }` gives the fields that are named, and takes the others from `old`, a value of the same type. Only the fields that are taken are moved out of `old`. A type with `Drop` cannot be taken apart this way.

`value else other` is the value inside a `?T` or `<T ! E>`, and `other` if there is none. `other` is evaluated only then, and it may leave instead: `let n = parse(s) else { ret 0; };`. It chains: `a else b else 0`.

A closure reaches as far as its expression does: `|x| x + 1` is one closure. What it is and what it holds is in [`type-system.md`](type-system.md).

A function call takes `CallArgs`: positional arguments first, then `name: value` for named parameters.

---

## 8. Control Flow Expressions

```peg
ControlExpr   <- IfExpr
               / MatchExpr
               / WhileExpr
               / LoopExpr
               / ForExpr
               / JumpExpr
               / UnsafeExpr
               / RelaxedExpr
               / VolatileExpr

IfExpr        <- If Condition CodeBlock ( Else ( IfExpr / CodeBlock ) )?
Condition     <- ConditionPart ( "&&" Spacing ConditionPart )*
ConditionPart <- Let Pattern '=' Spacing EqualityExpr / Expression
MatchExpr     <- Match Expression '{' Spacing MatchArm* '}' Spacing
MatchArm      <- Pattern ( If Condition )? "=>" Spacing ( CodeBlock ','? / Expression ( ',' Spacing / & '}' ) )
```

A `let` in a condition holds if the pattern fits, and the names it binds are there in the parts after it and in the block: `if let Some(x) = find(k) && x > 3 { .. }`. Parts are joined only by `&&` (`E00b1`). What the parts bind ends before the `else` begins.

The `if` of an arm is asked after its pattern fits; if it does not hold, the next arms are tried. An arm with an `if` covers nothing.

`match` tries its arms in order and its value is the value of the first arm whose pattern fits. The arms must cover every value of the matched type (`E0058`); `_` or a name covers all. Matching on a place (`match self.^`) looks at the value where it is: only a pattern that binds a value that is not `Copy` moves it. An `if` without `else` whose block has a value of type `T`, and a loop that is left both with and without a value, have the type `?T`.

```peg
WhileExpr     <- While Condition CodeBlock ( Else CodeBlock )?
LoopExpr      <- Loop CodeBlock
ForExpr       <- For Pattern In Expression CodeBlock ( Else CodeBlock )?

JumpExpr      <- Ret ( '`' Identifier )? Expression?
               / Break ( '`' Identifier )? Expression?
               / Continue ( '`' Identifier )?

UnsafeExpr    <- Unsafe CodeBlock
RelaxedExpr   <- Relaxed CodeBlock
VolatileExpr  <- Volatile CodeBlock
```

A label stands before the body of a loop: `` loop `outer: { ... } ``, `` while c `outer: { ... } ``. `` break `outer `` leaves that loop and `` continue `outer `` starts its next round; without a label they mean the innermost one. A label that names no enclosing loop is an error (`E00a0`).

The `else` of a `while` or a `for` runs when the loop ends by itself, not after a `break`, and its value is the value of the loop then: `let at = for i in 0..n { if a[i] == x { break i; } } else { n };`. A `loop` ends only by a `break` and has no `else` of its own.

`for x in it { ... }` calls `next` of `trait::Iterator` on a copy of `it` until it gives none, and binds each item to the pattern `x`; `0..n` is a `core::iter::Range` and `0..=n`, which includes `n`, a `RangeInclusive` (see [`type-system.md`](type-system.md)). If both ends are open literals, `x` gets its type from its first use in the body, as with `let x = 0;`: in `for i in 0..4 { s += a[i]; }` it is a `usize`, and without such a use an `i32`.

---

## 9. Patterns

Patterns stand in `let`, `var`, `for`, the parameters of closures, conditions and `match` arms:

```peg
Pattern       <- OnePattern ( '|' Spacing OnePattern )*   # One of them
OnePattern    <- Identifier                               # Variable Bind
               / '_' Spacing                              # Wildcard Ignored
               / ".." Spacing                             # Rest Pattern
               / '(' Spacing PatternList? ')' Spacing     # Tuple Pattern
               / '[' Spacing PatternList? ']' Spacing     # Array Pattern
               / Path ( '(' Spacing PatternList? ')' )?   # Variant Case
               / Path '{' Spacing ( FieldPattern ( ',' Spacing FieldPattern )* ','? )? ( ".." ','? )? '}' Spacing
               / Literal ( ( "..=" / ".." ) Spacing Literal )?   # Value or range of values

FieldPattern  <- Identifier ( ':' Spacing Pattern )?      # `x` is `x: x`

Path          <- Identifier ( "::" Spacing Identifier )*
PatternList   <- Pattern ( ',' Spacing Pattern )* ','? Spacing
```

- **Names.** A name that is a case of the matched `variant` or a member of the matched `enum` is that case, written alone (`Some(x)`, `Red`) or with its path (`Shape::Rect(w, h)`). Any other single name binds the value; with `var` it is mutable. `_` ignores the value and is only allowed in a pattern (`E0057`).
- **Parts.** A tuple pattern needs a tuple, an array pattern an array of known length (`E005c`), a case one pattern for every value it carries (`E0059`), and all of them one pattern per value (`E005d`). One `..` stands for those left out (`E005e`): `[first, .., last]`, `Rect(w, ..)`.
- **Structs.** `Point { x, y: 0 }` names every field, or ends with `..` (`E00b5`).
- **Values.** A literal or a constant is compared with the type's `PartialEq`, a range `1..5` or `'a'..='z'` with its `PartialOrd`.
- **One of several.** `Line(n) | Box(n, _)` fits if one side does. All sides bind the same names (`E00b4`).

```qw
struct Pen { size: i32; tip: ?i32; }

fun cost(pen: Pen) -> i32 {
  match pen {
    Pen { size: 0, .. } => 0,
    Pen { tip: Some(1 | 2), size } => size,
    Pen { tip: Some(n), size } if n < size => size - n,
    Pen { size: 1..=9, .. } => 1,
    _ => 2,
  }
}
```

A pattern goes through references: matching a `&T` or `&uniq T` with the pattern of a `T` binds references of the same kind to the parts, so `match self { Line(n) => .. }` with a `&self` gives `n: &i32` and moves nothing. Matching a place (`match self.^`) looks at the value where it is; only a name that binds a value that is not `Copy` moves it.

The arms of a `match` have to cover every value (`E0058`); parts, enums and alternatives count. The pattern of a `let` has to fit every value (`E00b2`), or has an `else` that leaves (`E00b3`):

```qw
fun first(items: &[i32], at: ?usize) -> i32 {
  let Some(at) = at else { ret 0; };
  items[at]
}
```

---

## 10. Operator Precedence & Associativity Table

The table below summarizes all QW binary and unary operators from lowest to highest precedence:

| Precedence | Operator | Description | Associativity |
| :---: | :--- | :--- | :---: |
| **1 (Lowest)** | `=` | Assignment | Right-to-Left |
| | `+=`, `-=`, `*=`, `/=`, `%=`, `<<=`, `>>=`, `&=`, `\|=`, `^=`, `&&=`, `\|\|=`, `^^=` | Compound assignment | Right-to-Left |
| **2** | `else` | The value inside a `?T` or `<T ! E>`, or another | Right-to-Left |
| **3** | `\|\|` | Logical OR | Left-to-Right |
| **4** | `^^` | Logical XOR | Left-to-Right |
| **5** | `&&` | Logical AND | Left-to-Right |
| **6** | `==`, `!=`, `><` | Equality, inequality, common bits of two `flags` | Left-to-Right |
| **7** | `<`, `>`, `<=`, `>=` | Order | Left-to-Right |
| **8** | `..`, `..=` | Range without and with its end | Left-to-Right |
| **9** | `\|` | Bitwise OR | Left-to-Right |
| **10** | `^` | Bitwise XOR | Left-to-Right |
| **11** | `&` | Bitwise AND | Left-to-Right |
| **12** | `<<`, `>>` | Shifts | Left-to-Right |
| **13** | `+`, `-`, `+\|`, `-\|` | Addition, subtraction; the forms with `\|` stop at the limits of the type | Left-to-Right |
| **14** | `*`, `/`, `%`, `*\|` | Multiplication, division, remainder; `*\|` stops at the limits | Left-to-Right |
| **15** | `-`, `+`, `!` before a value | Negation, identity, NOT | Right-to-Left |
| **16 (Highest)** | `.`, `::`, `()`, `[]`, `{ fields }`, `as`, `?`, `!!`, `.&`, `.^`, `.:` after a value | Member, scope, call, index, struct value, cast, try, unwrap, address-of, dereference, property | Left-to-Right |

`&&`, `||` and `^^` take only `bool`. The signs `<-`, `->` between values and `>=<` can be parsed, but are not supported yet (`E005f`).
