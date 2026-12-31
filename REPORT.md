# #2197: a property or literal renamed by `[<CompiledName>]`

Branch `claude/renamed-members-2197`, one commit on `ce1e07c`: `044de4db3d784189126048cb0bc652a6c8bd564e`.

## What it claims

- A renamed property of a class, struct, record, union or exception, and a
  renamed literal of a module, is known by its F# name. The compiled name no
  longer finds it. The program in the issue and the swapped pair in its comment
  now go where F# goes.
- **No member that `main` answers rightly loses its answer, but for the
  `static member val` below.** I dumped every member that `main`'s reader and this
  one give for every DLL in the packages, 191 of them, on this very commit, and
  compared the two. They
  differ in two modules, and each gains one literal: `String.empty` in ExtCore and
  `setCookie` in Suave.
- A renamed property's computed documentation ID has the F# name, as the
  compiler writes it.

A property's accessors keep its F# name (`get_Prop`), and the F# signature has a
literal's. An event keeps its F# name when it is renamed, so it needed nothing.

## The findings of round 2

1. **A wrong type from a reference assembly.** Fixed as you wrote it: an F# property
   whose type isn't what its getter returns and its setter takes is marked as unread.
   (A getter of `unit` returns nothing, which counts as agreeing.) `signature_agrees`
   itself was too strict, since it also compares index parameters, and
   `FSharpOption.IsNone` has a static getter that takes the instance.
   My exception is out too. Where two properties compile to one, both are unread.
   If both can be read, the metadata doesn't say which property lost the second
   getter. So every property of that type with a getter is unread, static and
   instance apart, or with a setter if it is a setter that's left over. None of the
   191 DLLs has such a type.
   The tests now grade the reference assembly that the build makes, beside the
   library itself. It has your `Hidden`/`Reads` pair.
2. **`projector_fsharp_properties`.** `756c257` had that change already; the round
   may have run on the commit before it. The group passes on this commit.
3. **The sweep.** `fcs-dump` has a new request, `metadata-members`, which lists every
   property, field and event of the metadata tables with .NET's own reader. F# gives
   a property's accessor, and the tables say which property has that accessor, so the
   sweep needs nothing from our reader to find a rename. The fixture test pins all of
   them: 26 that agree and 14 unread, `SharedLiterals`, `Merged` and `Taken.Q` among
   them.

## What it doesn't claim

- **One answer is still lost.** `[<CompiledName("X")>] static member val P = … with
  get, set` compiles to two properties, one to read and one to set. borzoi used to
  answer `P` with the second, which has the right name and type. It now sees two
  and gives none. A rule for it takes more than one line, so I left it.
- An inherited static (`Derived.Prop`) gets no answer, renamed or not, as before.
- Two literals of one compiled name get no answer.
- One thing a reference assembly can hide: if the property that was left out has the
  *same* type as the one that remains, its `[<Obsolete>]` is still on the compiled
  property, and nothing shows that it isn't the other's.

## How I know

`renamed_members_diff` builds a library with the real compiler.

- Every public property and literal has F#'s type under F#'s name, and the names
  that the reader says it couldn't read are listed exactly.
- 96 uses, by F# and compiled names, some where an older or an inherited member has
  the same names. borzoi answers 45 as F# does, with the same type, gives no answer
  for the 20 listed in the test, and none of the rest are F# names.

**This is rare in practice.** Of the 99 F# libraries that F# reads alone, one has a
renamed property or literal (`String.empty` in ExtCore), and it agrees.

Undoing each part fails the tests: the type check, `unit`, the pair, the property
beside a leftover getter, the leftover getter's own name, the `SpecialName` flag,
and the literal's name.

## A manifest that moved

One line of `doc_id_fsharp/DocIdsFs.txt`, `SharedName.First`, from a miss to a
hit: the documentation that the compiler wrote for `First` now finds the property
that `get_First` backs.

## Checks

- `cargo fmt --check`, and `projector_fsharp_properties`: pass on this commit. So do
  the new tests, the sweep over packages and the undo checks, on the same code but
  for one simplification at the end.
- **Not finished:** Clippy, strict rustdoc, and the whole `borzoi-assembly` and
  `borzoi-sema` suites. They are running now, and I'll update this report.
- **Left to CI:** the tests of `borzoi`, `borzoi-corpus-diff` and
  `borzoi-oracle-harness`, the `sema` and `lsp` sweeps, and the gate's steps after
  the first, which I'm running too.

## Not checked

- No subagent has reviewed this version. One reviewed the first.
- Libraries built by VB, or edited by hand.
- `cst`, `msbuild`, `nuget` and `print` tests: nothing they use changed.

## For whoever merges

This branch, #108's and #2171's each add the same `library-members` request to
`tools/fcs-dump/Program.fs` and its reader in `common/mod.rs`, word for word. #2171
conflicts with this one in `fsharp_pickle_merge.rs`, in one place. I'll rebase it
once this lands.
