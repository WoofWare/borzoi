# #2197: a property or literal renamed by `[<CompiledName>]`

Branch `claude/renamed-members-2197`, one commit on `066dfe0`: `756c2576f5a7161a4d64caf8dfd1bb21f78a08f6`.

## What it claims

- A renamed property of a class, struct, record, union or exception, and a
  renamed literal of a module, is known by its F# name. The compiled name no
  longer finds it. The program in the issue and the swapped pair in its comment
  now go where F# goes.
- **No member that `main` answers rightly loses its answer, but for the
  `static member val` below.** I dumped every member that `main`'s reader and this
  one give for every DLL in the packages, 191 of them, and compared the two. They
  differ in two modules, and each gains one literal: `String.empty` in ExtCore and
  `setCookie` in Suave.
- A renamed property's computed documentation ID has the F# name, as the
  compiler writes it.

A property's accessors keep its F# name (`get_Prop`), and the F# signature has a
literal's. An event keeps its F# name when it is renamed, so it needed nothing.

## The findings of round 1

1. **Two properties that compile to one.** The splitting is gone, and the clone
   with it. Neither property is given, and both F# names are marked as unread. That
   settles the nullability and the `Obsolete` mark.
   One case differs from what you wrote. Where both can be *read*, the compiled
   property has only the first one's getter, and its type and attributes too. So the
   first keeps its answer, and only the second is marked.
2. **An ordinary method called `get_P`.** It must have the `SpecialName` flag now,
   which the compiler puts on every accessor (`IlxGen.fs`, `GenMethodForBinding`).
   The fixture has `get_A` and `set_B` beside an inherited `A` and `B`.
3. **The sweep finds the renames by itself.** F#'s own list gives a property's
   compiled name as its accessor's, so it doesn't show a rename. The sweep goes by
   names instead: F# has one that the metadata of the type lacks, which has one that
   F# lacks, or two names have each other's types. Each such member must have F#'s
   type under F#'s name, or an unread mark. A DLL that borzoi can't read fails the
   sweep. A fixture test checks that the rule finds eight known renames.

## What it doesn't claim

- **One answer is still lost.** `[<CompiledName("X")>] static member val P = … with
  get, set` compiles to two properties, one to read and one to set. borzoi used to
  answer `P` with the second, which has the right name and type. It now sees two
  and gives none. A rule for it takes more than one line, so I left it.
- An inherited static (`Derived.Prop`) gets no answer, renamed or not, as before.
- Two literals of one compiled name get no answer.

## How I know

`renamed_members_diff` builds a library with the real compiler.

- Every public property and literal has F#'s type under F#'s name, and the names
  that the reader says it couldn't read are listed exactly.
- 91 uses, by F# and compiled names, some where an older or an inherited member has
  the same names. borzoi answers 47 as F# does, with the same type, gives no answer
  for the 15 listed in the test, and none of the rest are F# names.

**This is rare in practice.** Of the 99 F# libraries that F# reads alone, one has a
renamed property or literal (`String.empty` in ExtCore), and it agrees.

Undoing each part fails the tests: the pair, the `SpecialName` flag, the second
property's mark, and the literal's name.

## A manifest that moved

One line of `doc_id_fsharp/DocIdsFs.txt`, `SharedName.First`, from a miss to a
hit: the documentation that the compiler wrote for `First` now finds the property
that `get_First` backs.

## Checks

- `cargo fmt --check`, Clippy (workspace, and `assembly` and `sema` without
  features) and strict rustdoc: clean. Clippy ran before the last amendment, which
  changed only the test file below.
- `borzoi-assembly`: 596 library tests and 7 doctests pass. Of the other 500, one
  failed: `projector_fsharp_properties` still expected both properties of a pair,
  as my first version gave them. It now expects both as unread, and passes.
- The new tests, the sweep over packages and the undo checks: as described above.
- **Not finished:** the whole `borzoi-sema` suite and the project gate's first step.
  They are running now, and I'll update this report.
- **Left to CI:** the tests of `borzoi`, `borzoi-corpus-diff` and
  `borzoi-oracle-harness`, the `sema` and `lsp` sweeps, and the gate's other steps.

## Not checked

- No subagent has reviewed this version. One reviewed the first.
- Libraries built by VB, or edited by hand.
- `cst`, `msbuild`, `nuget` and `print` tests: nothing they use changed.

## For whoever merges

This branch, #108's and #2171's each add the same `library-members` request to
`tools/fcs-dump/Program.fs` and its reader in `common/mod.rs`, word for word. #2171
conflicts with this one in `fsharp_pickle_merge.rs`, in one place. I'll rebase it
once this lands.
