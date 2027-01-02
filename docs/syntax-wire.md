# The wire form of a syntax tree

A source generator that asks for the syntax tree of an F# file is given bytes
(WoofWare/borzoi#1744). This is the format of those bytes. It is
[`print-wire.md`](print-wire.md)'s, but for one kind of value, a reference to a
node.

What a tree holds is what the *facade* of its language version answers: the typed
syntax tree that `borzoi-cst` publishes for each version of F# and never breaks
([`ast-versioning-plan.md`](ast-versioning-plan.md)). Each distinct facade has a
schema here, `crates/syntax-wire/schemas/<facade>.txt`, which `tools/astgen` writes
from the facade's lock. `crates/syntax-wire` writes and reads the bytes.

This format is part of [the protocol that generators speak](generator-protocol.md), and has the
protocol's version. A wire starts with the digest of the schema it is written to, which says
which facade it is of, and a reader refuses any other. In one version of the protocol, the schema of
each version of F# is always the same. A published facade's lock may gain an accessor, and if it
answers with more than a range then the schema is another one. That needs a new version of the
protocol, and a generator that uses an older version is still given the older schema.

## Values

A wire is one `File`, and ends where it ends. A value is written as its parts in
order, with nothing between or around them:

| type | bytes |
| --- | --- |
| `digest` | 8 bytes, the lowest first |
| `uint` | an unsigned number of at most 64 bits: seven bits a byte, the lowest first, with the top bit set on every byte but the last (LEB128), in the fewest bytes that hold it |
| `u32` | a `uint` in the range of the type |
| `i32` | a signed number `n` in the range of the type, as the `uint` `2n` if it is not negative and `-2n - 1` if it is |
| `bool` | the `uint` 0 for false and 1 for true |
| `string` | the number of its bytes, a `uint`, then that many bytes of UTF-8 |
| `T?` | the `uint` 0 for none, or 1 and then a `T` |
| `[T]` | the number of its elements, a `uint`, then each `T` |
| `&T` | a node before the one this is in: how many places before, a `uint`, so 1 is the node just before |
| a record | each of its fields, in order |
| a union | the `uint` before the variant's name, then each of the variant's fields, in order |

## The schema

A schema gives a record as `Name = field:type …`, and a union as `Name =` and a
line for each variant. What follows `--` is a comment. Every schema has these:

- `File` is the whole wire. Its `nodes` are every node of the tree, once each, after
  every node it refers to. The last is the root, a node of `&ParsedInput`'s types. A
  reader need not refuse a node written twice, or one that the root does not lead
  to.
- `Node` is a union with a variant for each of the facade's node types, whose
  fields are the type's accessors, by their names. It has one more, `Unsupported`, which
  [no facade has](#syntax-that-the-version-doesnt-have).
- `&T`, for a node type `T`, is a reference to a node of that type.
- `&T =`, for one of the facade's dispatch enums, such as `Expr`, has a line for
  each of the enum's variants. An `&Expr` is a reference to a node of any of the
  types those lines name, and which variant it is of is by that type. Most of them have a last
  line for `Unsupported`.

What a facade's accessors answer is written as it is, but for this:

- A token is its text. The kind of a token is not versioned, so it is not here. A name that
  the file writes in double backticks has them here too. A [print tree](print-wire.md) has names
  without them, so take them off a name before you copy it to one.
- A range is not versioned either. An accessor that answers with a range alone,
  `ActivePatName`'s `name_range`, has no field, and one that answers with a name
  and its range has the name for its field.

### What a tree leaves out

If Doggerel reads a file as F# does, then the tree says all that F#'s own syntax tree says, except for
these:

- Where anything is in the file. So the tree has the word `__LINE__`, and not its value.
- The path of the file. If a file has neither a namespace nor a module declaration at its top, F# names its
  module after the file, so the tree doesn't have that name. It is a module whose `is_anon` is true.
- Comments, unless they are the doc comments of declarations.
- `#nowarn` and `#warnon`.
- `#if`, `#else` and `#endif`. The tree has the code that the symbols in the [manifest](generator-manifest.md)
  select, which might not be the symbols that the project is built with. Nothing says that there is other code,
  or that this code has a condition.
- Words and signs that can be there or not without a difference, such as the `in` after a `let`, the `|` before
  a first case, or `;;`.
- Which of two ways to write the same thing the file uses: `elif` or `else if`; `for x in xs -> y` or
  `for x in xs do yield y`; `A<int>.B` or `A<int>.B< >`; `exception E` or `exception E with`, where
  nothing follows the `with`; a separator after the last field of a record, or none; and, in a call such
  as `(^a : (static member M : ^a -> int) x)`, `^a` or `(^a)` before the colon.

This is tested, but not proven. If two files that mean different things have the same tree, and this list
doesn't say why, then that is a bug.

### Names and paths

A `LongIdent` is a path, such as `System.Int32`. Most of its `idents` are names, but some aren't:

| not a name | where it can be |
| --- | --- |
| `_` | the first part of `GetSetMember.name`, `LongIdentPat.head` |
| an operator | any part of `DotGetExpr.long_ident`, `LongIdentExpr.long_ident`, `RecordField.field_name`; the last part of `GetSetMember.name`, `LongIdentPat.head` |
| `base` | the first part of `LongIdentExpr.long_ident`, `RecordField.field_name` |
| `global` | the first part of any path, but for `DotGetExpr.long_ident`, `ExternDecl.name`, `LongIdentAppType.path`, `ModuleAbbrevDecl.ident`, `ModuleOrNamespace.long_id`, `NestedModuleDecl.long_id` |
| `mod` | any part of `DotGetExpr.long_ident`, `LongIdentExpr.long_ident`, `RecordField.field_name`; the last part of `GetSetMember.name`, `LongIdentPat.head` |
| `new` | the whole of `LongIdentPat.head` |
| `or` | any part of `DotGetExpr.long_ident`, `LongIdentExpr.long_ident`, `RecordField.field_name`; the last part of `GetSetMember.name`, `LongIdentPat.head` |

For example, there is one in each of `member _.P = 1`, `List.(@)`, `base.Dispose`, `global.System.Int32`,
`7 mod 2` and the constructor `new (x) = T(x, 1)`. The field `ident` of a `NamedPat` or a `ValSig` can be
`mod`, `or` or an operator too.

An operator has the text that it has in the file. So `.. ..`, which makes a range with a step, can have any
number of spaces in it.

To tell one of these from a name, look at it before you take the backticks off. A name that has
backticks is always a name: `` ``global`` `` is one, and `global` isn't.

**If you copy a path to a print tree, look for `global` first.** An `Ident` takes the text of any word, so
if you copy this one, you get a name that is printed in backticks. Then ``` ``global``.System.Int32 ``` is a
path from something that is called `global`. Instead, use the `Global` form of an
[`EntityRef` or a `ValueRef`](print-wire.md), with the names that come after it, or refuse the path.

The others can't go wrong without an error, or don't matter, but for one operator:

- An `Ident` refuses an operator and `_`. The print tree has other nodes for operators. **But it takes
  `.. ..` with more than one space in it**, and prints that as a name in backticks. If you copy the
  definition of this operator, you define a function with an odd name instead. So look for it, whatever
  spaces it has.
- In F#, `base` and `mod` mean the same with backticks as without.
- `or` is only there if the file has `(or)`, which Doggerel reads and F# doesn't. So that file doesn't
  compile.
- `new` is only in a `MemberMethod` whose `leading_keyword` is `New`.

**The name of an active pattern** in parentheses, such as `(|Even|_|)`, isn't in `idents` at all. It is in one of
these fields:

| field | where the name is |
| --- | --- |
| `LongIdentPat.active_pat_name` | after the `head`, as in the pattern `Numbers.(\|Even\|_\|) x` or the member `x.(\|Even\|_\|) y` |
| `NamedPat.active_pat_name` | in place of the `ident` |
| `ValSig.active_pat_name` | in place of the `ident` |
| `LongIdent.active_pat_names` | in any other path, as in the expression `Numbers.(\|Even\|_\|) x`. `active_pat_positions` says how many of the `idents` come before each |

So if you copy a path and not this, look at the field and refuse if it has something. The `name` of a
`GetSetMember` doesn't say that there is one: look at the `active_pat_name` of its `head_pat`.

F# reads ``` ``|Even|_|`` ``` as the name of an active pattern too, and that one is like any other name in
backticks: it is one of the `idents`, or the `ident`. As an `Ident`, it still means the active pattern.

### Fields that are easy to miss

These pairs mean different things, and most of them differ in only one field:

| F# | how they differ |
| --- | --- |
| `-x`, a negation, and `(-) x`, a function that subtracts from `x` | `is_prefix` of the `AppExpr` is true for the first |
| `(f x)[0]`, which can be an index, and `(f x) [0]`, which is a call | `is_adjacent` of the `AppExpr` is true for the first |
| `f(?x = y)`, which passes an option, and `f(x = y)`, which passes a value | in the first, the name is a `LongIdentExpr` whose `is_optional` is true. In the second, it is an `IdentExpr` |
| `extern string \| null f()` and `extern string f()` | `null_positions` of the `ExternRet` is empty for the second. An `ExternArg` has it too |
| `T(1) then f ()` and `T(1); f ()`, in a constructor | in the first, `after_then` of the `SequentialExpr` has the position of `f ()` |
| `let private a, b = 1, 2` and `let a, b = 1, 2` | in the first, the `NamedPat` of `a` has an `access`. A modifier before the name of a whole binding is the `access` of the `Binding` |

A [print tree](print-wire.md) has no form for an `extern`, for a `then` like this one, or for a modifier inside a
pattern. So if you copy to a print tree, refuse those.

A directive such as `#r "a.dll"` is usually one of the `decls` of its module or namespace. If it comes before
the file's first `namespace`, it is in the `hash_directives` of the file.

`__LINE__`, `__SOURCE_FILE__` and `__SOURCE_DIRECTORY__` are here as those words, without their values.
On another line or in another file, they mean something else. So if you copy expressions, refuse these,
unless that is what you want.

### Units of measure

F#'s parser doesn't know which names in a type are units of measure. So a product that is written with a
space has the same form in the tree as a type that is written after its argument:

| F# | the argument of the outer type |
| --- | --- |
| `float<kg m>` | an `AppType` with `is_postfix`. Its `type_name` is `m`, and its `type_args` are `kg` |
| `ResizeArray<int list>` | an `AppType` with `is_postfix`. Its `type_name` is `list`, and its `type_args` are `int` |

If you copy the first as you would the second, you get `float<m<kg>>`, which F# refuses (FS0707). The same
happens with `[<Measure>] type N = kg m`. The tree can't tell you which of the two it is. So either refuse
a type with `is_postfix` unless you know its name, such as `list` or `option`, or tell your users to write
`kg * m`.

The other forms are safe, or can't be mistaken for something else:

- `kg * m` is a `TupleType`, as `int * string` is. If you copy it as a tuple, F# reads it as the product.
- `m / s` is a `TupleType` with a `Slash` in it, and `m^2` is a `MeasurePowerType`. A print tree has no form
  for either, so refuse them.
- After a number, as in `1.0<kg m>`, there can only be units. They have nodes of their own, such as
  `MeasureSeq` for this product. A print tree has no form for these either.

### Doc comments

The field `doc` is the text of the `///` comment on a declaration, or nothing if it has none. These nodes
have it:

| node | what it is |
| --- | --- |
| `ModuleOrNamespace`, `NestedModuleDecl` | a module. F# ignores a comment on a namespace, so a namespace has none |
| `TypeDefn` | a type, or an extension of one |
| `ExceptionDefnDecl` | an exception. Its `union_case` has none |
| `Binding` | a `let` or `use`. Each binding after an `and` has its own. Also a member, in the field `binding` of a `MemberMethod` |
| `GetSetMember`, `AutoProperty` | a property with accessors, or a `member val` |
| `ValSig` | an abstract slot, or a `val` or a member in a signature file. It is the field `val_sig` of those |
| `ImplicitCtor` | the constructor in a type's header |
| `ExternDecl` | an `extern` |
| `RecordFieldDecl`, `ValField`, `UnionCaseField` | a field of a record, a class or struct, or a union case |
| `UnionCase`, `EnumCase` | a case of a union or an enum |

For example, `Get` has the doc ``Gets the value.\n\nThere may be none.`` here:

```fsharp
type IStore =
    /// Gets the value.
    ///
    /// There may be none.
    [<Obsolete>]
    abstract Get : string -> string option
```

The text is the lines of the comment, with a `\n` between each two. Each line is without the `///`, and
without one space after that if there is one. A comment of one empty line is the empty string.

The `DocText` and `DocXml` of the [print tree](print-wire.md) have the same form, so a generator can copy
a comment to what it generates. Find the first line that isn't empty or only spaces. If it starts with `<`,
after any spaces, use `DocXml`, and otherwise `DocText`. Neither of them allows a text that is only white
space, or one with certain control characters. So the generator has to leave out a comment like that, or
refuse the file.

The tree has a comment wherever F# attaches one, and nowhere else. So these have no effect:

- a comment after the declaration's attributes, or after its first keyword. But if there is none before
  an `and`, then one just after it counts;
- a comment on something that isn't in the table above, such as a parameter, a `let!` or an `open`;
- the lines of a comment before an ordinary comment, if there are more `///` lines after that;
- a comment that starts with `////` or with `(**`.

Blank lines, ordinary comments and `#line`, `#if` or `#nowarn` directives can be between a comment and its
declaration.

If a declaration is in the syntax that an [`Unsupported`](#syntax-that-the-version-doesnt-have) stands for,
then the tree doesn't have its comment either.

### The accessors of a property

The field `prop_kind` says which accessors a declaration names after `with`. These nodes have it:
`AbstractSlot`; `MemberSig`, which is a member in a signature file or in a constraint; and
`AutoProperty`, which is a `member val`. For example:

| F# | `prop_kind` |
| --- | --- |
| `abstract P : int` | `Member` |
| `abstract P : int with get` | `PropertyGet` |
| `abstract P : int with set` | `PropertySet` |
| `abstract P : int with get, set` | `PropertyGetSet` |
| `abstract Item : int -> string with get` | `PropertyGet` |
| `abstract M : int -> string` | `Member` |

`Member` only says that there is no `with`. F# then decides by the type, which is the field `ty` of
the node's `val_sig`. If that is a function type (a `FunType`, or a `ConstrainedType` whose `base` is
one), the declaration is a method, or a constructor if it is a `new` in a signature file. Otherwise
it is a property with a getter, so the first two lines of the table declare the same property. For an
`AutoProperty`, `Member` always means a property with a getter.

An accessor can have an access modifier of its own, as in `with get, private set`. In a `MemberSig`
or an `AutoProperty`, the fields `getter_access` and `setter_access` hold those modifiers. The field
`access` holds only the modifier of the whole property, which is written before its name. An
`AbstractSlot` has none of these fields, because F# refuses a modifier there.

A property whose accessors have bodies, such as `member x.P with get () = 1`, is a `GetSetMember`.
Its accessors are in the fields `getter` and `setter`, and each has its own `access`. The property
or one accessor can be `inline`, so both have `is_inline`. F# checks the accessors in the order in which
they are written, so a property can compile in one order and not in the other. A print tree always
writes the getter first. So if `is_setter_first` is true, refuse instead of copying the property to a print
tree.

### Syntax that the version doesn't have

Suppose that your generator asks for a file as F# 11, and that the project uses a later version of F#
that has a new kind of expression. A later Doggerel can still give you that file as F# 11, with an
`Unsupported` in place of each piece of syntax that F# 11 doesn't have. So a new kind of expression
in one function doesn't keep you from reading the types of the same file.

No Doggerel writes an `Unsupported` yet, but it has to be in the format now. If it were added later, the
generators that people had already built couldn't read it.

An `Unsupported` stands for exactly one piece of syntax. These references can be to one: `&Expr`,
`&Measure`, `&MemberDefn`, `&ModuleDecl`, `&Pat`, `&RationalConst`, `&SigDecl`, `&Type` and
`&TypeDefnRepr`. Syntax can also be new in a part of the file that has none of these, such as a new
modifier on a union case. Then the `Unsupported` stands for the nearest thing around it that can be
one, which here is all the cases of the union together.

**A generator has to refuse if it needs a part of the file that is an `Unsupported`.** It can ignore
one anywhere else. An `Unsupported` is never the same as something that is absent:

- Don't treat it as the end of a list, or as a `None`.
- Look out for code that picks out the variants that it knows and skips the others, such as
  `if let MemberDefn::Member(m) = member` in Rust. That silently skips a member that is an
  `Unsupported`. Instead, `match` on every variant, with no `_`.

It has two fields:

- `identifiers` is every identifier in the source that the `Unsupported` stands for, once each, in the
  order of their first appearance. They are written as in the source, so some have double backticks.
  Words such as `get` that F# only treats specially in some places are included, and the name of a
  type parameter is there without its `'` or `^`. Keywords, operators, comments (doc comments too) and
  the inactive branches of an `#if` are not.
- `what` says what the syntax is, for a person to read. You can put it in the reason when you refuse.
  It can change in any release, so a program shouldn't look at what it says.

`identifiers` is the only thing that a program should read. An `Unsupported` can only hide a
declaration, an attribute or a use of a name if the name is one of them. For example, to find the types
with the attribute `[<MyMarker>]`, a generator looks at every declaration. If a declaration is an
`Unsupported`, the generator takes the backticks off each identifier:

- If one of them is `MyMarker` or `MyMarkerAttribute`, the generator refuses. It can't tell whether
  there is a type with the attribute in there, or only another use of the name.
- Otherwise, no type in there has the attribute, and the generator can go on.

To look for a type by its name, compare the last part of the name in the same way. But if something
isn't in `identifiers`, that only tells you about names. It tells you nothing else about what is hidden,
such as whether it is a type. Nor does it tell you about an operator, whose name is not an identifier.

**An `Unsupported` among the declarations might be an `open`, or something like one.** An `open` can change what
the code after it means, and doesn't mention the names that it changes. So none of them has to be in
`identifiers`. This matters if you copy code from a declaration, along with the `open`s before it. If there is
an `Unsupported` before the declaration, in the same module or namespace or in one around it, then refuse.

If you leave out the `open`s, the code that you copy can mean something else without an error, even if you can
see every `open`. For example, after `open Outer`, `System.Int32` can be a type in `Outer.System`, and `+` can be
an operator that `Outer` defines. The namespace or module that the code is in matters in the same way, because
the code can use what is in there without an `open`.

If a node has two lists that can contain the same thing, or that divide things between them, then the
`Unsupported` is in both. These are `decls` and `sig_decls`, and the `members` and `extra_impls` of an
`ObjExpr`. An item of a record is never an `Unsupported` itself, because it would be missing from
`fields`. Instead, the `Unsupported` stands for the whole record: its `&TypeDefnRepr` in a type, or its
`&Expr` in an expression.

## What has no wire

If a file has syntax that the version doesn't have, and nothing around it that can be an
`Unsupported`, then it has no wire. An example is a new modifier on the module at the top of the file.

A file whose parse has an error has no wire. The host refuses to answer with it,
and says what the errors are. It also refuses a file with [a directive that it can't
read](generator-protocol.md#directives-that-the-host-cant-read), or with a line that is too long.

## Why a list of nodes

The accessors of a node may answer with one node twice. A record expression's
`fields` are among its `items`, a module's `decls` and `sig_decls` may share a
node, and a type's `constraints` are its `typar_decls`' as well. Written each time
it is reached, the innermost of three records in one another would be written
eight times. Of every twelfth file of the compiler's corpus, read as F# 11, the
worst has 5.1 times as many nodes counted so, and the largest (`TypedTree.fs`,
24,135 nodes) 2.2 times. In the list a node is written once, and what reads it can
tell that it is one node.

A list is also read by a loop, so a deep tree needs no deep stack, and there is no
bound on nesting to state.

## The schema's digest

`schema` is the 64-bit FNV-1a hash of the words of the table of values above, its
header left out, and then of the schema's, its comments left out; each word is
followed by a space.

It says which facade the wire is of. A facade may be of several versions of F#
whose syntax trees are alike, and which of them the file was read as is not here:
whoever asked for the tree named it.

The words are those of the files as they are written, so the `|` and the backticks of the table
count. A word ends at any white space. The table's header is its first two rows. The hash is not
started again for the schema.

These are the schemas, and the versions of F# that each is for:

| F# | schema | digest |
| --- | --- | --- |
| 4.6, 4.7 | `v4_6.txt` | `0x87a37e280abbba22` |
| 5.0, 6.0, 7.0 | `v5.txt` | `0x6211549784da5993` |
| 8.0 | `v8.txt` | `0x2c43670abdf54ee7` |
| 9.0, 10.0 | `v9.txt` | `0xc1355826f85a0068` |
| 11.0 | `v11.txt` | `0xc5847f19308daebf` |
