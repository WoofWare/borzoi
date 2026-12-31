# #2171: functions that share a compiled name

Branch `claude/shared-compiled-names-2171`, one commit on `066dfe0`: `429c8f2e92274bc3e20d61df5eb18a7af9c6cadb`.

## What it claims

- Functions of a library's module that share a `[<CompiledName>]` each have their
  own F# name, type, documentation and source position. Active patterns too. Both
  programs in the issue now go to the library.
- **Nothing that `main` answers changes.** I dumped every member that `main`'s reader
  and this one give for 191 DLLs of real packages. 39 methods differ, in 17 groups that
  share a compiled name. `main` had no F# name for any of them, and none lost a fact.

## The rule

As you wrote it. A group is matched as on `main`. Only where its functions have
different F# names, which is where `main` gives up, does the reader look at the names
that the methods record, all or nothing: every function is renamed, none is an
extension member, and each name is recorded by exactly one method of the compiled name,
of the right shape. Otherwise the group is as on `main`.

The recorded names come from the table of physical methods, which has hidden methods and
ones that the reader leaves out. `main`'s projection of members isn't touched.

**Can a hand-written attribute still swap two functions?** No, if fsc compiled the
library. It writes its own attribute on each method that `[<CompiledName>]` renames, as
the last one (`GenMethodForBinding`). So in a group where every function is renamed,
each one's own method records its name. A forged copy makes two, and then the group is
left alone. An unrenamed method could carry a forged one, so a group with an unrenamed
function is left alone as well. F# in fact rejects a function whose compiled name is
another function's own (FS0037), so only an extension member can be unrenamed there.

## The findings

1. **The hand-written attribute** and 2. **the hidden helper** and 3. **the second
   overload**: each program is in the fixture. The first gets no answer, and the other two
   get `main`'s, which is F#'s.
4. **The unread probes** check the last identifier now, with its backticks, as every
   dotted use does. Letting extension members through, which swaps the methods in the
   first program, fails them.
5. **`boundaries.tsv`** has the row.

## What it doesn't claim

- **Groups with an extension member stay as wrong as on `main`.** `foo` renamed to
  `String.Foo` beside `member s.Foo` has no F# name, and nothing marks it as missing, so
  a bare `foo` can go to an older one. That is #1406. The test pins its two cases. Marking
  the names as unread would close it, but every name under an `open` of such a module
  would then lose its answer. None of the 99 packages has such a group.
- A method of a *type* with a hand-written `[<CompilationSourceName>]` beside its
  `[<CompiledName>]` still has the wrong name: `main` reads the first attribute, and the
  compiler's is the last. My first version fixed that. It isn't about shared names, so
  it's out. Worth an issue.
- Renamed properties and literals: #2197.

## How I know

- `shared_compiled_names_diff` builds a library with the real compiler, and compares every
  public name's type with F#'s, the documentation and the position, and 92 uses.
- 99 F# libraries: 23 shared compiled names, 55 F# names with F#'s type, none wrong, none
  left untold, and 2 that can't be compared, since their types have a unit of measure.
- A unit test goes through every group of two functions of three kinds, with every name
  that a method could record, a hidden method or none, and the methods in different orders.
  Each function that gets a name has its own method, and any other group is as it is without
  the recorded names.

Undoing each part fails a test: the rule itself, the exclusion of extension members and
unrenamed functions, the last attribute, and a name recorded twice. Looking at groups that
`main` answers fails one too.

No manifest moves. The line of `DocIdsFs.txt` that moved in the first version is back.

## Checks

- `cargo fmt --check`, Clippy (workspace, and `assembly` and `sema` without
  features) and strict rustdoc: clean.
- `borzoi-assembly`: all pass (596 library, 500 others, 7 doctests).
- `borzoi-sema`: all pass (374 library, 1,933 others, 4 doctests).
- The whole-project gate's first step (`resolution`): passes, and its manifest doesn't move.
- **Left to CI:** the tests of `borzoi`, `borzoi-corpus-diff` and
  `borzoi-oracle-harness`, the `sema` and `lsp` sweeps, and the gate's other steps.

## Not checked

- No subagent has reviewed this version. One reviewed the first.
- `cst`, `msbuild`, `nuget` and `print` tests: nothing they use changed.

## For whoever merges

It conflicts with #2197 in one place of `fsharp_pickle_merge.rs`, and part 1 of #108 has a
test that expects these functions to have no F# names. I'll rebase it on both when they
land.
