# The wire form of a syntax tree

A source generator that asks for the syntax tree of an F# file is given bytes
(WoofWare/borzoi#1744). This is the format of those bytes. It is
[`print-wire.md`](print-wire.md)'s, but for one kind of value, a reference to a
node.

What a tree holds is what the *facade* of its language version answers: the typed
syntax tree that `borzoi-cst` publishes for each version of F# and never breaks
([`ast-versioning-plan.md`](ast-versioning-plan.md)). Each distinct facade has a
schema here, `crates/syntax-wire/schemas/<facade>.txt`, which `tools/astgen` writes
from the facade's lock. `crates/syntax-wire` reads the bytes.

**Nothing here is promised yet.** A wire starts with the digest of the schema it
is written to, and a reader refuses any other. A published facade's lock may gain
an accessor, and if it answers with more than a range the schema is then another
one, so a generator built before that refuses a wire written after it until it is
built again.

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

- `Language` has a variant for each version of F# the facade is of. A version's tag
  is the same in every schema.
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

- A token is its text. The kind of a token is not versioned, so it is not here.
- A range is not versioned either. An accessor that answers with a range alone,
  `ActivePatName`'s `name_range`, has no field, and one that answers with a name
  and its range has the name for its field.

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
header left out, and then of the schema's, its comments and its `Language` left
out; each word is followed by a space. A version of F# published later whose syntax
tree is an earlier one's joins that facade's `Language`, and changes nothing about
the wires of the versions there before it.
