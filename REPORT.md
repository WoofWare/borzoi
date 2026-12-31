# #108: how many parameters a library's active pattern takes

Branch `claude/library-active-patterns-108`, one commit on `39acbb9`: `9c20ac5b01b6a1502c9453e44deb67c1ab3fde7b`.

## What had already landed

A library's pattern already had its cases and totality, and split its arguments
where a file opens its module or namespace. The count came from the parameters
that the definition writes, which is the bug.

## What it claims

- **The count goes by the type.** `let (|Above|_|) (p: int) = above p` writes one
  argument and takes two. In `Above limit x`, borzoi declared a new `limit`;
  F# reads the outer value.
- **Patterns that a library opens itself split too** (`[<assembly:
  AutoOpen("Library.Patterns")>]`, FSharp.Core's `KeyValue`). borzoi read all of
  their arguments as new names, even for a total pattern. They are now in the
  implicit scope beside `Some` and `Ok`.
- **Where an `open` may hide a pattern, or two self-opened patterns share a
  name, the names under it get no answer.** The first used to be wrong.

The count is `MethodLike::arguments_taken`: the argument groups in the F#
signature, plus one for each function type that the compiled method returns. The
compiled type has every abbreviation expanded, other libraries' included.

## What it doesn't claim

- A project's own patterns still go by what they write (#2156). It didn't come
  for free.
- A dotted head (`Patterns.Above limit x`) still gets no answer.
- **Known wrong, pinned in the test (4 names):** a module-level `let (Case a r) =
  …` whose head borzoi can't settle still reads `a` as a new value of the module.
  That is the old gap that `Resolver::prepare_binding` describes: borzoi has no
  way to decline a value that a module exports. Worth an issue.
- A self-opened pattern named like a case of FSharp.Core's (`(|Some|_|)`)
  declines.

## How I know

`library_active_patterns_diff` builds a library with the real compiler and checks
a project of uses with FCS. It crosses:

- 0 to 3 written arguments, 0 to 2 more from the type, by a lambda and by a call;
- three result types, abbreviations, tuples, `unit`, generics, structs, `bool`,
  `inline`, `CompiledName`, total patterns and a signature file;
- eight ways to reach the pattern, in a `match` and in a module-level `let`.

6,372 names compared: none wrong but the four pinned.

The count alone, compared with F#'s for every public value of every module:

- the generated library and FSharp.Core: all agree;
- 99 F# libraries from 81 NuGet packages and their dependencies: 22,382 counts
  agree, none wrong. F# couldn't read 15 more without references I didn't have.
  That run was before the last changes to the scope code, and the count hasn't
  changed since.

Undoing each part fails the tests: the count (886 names), the self-opened
patterns (540), the hidden ones (268), and the check for a shared name.

My first grid passed with the count undone. F# takes a lambda's arguments as
written ones, so most rows never needed the type. The rows with a call do.

## What the subagent found

It reviewed the first version, which declined by name wherever any library had a
pattern of that name.

- That lost right answers, even to patterns internal to FSharp.Core. Replaced by
  the implicit scope.
- A module-level `let` was wrong for a self-opened pattern. Fixed, but for the
  pinned case above.
- Two patterns that share a `CompiledName` keep no F# name, so they aren't found.
  That is #2171, fixed on its own branch.
- A comment said that F# doesn't treat `FSharpFunc<_, _>` as a function. It does.
  Corrected, with a row.

## A fixture I changed

`unread_reference.rs` builds its library by hand, and described F# functions as
C# methods. They have no count then, and 12 cells of its manifest moved. It now
says what a real F# module says, and the manifest is unchanged.

## Checks

- `cargo fmt --check` on this commit: clean.
- Clippy (workspace, and `assembly` and `sema` without features) and strict
  rustdoc: clean, but run before the last edits, which were all in `sema`'s test
  files. Being rerun.
- `borzoi-assembly`: 595 library, 500 other and 7 doctests pass.
- `borzoi-sema`: 374 library tests pass. Of the others, 1,931 passed and one
  failed: a test in `resolve_fsharp_core.rs` that expected no answer for `KeyValue`
  with no `open`, which this change answers. I rewrote it, and its group passes
  (26). The first run of this suite was killed for lack of memory, because I ran
  too much at once; these figures are from a run alone.
- `borzoi`: 1,262 and 823 pass. `borzoi-corpus-diff` (105 and 47) and
  `borzoi-oracle-harness` pass.
- The `sema` and `lsp` sweeps pass on this commit, and no manifest moved.
- **The whole-project gate's first step (`resolution`) failed on this commit.**
  There are no divergences, but two manifest lines moved, both a `KeyValue` with
  no `open` (`DotUserInfo.fs:85` in WoofWare.Incremental and
  `TypeConcretisation.fs:901` in WoofWare.PawPrint). borzoi declined them
  without a reason. It now finds the pattern and declines with the reason that
  it gives after an `open` (`assembly_case_untargeted`). No answer changed. I'm
  regenerating the manifest now, and I'll push it and update this report.
- **Left to CI:** the gate's other steps. I stopped the run after the first.

## Not checked

- The final version wasn't reviewed by a second subagent.
- `cst`, `msbuild`, `nuget` and `print` tests: nothing they use changed.

## For whoever merges

This branch, `claude/shared-compiled-names-2171` and
`claude/renamed-members-2197` each add the same `library-members` request to
`tools/fcs-dump/Program.fs` and its reader in `common/mod.rs`, word for word, so
that each stands alone.
