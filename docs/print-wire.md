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

Doggerel refuses bytes that are not a `File`. It also refuses some files that F# would reject, and
some that it can't be sure about. This section has every rule.

A file that Doggerel accepts can still fail to compile. Doggerel doesn't look names up or check
types, so it can't tell that a function doesn't exist or is given the wrong argument.

Three things are allowed that you might not expect:

- A list can be empty, unless the grammar has a `1` or a `2` after it. So a module, a namespace or a
  file can have no declarations.
- Any pattern can be a parameter, such as the `Typed` pattern in `let f (x : int) = x`.
- Two sections can have the same namespace, if they don't declare the same names.

Doggerel stops at the first problem that it finds. The message says what is wrong, and where in the
file:

```text
rejected declaration (DuplicateTypar(TyparName("a"))) at file.contents.AnonModule.decls[0].Types.defs[0] (byte 20)
```

To find a message's rule, look for the first word or phrase in the message that is in bold below. A
rule is for files in every version of F#, unless it starts with the versions that it is for.

A number such as FS0037 is F#'s own error. It is from the latest F# that the rule is for, so an
older version or an older compiler may accept the same file. An example without a number is a file
that the latest F# accepts, or one that it only says it can't parse.

### Versions and builders

- **doesn't support**: a form that the grammar marks `from F# 8.0`, for example, in a file with an
  older `language`.
- **requires a computation expression builder**: a form that the grammar marks
  `in a builder's body`, in a list or an array.

### Names

An `Ident` can be any text, such as `type` or `my value`, except:

- **Empty**: no text.
- **Wildcard**: `_`. A pattern, a `use` and a `self_id` each have a form for it.
- **Unspellable**: a name with a backtick, a tab or a line break. Doggerel can't write these.
- **CompilerGenerated**: a name with an `@`, as in `a@b` (warning FS1104). F# uses these itself.
- **OperatorLike**: a name made only of the characters `!$%&*+-./:<=>?^|~`, as in `+`, or one of
  `.[]`, `.()`, `.()<-` and `.. ..`. To name an operator, use an `Operator`, which has its own
  rules.

Some names are `Ident`s with more rules. In these, a capital letter is one of A to Z, or a capital
from the Latin-1, Greek (without accents) or basic Cyrillic letters.

- **EntityName**: the name of a type, a module or a part of a namespace, if it has any of
  `.+$&[]/\*"`, as in `A.B` (FS0883). Write a path as a list of names.
- **UnionCaseName**: a name that isn't an `EntityName`, or doesn't start with a capital letter, as
  in `circle` (FS0053). Two others are allowed: `op_Nil` for the case `[]`, and `op_ColonColon` for
  `::`. From F# 7.0 a type with `RequireQualifiedAccess` could have small letters here, but Doggerel
  doesn't allow them.
- **ExceptionName**: a name that isn't an `EntityName`, or doesn't start with a capital letter, as
  in `failed` (FS0053).
- **VarName**: a name after `as`, unless it starts with a small letter of those alphabets or with
  any ASCII character that isn't a capital letter, as in `Whole`. F# could read others as a union
  case. It also can't look like an active pattern, such as `|Even|`.

A `TyparName` is the name of a type parameter without its `'`. It can't be:

- **NotPlain**: anything but an ASCII letter and then ASCII letters, digits and underscores, as in
  `a'`.
- **Keyword**: a word that F# reserves, as in `type`.

An `Operator` is the name of an operator, without parentheses. It can't be:

- **Empty**: no text.
- **NotOperatorChar**: a name with a character that isn't one of `!$%&*+-./<=>@^|~`, as in `?>`. The
  only exception is `:=`. So the tree can't hold an operator with a `?`, although F# has some.
- **Reserved**: a symbol that means something else to F#. These are `|`, `&`, `->`, `<-` and `~`,
  and any name that starts with a `.`, that has `//`, `<@` or `@>` in it, or that has a `$` beside
  something else.
- **InvalidPrefix**: a name that starts with `~`, as in `~*` (FS1208). The only ones allowed are
  `~+`, `~-`, `~+.`, `~-.`, `~%`, `~%%`, `~&`, `~&&`, and two or more `~` alone.

An `InfixOperator` goes between two expressions, and a `PrefixOperator` before one. They can't be:

- **InfixOperator**: an operator that only goes before an expression, as in `~-` (FS1208). These
  start with `~`, or with `!` but not `!=`.
- **Unnamed**: `?+` or `?-` as a prefix, since an `Operator` can't have a `?`.
- **AddressOf**: `&` or `&&` as a prefix, which would take an address.
- **NotAnOperator**: a prefix that isn't an `Operator`.
- **NotPrefix**: any other prefix than `-`, `+`, `-.`, `+.`, `%`, `%%`, two or more `~`, or one that
  starts with `!` but not `!=`, as in `~-` (FS1208). To negate something, use `-`.

### Numbers and comments

- **WarningNumber**: a number above 2147483647, as in `2147483648` (FS0203).
- **DuplicateWarning**: a warning that the file's `nowarn` has twice, as in `#nowarn "44"` and then
  `#nowarn "44"` (information FS3876).
- **ArrayRank**: an array type with no dimension, or with more than 32.
- **Blank**: a doc comment with nothing but white space in it.
- **Character**: a doc comment with a carriage return, or with a character that XML can't have.
- **ReadAsXml**: a `DocText` that F# would read as XML, because its first line that isn't empty
  starts with `<`. Spaces before that don't count.
- **ReadAsText**: a `DocXml` that F# would read as plain text, because that line doesn't.

### Patterns

The first two rules are about all of the patterns that give names to one piece of code: the
parameters of a function, a lambda, a member or an accessor, or a `let!` with its `and!`s. Other
patterns are checked alone. A name with a path isn't counted, and neither is one that starts with
one of the capital letters in [Names](#names), as it can be a union case.

- **a name is bound twice**: as in `fun (x, x) -> x` (FS0038). Doggerel is stricter than F# here.
  For example, F# accepts `fun x (Some x) -> x`, where a parameter's pattern has the name of an
  earlier parameter inside it. Doggerel also refuses the names `_arg1` and `unitVar1`, or the same
  with another number, anywhere in a parameter, as F# makes up such names itself. And if the first
  parameter has a name in its `exprs`, no later one can give that name. In a member, this is about
  the first group of parameters and the later groups.
- **bind different names**: the two sides of an `Or`, as in `function Some x | None -> 1` (FS0018).
- **ExprArg**: one of the `exprs` of a `Ctor` that F# can't read as an expression, as in
  `let (|Given|) x y = y` and then `let f = function Given _ x -> 1` (FS0723). Names, constants and
  `null` are allowed, and so are tuples, lists, arrays and annotations of allowed patterns. A `Ctor`
  is allowed if its own `last` is.
- **AliasPat**: a `Pat` after `as` that is only a name without a path, unless it starts with a
  capital letter. Use `Var`. Nor can a `Name` without a path inside the `Pat` look like an active
  pattern, such as `|Even|` (FS1209), or start with a character that is neither in ASCII nor in the
  alphabets in [Names](#names).

### Expressions and bindings

- **NamedArgs**: an argument given twice by name, as in
  `System.Uri (uriString = "a", uriString = "b")` (FS0364). An option such as `?c = None` counts
  too.
- **ListComp**: a list's or an array's own `Comp` with nothing in it but expressions, none of which
  is a `Do`. F# reads `[x; y]` as two elements, so use `Elements`. Before F# 4.7 an `if` counts as
  an expression here, unless it has a `yield`, a `yield!` or a `Do` among its statements.
- **StmtExpr**: a statement that is an expression, and that F# only reads as one in parentheses.
  These are an `IfThenElse`, a `Match`, a `LetIn`, a `Sequential`, a `TryWith`, a `TryFinally`, a
  loop, a `Typed`, and the operator `*` as a value. In a builder so is `a = b`. Most of these have a
  `Stmt` or a `CompItem` to use. From F# 4.7 a list or an array can have any of them as an
  expression.

A `let` can't be any of these. The message has `ModuleBindings` if it is a declaration, and
`LocalBindings` if it is in an expression.

- **ModuleBindings**, **LocalBindings**: an `inline` binding that isn't a function, as in
  `let inline x = 1` (FS0832).
- **ModuleBindings**, **LocalBindings**: a `mutable` binding in a `let rec`, as in
  `let rec mutable x = 1` (FS0874).
- **ModuleBindings**, **LocalBindings**: a `Pattern` in a `let rec`, unless it is `_`, as in
  `let rec (x, y) = 1, 2` (FS3521).
- **ModuleBindings**, **LocalBindings**: a `let rec` that has a name twice, as in `let rec f x = 1`
  and then `and f x = 2` (FS0037). It also can't have both an operator and a name that starts with
  `op_`, since those can be the same.
- **LocalBindings**: a `let` in an expression that has an access modifier, as in
  `let f () = (let private x = 1 in x)` (FS0646).
- **LocalBindings**: a `let` in an expression that has an attribute, as in
  `let f () = (let [<System.Obsolete>] x = 1 in x)` (FS0824).

### Types

- **DuplicateTypar**: a type parameter declared twice, as in `type T<'a, 'a> = { X : 'a }` (FS0037).
- **UndeclaredTypar**: a type parameter that the type doesn't declare, in an abbreviation, in the
  type of a field, or in the arguments of an interface, as in `type T = { X : 'a }` (FS0039). An
  exception can't declare any. Methods can use others, which are then their own. An abstract
  property can't, but Doggerel doesn't check that.
- **UnusedTypar**: a type parameter that an abbreviation doesn't use, as in `type T<'a> = int`
  (FS0035).
- **AnonymousType**: a `_` in an abbreviation, in the type of a field, or in the arguments of an
  interface that a type implements, as in `type T = { X : _ }` (FS0715).
- **DuplicateField**: two fields with one name, as in `type T = { X : int; X : int }` (FS0037).
- **FieldNamedAsGenerated**: a field with the name that F# gives to one that has none, as in
  `type T = | A of int * Item1 : int` (FS3176). The number is the position of the field that has no
  name. In a union case the first is `Item1`, and in an exception it is `Data0`.
- **DuplicateCase**: two union cases with one name, as in `type T = | A | A` (FS0037).
- **CaseNamedTags**: a union case called `Tags`, as in `type T = | Tags | B` (FS1219).
- **CaseNamedAsTester**: from F# 9.0, a union case with the name of the property that tests for
  another, as in `type T = | A | IsA` (FS0023).
- **DuplicateTester**: from F# 9.0, two union cases that would be tested for by one property, as in
  `type T = | op_Nil | Empty` (FS0438). Both have `IsEmpty`, and both `op_ColonColon` and `Cons`
  have `IsCons`.
- **DuplicateInterface**: an interface that one type implements twice (FS0888). Doggerel compares
  interfaces as they are written, so it doesn't notice that `I` and `M.I` are the same one.
- **InterfaceAtTwoTypes**: before F# 5.0, an interface that one type implements with different
  arguments, such as `I<int>` and `I<string>` (FS3350).
- **DuplicateParameter**: an abstract member with two parameters of one name, as in
  `type T = abstract M : x : int * x : int -> int` (FS3550).
- **OptionalInCurried**: an optional parameter of an abstract member that has more than one group of
  parameters, as in `type T = abstract M : int -> ?x : int -> int` (FS0440).

### Modules and namespaces

The declarations of a module or a section can't use a name twice. Values, which include functions,
are compared with each other, and so are types, exceptions and modules. Two types can have one name
if they have different numbers of type parameters. A type that has any can also have the name of a
module or an exception. Module abbreviations aren't compared.

F# gives some values, types, exceptions and modules another name in the compiled program. Inside one
module or section, Doggerel also refuses many files in which one of those is a name that is already
taken. It doesn't find all of them: for example, two values can have the same `CompiledName`.

An attribute can change a compiled name, and Doggerel can't tell which attributes do. So it looks at
an attribute's argument if there is only one and it is given without a name. If all of the arguments
are given by name, it looks at `compiledName` and `flags`. If what it looks at is a string, on a
type or a value, Doggerel assumes that the string might be a name.

- **DuplicateValue**: two values with one name, as in `let x = 1` and then `let x = 2` (FS0037).
- **DuplicateEntity**: two types, exceptions or modules with one name, as in `type T = { X : int }`
  and then `exception T` (FS0037). A module can also have the name of a type without type
  parameters, but F# then compiles the module `T` as `TModule`, so no other type, exception or
  module can be called that. F# compiles the exception `T` as `TException`, so none before the
  exception can be called that.
- **MayDuplicateValue**: two values that might have one name, as in `let size = 3` and then
  `let get_size () = 4` (FS0037). F# can compile `size` to a method called `get_size`, and to
  `set_size` too if it is `mutable`. The message is also this one if one of the names is in a
  pattern, such as `let (x, y) = …`. There, names that start with a capital letter and names in
  `exprs` count too. And if an attribute has a string that starts with `op_`, it counts as the name
  of every operator.
- **WildcardMayClaimValue**: a `let _ = …` whose attribute might give it the name of an earlier
  value. If the other value is later, the message has `MayDuplicateValue`.
- **MayDuplicateEntity**: two types, exceptions or modules that might have one name. A module `T`
  might be compiled as `TModule` if it has an attribute with an argument that Doggerel looks at, and
  that isn't written as a constant.
- **RenamesSeveralValues**: an attribute on a pattern that gives several names, as in
  `[<CompiledName "P">] let (x, y) = 1, 2` (FS0755), if that attribute might set a name. Here a name
  that starts with a capital letter counts too, as it might not be a union case.
- **UnreadableName**: an attribute on a type, or on any other value, with an argument that Doggerel
  looks at and that isn't written as a constant. Three such arguments are `null`, `typeof<int>` and
  the name of a literal.
- **UnmodelledName**: a value whose name F# might read as an operator's, as in
  `let op_Addition = 1`. These start with `op_`, or are in parentheses, which can be after `get_` or
  `set_`. Use an `Operator`.
- **ValueInNamespace**: a `let` or an expression directly in a namespace, as in `namespace N` and
  then `let x = 1` (FS0201). Put it in a module. Only `()` and `do ()` are allowed.
- **SectionsClash**: two sections that declare one name in the same namespace, as in `namespace N`
  and then `type T = { X : int }` and then `namespace N` and then `type T = { X : int }` (FS0249). A
  section `A.B` also takes the name `B` in `A`, so `A` can't have a module or an exception `B`, or a
  type `B` without type parameters. In the same way, it takes the name `A` in `namespace global`.
  Here only the names in the file count, and `TModule` for a module that F# compiles as that. But in
  `namespace global` compiled names count too, as they do inside one section.
- **SectionsMayClash**: two sections that might do that, depending on what an attribute does.

A recursive module or namespace has more rules, and so do the modules inside it. It can't have:

- **RecDecls**: an `open` after anything but another `open`, as in `module rec M` and then
  `let x = 1` and then `open System` (FS3200).
- **RecDecls**: a module abbreviation after anything but an `open` or another abbreviation, as in
  `module rec M` and then `let x = 1` and then `module L = List` (FS3201).
- **RecDecls**: a `mutable` value, as in `module rec M` and then `let mutable x = 1` (FS0874).
- **RecDecls**: a `let` with a `Pattern` other than `_`, as in `module rec M` and then
  `let (x, y) = 1, 2` (FS3521).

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
