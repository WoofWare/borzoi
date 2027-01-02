# The wire form of a print tree

A source generator hands the host the file it generates as bytes: a serialised
`borzoi_print::tree::ImplFile`. This is the format of those bytes, whole: a
program can write them with no code of this repository. What each form of the
tree means as F# is documented on the tree's types in
`crates/print/src/tree.rs`, and "What the forms mean" below has the distinctions
that the grammar's names do not give away. `crates/print-wire` reads and writes
the bytes, and the tests build an encoder and a decoder from the grammar below
and hold the crate to them.

This format is part of [the protocol that generators speak](generator-protocol.md), and has the
protocol's version. The bytes here don't say which version that is, since the message that carries
them does. [`generator-protocol.md`](generator-protocol.md#what-stays-the-same) says what stays the
same from one version to the next.

## Values

A wire is one `File`, and ends where it ends. A value is written as its parts
in order, with nothing between or around them:

| type | bytes |
| --- | --- |
| `uint` | an unsigned number of at most 64 bits: seven bits a byte, the lowest first, with the top bit set on every byte but the last (LEB128), in the fewest bytes that hold it |
| `u8`, `u16`, `u32` | a `uint` in the range of the type |
| `sint` | a signed number `n` of 64 bits, as the `uint` `2n` if it is not negative and `-2n - 1` if it is |
| `i8`, `i16`, `i32` | a `sint` in the range of the type |
| `bits32`, `bits64` | the bits of an IEEE 754 number, in 4 or 8 bytes, the lowest first |
| `bool` | the `uint` 0 for false and 1 for true |
| `string` | the number of its bytes, a `uint`, then that many bytes of UTF-8 |
| `T?` | the `uint` 0 for none, or 1 and then a `T` |
| `[T]` | the number of its elements, a `uint`, then each `T` |
| `[T 1]`, `[T 2]` | a `[T]` of at least one element, or at least two |
| a record | each of its fields, in order |
| a union | the `uint` before the variant's name, then each of the variant's fields, in order |
| a level, a type marked `*` | as any other, and at most 1024 of them one inside another |

So a value has one spelling, and so has a file.

The grammar gives a record as `Name = field:type …` and a union as `Name =` and
a line for each variant. What follows `--` is a comment.

A `*` after a type's name marks it as a level, and is no part of the name.

## The grammar

```print-wire
File = language:Language file:ImplFile

Language =
  | 0 V4_6
  | 1 V4_7
  | 2 V5_0
  | 3 V6_0
  | 4 V7_0
  | 5 V8_0
  | 6 V9_0
  | 7 V10_0
  | 8 V11_0
  | 9 Preview

ImplFile = nowarn:[WarningNumber] contents:FileContents

WarningNumber = number:u32

FileContents =
  | 0 AnonModule decls:[ModuleDecl]
  | 1 NamedModule doc:DocComment? attributes:[Attribute] access:Access? name:EntityPath body:ModuleBody
  | 2 Namespaces sections:[Namespace 1]

Namespace = name:NamespaceName body:ModuleBody

NamespaceName =
  | 0 Global
  | 1 Named path:EntityPath

ModuleBody =
  | 0 NonRec decls:[ModuleDecl]
  | 1 Rec decls:[ModuleDecl]

ModuleDecl* =
  | 0 Let bindings:LetBindings
  | 1 Expr expr:Expr
  | 2 Open name:EntityRef
  | 3 NestedModule doc:DocComment? attributes:[Attribute] access:Access? name:EntityName body:ModuleBody
  | 4 ModuleAbbrev name:Ident target:EntityRef
  | 5 Types defs:[TypeDefn 1]
  | 6 Exception defn:ExceptionDefn
  | 7 Extension extension:TypeExtension

Access =
  | 0 Public
  | 1 Internal
  | 2 Private

DocComment =
  | 0 Text text:DocText
  | 1 Xml xml:DocXml

Attribute = name:EntityRef args:ConstructorArgs

ConstructorArgs =
  | 0 Value expr:Expr
  | 1 List args:Args

Args =
  | 0 Positional args:[Expr 2]
  | 1 Named positional:[Expr] named:[NamedArg 1]
  | 2 Empty

NamedArg = name:Ident as_option:bool value:Expr

LetBindings =
  | 0 NonRec binding:Binding
  | 1 Rec bindings:[Binding 1]

Binding = doc:DocComment? attributes:[Attribute] is_inline:bool head:BindingHead body:Expr

BindingHead =
  | 0 Name is_mutable:bool access:Access? name:ValueName
  | 1 Function access:Access? name:ValueName params:[Pat 1]
  | 2 Pattern pat:Pat

TypeDefn = doc:DocComment? attributes:[Attribute] access:Access? name:EntityName typars:[TyparName] repr:TypeRepr

TypeRepr =
  | 0 Abbrev ty:Type
  | 1 Record fields:[RecordField 1] members:[TypeMember]
  | 2 Union cases:[UnionCase 1] members:[TypeMember]
  | 3 Slots slots:[AbstractSlot 1]

RecordField = doc:DocComment? attributes:[Attribute] is_mutable:bool name:Ident ty:Type

UnionCase = doc:DocComment? name:UnionCaseName fields:[UnionField]

UnionField = doc:DocComment? name:Ident? ty:Type

ExceptionDefn = doc:DocComment? name:ExceptionName fields:[UnionField]

AbstractSlot = doc:DocComment? attributes:[Attribute] name:Ident signature:SlotSignature

SlotSignature =
  | 0 Method params:[[SlotParam 1] 1] return_type:Type
  | 1 Property index:[SlotParam] accessors:SlotAccessors ty:Type

SlotAccessors =
  | 0 Get
  | 1 Set
  | 2 GetSet

SlotParam = label:ParamLabel? ty:Type

ParamLabel = attributes:[Attribute] is_optional:bool name:Ident

TypeMember =
  | 0 Member member:Member
  | 1 Interface implementation:InterfaceImpl

InterfaceImpl = interface:NamedType members:[InstanceMember]

NamedType = name:EntityRef args:[Type]

TypeExtension = name:EntityRef typars:[TyparName] members:[Member 1]

Member =
  | 0 Static member:MemberDefn
  | 1 Instance member:InstanceMember

InstanceMember = self_id:SelfId member:MemberDefn

MemberDefn = doc:DocComment? attributes:[Attribute] name:Ident body:MemberBody

MemberBody =
  | 0 Expr params:[ParamGroup] return_type:Type? expr:Expr
  | 1 Accessors accessors:Accessors

Accessors =
  | 0 Get get:Getter
  | 1 Set set:Setter
  | 2 GetSet get:Getter set:Setter

Getter = index:[Pat] return_type:Type? body:Expr

Setter = params:SetterParams return_type:Type? body:Expr

SetterParams = index:[Pat] value:Pat

SelfId =
  | 0 Name name:Ident
  | 1 Underscore                                -- from F# 4.7

ParamGroup =
  | 0 Unit
  | 1 Args args:[Pat 1]

Expr* =
  | 0 Const value:Const
  | 1 Null
  | 2 Name name:ValueRef
  | 3 OpValue op:Operator
  | 4 App func:Expr arg:Expr
  | 5 MethodApp func:Expr args:Args
  | 6 Prefix op:PrefixOperator arg:Expr
  | 7 Infix op:InfixOperator lhs:Expr rhs:Expr
  | 8 Tuple items:[Expr 2]
  | 9 List body:ListBody?
  | 10 Array body:ListBody?
  | 11 Record copy:Expr? fields:[FieldValue 1]
  | 12 FieldGet expr:Expr field:Ident
  | 13 Set target:ValueRef value:Expr
  | 14 Lambda params:[Pat 1] body:Expr
  | 15 Function clauses:[MatchClause 1]
  | 16 Match scrutinee:Expr clauses:[MatchClause 1]
  | 17 IfThenElse cond:Expr then_branch:Expr else_branch:Expr?
  | 18 LetIn bindings:LetBindings body:Expr
  | 19 Sequential first:Expr second:Expr
  | 20 Typed expr:Expr ty:Type
  | 21 TypeTest expr:Expr ty:Type
  | 22 Upcast expr:Expr ty:Type
  | 23 Downcast expr:Expr ty:Type
  | 24 Cons head:Expr tail:Expr
  | 25 TryWith body:Expr clauses:[MatchClause 1]
  | 26 TryFinally body:Expr finally:Expr
  | 27 While cond:Expr body:Expr
  | 28 For var:Ident from:Expr direction:ForDirection to:Expr body:Expr
  | 29 ForEach pat:Pat source:ForSource body:Expr
  | 30 Lazy expr:Expr
  | 31 Assert expr:Expr
  | 32 Do expr:Expr
  | 33 DotLambda path:LongIdent                 -- from F# 8.0
  | 34 Computation builder:Expr body:Comp
  | 35 Index expr:Expr index:Expr
  | 36 TypeApp head:TypeAppHead args:[Type 1]
  | 37 Slice expr:Expr from:Expr? to:Expr?
  | 38 Object implementation:InterfaceImpl
  | 39 New ty:NamedType args:ConstructorArgs

TypeAppHead =
  | 0 Name name:ValueRef
  | 1 Member expr:Expr name:Ident

FieldValue = name:LongIdent value:Expr

MatchClause = pat:Pat guard:Expr? result:Expr

ListBody =
  | 0 Elements items:[Expr 1]
  | 1 Range range:Range
  | 2 Comp comp:Comp

Range = from:Expr step:Expr? to:Expr

ForSource =
  | 0 Expr expr:Expr
  | 1 Range range:Range

ForDirection =
  | 0 To
  | 1 Downto

Comp* = init:[CompItem] last:Stmt

CompItem =
  | 0 Stmt stmt:Stmt
  | 1 Let bindings:LetBindings
  | 2 Use doc:DocComment? name:UseName value:Expr
  | 3 LetBang binding:LetBang                   -- in a builder's body
  | 4 UseBang name:UseName value:Expr           -- in a builder's body

UseName =
  | 0 Named name:ValueName
  | 1 Discard                                   -- of a `use!`, from F# 10.0

LetBang = pat:Pat value:Expr ands:[AndBang]

AndBang = pat:Pat value:Expr                    -- from F# 5.0

Stmt =
  | 0 Expr expr:Expr
  | 1 DoBang expr:Expr                          -- in a builder's body
  | 2 Return expr:Expr                          -- in a builder's body
  | 3 ReturnFrom expr:Expr                      -- in a builder's body
  | 4 Yield expr:Expr
  | 5 YieldFrom expr:Expr
  | 6 IfThenElse cond:Expr then_branch:Comp else_branch:Comp?
  | 7 Match scrutinee:Expr clauses:[CompClause 1]
  | 8 MatchBang scrutinee:Expr clauses:[CompClause 1]  -- in a builder's body
  | 9 While cond:Expr body:Comp
  | 10 WhileBang cond:Expr body:Comp            -- in a builder's body, from F# 8.0
  | 11 For var:Ident from:Expr direction:ForDirection to:Expr body:Comp
  | 12 ForEach pat:Pat source:ForSource body:Comp
  | 13 TryWith body:Comp clauses:[CompClause 1] -- in a list's or an array's body, only from F# 8.0
  | 14 TryFinally body:Comp finally:Expr

CompClause = pat:Pat guard:Expr? body:Comp

Pat* =
  | 0 Wildcard
  | 1 Name name:ValueRef
  | 2 Ctor name:ValueRef exprs:[Pat] last:Pat
  | 3 Const value:Const
  | 4 Null
  | 5 Tuple items:[Pat 2]
  | 6 List items:[Pat]
  | 7 Array items:[Pat]
  | 8 Cons head:Pat tail:Pat
  | 9 Typed pat:Pat ty:Type
  | 10 As pat:Pat alias:AsAlias
  | 11 Or left:Pat right:Pat
  | 12 Ands items:[Pat 2]
  | 13 Record fields:[FieldPat 1]
  | 14 IsInst ty:Type

FieldPat = name:LongIdent pat:Pat

AsAlias =
  | 0 Var name:VarName
  | 1 Pat pat:Pat                               -- from F# 6.0

Type* =
  | 0 Name name:EntityRef
  | 1 App head:EntityRef args:[Type 1]
  | 2 Var name:TyparName
  | 3 Fun arg:Type ret:Type
  | 4 Tuple items:[Type 2]
  | 5 Array rank:u8 elem:Type
  | 6 Anon

Const =
  | 0 Unit
  | 1 Bool value:bool
  | 2 SByte value:i8
  | 3 Byte value:u8
  | 4 Int16 value:i16
  | 5 UInt16 value:u16
  | 6 Int32 value:i32
  | 7 UInt32 value:u32
  | 8 Int64 value:sint
  | 9 UInt64 value:uint
  | 10 NativeInt value:sint
  | 11 UNativeInt value:uint
  | 12 Single bits:bits32
  | 13 Double bits:bits64
  | 14 Char unit:u16                            -- a UTF-16 code unit
  | 15 String value:string

ValueName =
  | 0 Ident name:Ident
  | 1 Operator name:Operator

EntityRef =
  | 0 Plain path:LongIdent
  | 1 Global path:LongIdent                     -- `global.A.B`

ValueRef =
  | 0 Plain path:LongIdent
  | 1 Global segments:[Ident 2]                 -- `global.A.B`

LongIdent = segments:[Ident 1]
EntityPath = segments:[EntityName 1]
Ident = text:string
EntityName = text:string
UnionCaseName = text:string
ExceptionName = text:string
VarName = text:string
TyparName = text:string                         -- without its `'`
Operator = text:string
InfixOperator = text:string
DocText = text:string
DocXml = text:string
PrefixOperator = text:string                    -- as written before its operand: `-`, not `~-`
```

## An example

These are the bytes of a file with one declaration:

```hex file
07                          -- language: V10_0
00                          -- nowarn: none
01                          -- contents: NamedModule
00                          --   doc: none
00                          --   attributes: none
00                          --   access: none
01 01 4d                    --   name: one segment, "M"
00                          --   body: NonRec
01                          --     decls: one
00                          --       Let
00                          --         bindings: NonRec
01                          --           doc: there is one
00                          --             Text
0b 54 68 65 20 61 6e 73 77 65 72 2e  --     "The answer."
00                          --           attributes: none
00                          --           is_inline: false
00                          --           head: Name
00                          --             is_mutable: false
00                          --             access: none
00                          --             name: Ident
01 78                       --               "x"
00                          --           body: Const
06                          --             Int32
54                          --               42
```

It is printed so:

```fsharp example
module M
/// The answer.
let x = (42)
```

## What a reader refuses

Bytes that are no `File`, and a `File` that is no tree: the format says what is
well formed, and the tree's own constructors say what of that F# can be given.
`borzoi-print-wire` stops at the first of either it finds, so bytes it says the
tree refuses may be no `File` either. A
construct marked with the version it is from is refused in a file of an earlier
one, and one marked for a builder's body is refused in a list's or an array's.
Each other refusal is documented at the constructor that makes it, in
`crates/print/src/names.rs` for a name, under the grammar's name for it, in
`crates/print/src/doc.rs` for a `DocText` or a `DocXml`, and for the rest in `crates/print/src/tree.rs`:

| value | constructor |
| --- | --- |
| the `nowarn` of a file | `NoWarn` |
| `WarningNumber`, `Namespace`, `TypeDefn`, `TypeExtension`, `UnionCase`, `ExceptionDefn`, `Binding`, `LetBang`, `SetterParams` | of the same name |
| the `sections` of a file | `Sections` |
| the `decls` of a file or a module | `ModuleDecls`, and `RecDecls` for `Rec` |
| the `LetBindings` of a declaration, and of an expression or a body | `ModuleBindings`, `LocalBindings` |
| the `params` of a function or a lambda, of a member, and of a slot's `Method` | `Params`, `MemberParams`, `SlotParams` |
| the `index` of a `Getter`, and of a slot's `Property` | `GetterIndex`, `SlotIndex` |
| the `named` of an `Args` | `NamedArgs` |
| the `Pat` of a clause, a `for` or a `Pattern` binding | `LinearPat` |
| the `exprs` of a `Pat`'s `Ctor`, and the `Pat` of an `AsAlias` | `ExprArg`, `AliasPat` |
| the `Comp` of a `ListBody` | `ListComp` |
| the `Expr` of a `Stmt`'s `Expr` | `StmtExpr` |
| the `rank` of an array type | `ArrayRank` |

A refusal names the value by its fields:
`file.AnonModule.decls[0].Let.bindings`.

## What the forms mean

Where two forms look alike, or a name does not say enough:

- A `File`'s `language` is the oldest version of F# that the file has to compile with. Nothing
  compares it with the version in a request, or with the project's.
- The `nowarn` of an `ImplFile` is the numbers of the warnings that are turned off in the whole file, with
  a `#nowarn` for each. Use it if the file repeats code that causes a warning, such as a type that
  is marked as obsolete.
- A name is written without double backticks. The printer adds them where F# needs them. In a
  [syntax tree](syntax-wire.md) a name has the backticks that the file gave it.
- An `EntityRef` or a `ValueRef` is `A.B` if it is `Plain`, and `global.A.B` if it is `Global`. F# looks a
  plain name up in everything that is open before it tries the root. So after `open Outer`, where
  `Outer` has a namespace `System`, `System.Int32` means `Outer.System.Int32`. Use `Global` for a full
  name that always has to mean the same thing, such as the interface that a mock implements.
- A `Global` `ValueRef` has at least two names, because F# ignores the `global` in an expression with only
  one, such as `global.C ()`. To construct a type that is in no namespace, use `New`. F# doesn't find a
  declaration of the `Global` namespace in the same file from any `global` name, and says so (FS0039).
- The `Ident` `global` is an ordinary name, which is printed in double backticks. It never means the root.
- A `DocComment` is the `///` lines before a declaration, without the slashes and the one space
  that follows them. A `\n` separates two lines. F# reads it as XML if the first line that isn't
  empty starts with `<`, and otherwise as plain text; the variant has to agree. The field `doc` of a
  [syntax tree](syntax-wire.md#doc-comments) has the same form, so you can copy a comment. F# has no
  use for a comment on a `let!`, a `use!` or an `and!`, so none of those has a `doc`.
- `[<A>]` and `[<A()>]` are both an attribute of `List Empty`.
- `App` passes one argument whole, so a tuple there is one argument, `f ((a, b))`;
  `MethodApp` passes an argument list, `f (a, b)`. So `f ()`, a call given
  nothing, is a `MethodApp` of `Empty`, and `f (())`, a call given the value `()`,
  is an `App` to `Const Unit`.
- `New` is `new T (…)`, whose `args` are read as those two are: a `Value` is one
  argument passed whole, and a `List` an argument list. `new T ()` is of
  `List Empty`.
- A `NamedArg` is `x = e`, or with `as_option` `?x = e`, which gives an optional
  parameter the option `e`.
- `Index` passes one index whole, so a tuple there is one index that is a pair,
  `e.[(a, b)]`.
- `Slice` is `e.[a .. b]`, without `from` `e.[.. b]`, without `to` `e.[a ..]`, and
  without either `e.[*]`.
- `TypeApp` is `f<int>`, or `e.M<int>` of a `Member`. What it names may be a type,
  as in `C<int> ()`, which is an `App` of it.
- `Prefix` is `-x`, which applies `~-`. `App` of the `OpValue` `-` subtracts.
- `[a; b]` is `Elements`. A `Comp` that F# would read as elements is refused.
- `Computation`'s builder is never `seq`, whose body F# reads as a list's.
- In a `Pat`'s `Ctor`, `exprs` are an active pattern's arguments, which F# reads
  as expressions, and `last` is the pattern matched.
- Each group of a `Method`'s or a member's `params` is one parenthesised list of
  arguments. A `Method` whose `params` are `[[a b] [c]]` and whose `return_type` is
  `t` is `a * b -> c -> t`.
- A `Property` with no `index` is `abstract P : t`, and has ` with set` or ` with get, set`
  after it if its `accessors` are `Set` or `GetSet`. The `index` of
  `abstract Item : a * b -> t with get` has the two parameters `a` and `b`.
- A `ParamGroup`'s `Unit` is `()`.
- A `MemberBody`'s `Expr` is what follows the name of `member this.M (a) : t = e`. `Accessors` is
  the `with get (i) : t = e and set (i) (v) : unit = e` of a property.
- The `index` of a `Getter` or a `Setter` has a pattern for each argument in the brackets of
  `x.[i, j]`. With none, the getter is `get ()` and the setter is `set (v)`. A tuple pattern is one
  argument that is a pair, `get ((i, j))`.
- An `InstanceMember`'s `self_id` is what the member calls its instance: the `this` of
  `member this.M`, or the `_` of `member _.M`, which is `Underscore`.
- An `InterfaceImpl` is `interface I with …` as a `TypeMember`, and
  `{ new I with … }` as an `Object`. With no members neither has a `with`.
- A `TypeExtension` is `type T<'a> with …`, whose `typars` are what its members
  call the parameters of `T`.
- A `ParamLabel` is the `[<A>] ?x` of a slot's parameter `[<A>] ?x: t`; one that
  is optional has for its `ty` the type of the value given, `t` and not an option.

## Why this format

Measured on three trees: the lowering of the compiler corpus's largest file that
the tree holds whole (`ClassTypeVisibilityNamespaceRootWithFsi.fs`), the same of
WoofWare.Myriad's (`TestSwaggerParse.fs`), and what the tree holds so far of its
largest generated file (`GeneratedSwaggerGitea.fs`). Instructions retired are of
an optimised build; the counts of allocations leave out a buffer's growth.

| tree | format | bytes | write: instructions, allocations | read: instructions, allocations |
| --- | --- | ---: | ---: | ---: |
| `ClassType…WithFsi` (743,797 bytes of F#) | this one | 58,404 | 0.19 M, 1 | 1.72 M, 1,899 |
| | with a table of strings | 35,760 | 0.76 M, 222 | 1.68 M, 1,900 |
| | as text | 62,780 | 1.59 M, 1 | 3.86 M, 1,899 |
| `GeneratedSwaggerGitea` (137,008) | this one | 131,120 | 1.35 M, 1 | 21.4 M, 23,821 |
| | with a table of strings | 43,041 | 4.57 M, 1,032 | 20.5 M, 23,822 |
| | as text | 173,248 | 6.73 M, 1 | 26.4 M, 23,821 |
| `TestSwaggerParse` (1,957) | this one | 1,619 | 0.02 M, 1 | 0.19 M, 228 |
| | with a table of strings | 1,478 | 0.09 M, 58 | 0.20 M, 229 |
| | as text | 2,058 | 0.09 M, 1 | 0.27 M, 228 |

"With a table of strings" writes a repeated string as the index of its first
use. "As text" is a lower bound for JSON: the same values in the same order, with
numbers in decimal, strings quoted and no names or brackets.

The table makes the wire smaller and does not make it cheaper to read, since
each name is checked and allocated wherever it stands, and it is one more thing
for each writer to keep. Text costs more in every column. What a wire crosses is
memory, so its size buys little.

Protocol Buffers was not measured. Its C++, Java and C# readers stop at a depth
of 100 unless told otherwise, and a file of the compiler's corpus that is no
stress test nests 1,007 levels (a thousand statements one after another).
That file is also why the bound is not lower than 1024. WoofWare.Myriad's
deepest nests 31.
