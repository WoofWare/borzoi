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
  fields are the type's accessors, by their names.
- `&T`, for a node type `T`, is a reference to a node of that type.
- `&T =`, for one of the facade's dispatch enums, such as `Expr`, has a line for
  each of the enum's variants. An `&Expr` is a reference to a node of any of the
  types those lines name, and which variant it is of is by that type.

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

## What has no wire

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
| 4.6, 4.7 | `v4_6.txt` | `0xe26e15e3e32a2e6e` |
| 5.0, 6.0, 7.0 | `v5.txt` | `0xa920e5c6fee511be` |
| 8.0 | `v8.txt` | `0xfb7adf0e24a9c7d5` |
| 9.0, 10.0 | `v9.txt` | `0xc51c41f6ad46251f` |
| 11.0 | `v11.txt` | `0x9b7e52596bce3514` |
