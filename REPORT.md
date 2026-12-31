# #2197: a property or literal renamed by `[<CompiledName>]`

Branch `claude/renamed-members-2197`, one commit on `8b51c73`: `6d2eeb7f3ec1bacf2afd2f69d4a46492c9950780`.

## What it claims

- A renamed property of a class, struct, record, union or exception, and a
  renamed literal of a module, is known by its F# name. The compiled name no
  longer finds it. The program in the issue and the swapped pair in its comment
  now go where F# goes.
- **Two properties that compile to one** (one to read, one to set) are both given,
  each with its own type.
- **Two properties that can both be read** and compile to one: the compiler keeps
  the first one's getter there, and leaves the other's as a method of no property.
  The reader records that it couldn't read the second, so no older or inherited
  one is answered.
- A renamed property's computed documentation ID has the F# name, as the
  compiler writes it.

A property's accessors keep its F# name (`get_Prop`), and the F# signature has a
literal's. `Property` and `Field` have a `source_name` now, as `MethodLike` does.

An event keeps its F# name when it is renamed, so it needed nothing.

## What it doesn't claim

- **One answer is lost.** `[<CompiledName("X")>] static member val P = … with get,
  set` compiles to two properties, one to read and one to set. borzoi used to
  answer `P` with the second, which has the right name and type. It now sees two
  and gives none. An instance one gave none before either.
- An inherited static (`Derived.Prop`) gets no answer, renamed or not, as before.
- Two literals of one compiled name get no answer. Their types could tell them
  apart, and the reader doesn't try.

## How I know

`renamed_members_diff` builds a library with the real compiler.

- Every public property and literal has F#'s type under F#'s name, and the names
  that the reader says it couldn't read are listed exactly.
- 82 uses by F# and compiled names, some where an older type has the same names,
  and one type that inherits from such a type. F# binds 54 of them. borzoi
  answers 42 as F# does, with the same type, and gives no answer for the 12
  listed in the test. It answers none of the other 28.

**This is rare in practice.** 99 F# libraries from NuGet have one renamed property
or literal between them, `String.empty` in ExtCore, and it agrees.

Undoing each of the seven parts fails the tests.

## What the subagent found

It reviewed the first version. All fixed and in the fixture:

- Two properties that can both be read lost one without a record, and an older or
  inherited one answered. In one shape that was new: the name of a property that
  wasn't renamed left its own type.
- I declined a pair whose accessors say which is which.
- The use test compared names and not types, so it couldn't see a swap.
- Computed documentation IDs had the compiled name.
- Four comments were out of date.

## A manifest that moved

One line of `doc_id_fsharp/DocIdsFs.txt`, `SharedName.First`, from a miss to a
hit: the documentation that the compiler wrote for `First` now finds the property
that `get_First` backs.

## Checks

The tests ran on `39acbb9`. I then moved the commit to the newest `main`, with no
conflicts, and didn't repeat them. CI will.

- `cargo fmt --check`, Clippy (workspace, and `assembly` and `sema` without
  features) and strict rustdoc: clean on this commit.
- The whole-project gate's first step (`resolution`): passes on this commit, and
  its manifest doesn't move.
- `borzoi-assembly`: all pass (596 library, 500 others, 7 doctests).
- The seven undo checks ran before the last edits, which moved a test helper and
  changed a comment, a manifest line and `fsharp_member_diff`.
- `borzoi-sema`: 374 library tests and 4 doctests pass. Of the others, 1,930
  passed and two failed, both in `fsharp_member_diff`: they expected no answer for
  a property renamed by `[<CompiledName>]`, which this change answers. F# binds
  both uses and agrees on the member and its type. I moved the two pins, and the
  group passes (5).
- **Left to CI:** the tests of `borzoi`, `borzoi-corpus-diff` and
  `borzoi-oracle-harness`, the `sema` and `lsp` sweeps, and the gate's other
  steps. None has run on this branch. This branch adds a field to struct literals
  in `lsp` and `corpus-diff`, and Clippy compiled those.

## Not checked

- The final version wasn't reviewed by a second subagent.
- Libraries built by VB, or edited by hand.
- `cst`, `msbuild`, `nuget` and `print` tests: nothing they use changed.

## For whoever merges

This branch, `claude/library-active-patterns-108` and
`claude/shared-compiled-names-2171` each add the same `library-members` request
to `tools/fcs-dump/Program.fs` and its reader in `common/mod.rs`, word for word,
so that each stands alone. #2171's branch has the same `type_writer.rs` too.
#2171 and #2197 both change `fsharp_pickle_merge.rs`'s
`rebuild_module_member_list` and the same manifest, in different places.
