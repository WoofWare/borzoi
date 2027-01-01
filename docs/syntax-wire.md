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

No comment is here, and that includes doc comments.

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
Its accessors are in the fields `getter` and `setter`, and each has its own `access`.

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
  type parameter is there without its `'` or `^`. Keywords, operators, comments and the inactive
  branches of an `#if` are not.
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

If a node has two lists that can contain the same thing, or that divide things between them, then the
`Unsupported` is in both. These are `decls` and `sig_decls`, and the `members` and `extra_impls` of an
`ObjExpr`. An item of a record is never an `Unsupported` itself, because it would be missing from
`fields`. Instead, the `Unsupported` stands for the whole record: its `&TypeDefnRepr` in a type, or its
`&Expr` in an expression.

## What has no wire

If a file has syntax that the version doesn't have, and nothing around it that can be an
`Unsupported`, then it has no wire. An example is a new modifier on the module at the top of the file.

A file whose parse has an error has no wire. The host refuses to answer with it,
and says what the errors are.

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
| 4.6, 4.7 | `v4_6.txt` | `0xfc9ea97321afdcfa` |
| 5.0, 6.0, 7.0 | `v5.txt` | `0xeb18ab9084d1a23d` |
| 8.0 | `v8.txt` | `0x67e6c82d29bf81c7` |
| 9.0, 10.0 | `v9.txt` | `0x10ff212950ad0fc8` |
| 11.0 | `v11.txt` | `0xbedff1e9bc8dd811` |
