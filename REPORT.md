# #2197: a property or literal renamed by `[<CompiledName>]`

Branch `claude/renamed-members-2197`, one commit on `272198a`: `fa43378b5b45c9355741d89eee49a76f097b9e05`.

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

## The findings of round 3

1. **`DocIdsFs.txt`** is as on `main` again, so this branch moves no manifest. The whole
   `borzoi-assembly` suite passes on this commit.
2. **Reference assemblies.** Every property whose F# name isn't its compiled name is
   unread in one. fsc puts `[<ReferenceAssembly>]` on the *module*, not on the assembly,
   although its own comment says the assembly (`ilwrite.fs`). Our reader didn't keep the
   module's attributes, so it now keeps which ones they are.
   **The comparison of types has to stay, and in reference assemblies.** The new rule
   doesn't cover a property that isn't renamed. In the fixture, a private `Hidden: int` is
   renamed to `Open`, and `Open: float` is public. In the reference assembly `Open` has
   the type `int`, and only the comparison sees it. The test fails without it.

## Where two properties compile to one

Both are unread. If both can be read, the metadata doesn't say which property lost the
second getter, so every property of that type with a getter is unread (static and
instance apart), or with a setter if it is a setter that's left over. None of the 191
DLLs has such a type. The tests grade the reference assembly that the build makes,
beside the library itself.

## What it doesn't claim

- **One answer is still lost.** `[<CompiledName("X")>] static member val P = … with
  get, set` compiles to two properties, one to read and one to set. borzoi used to
  answer `P` with the second, which has the right name and type. It now sees two
  and gives none. A rule for it takes more than one line, so I left it.
- An inherited static (`Derived.Prop`) gets no answer, renamed or not, as before.
- Two literals of one compiled name get no answer.
- **A property that isn't renamed can still have a wrong `[<Obsolete>]` in a reference
  assembly,** if a private property of the same type was renamed to its name. `main` has
  that too, and nothing in such a DLL shows it.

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

## Checks

All on this commit:

- `borzoi-assembly`: all pass (596 library, 500 others, 7 doctests).
- `cargo fmt --check`, the new tests, the sweep over packages, the dump of 191 DLLs, and
  `fsharp_member_diff`: pass.
- **Not finished:** Clippy, strict rustdoc, the whole `borzoi-sema` suite and the project
  gate's first step. They are running now, and I'll update this report.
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
