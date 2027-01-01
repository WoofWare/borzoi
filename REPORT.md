# #2171: functions that share a compiled name

Branch `claude/shared-compiled-names-2171`, one commit on `8be0529`: `b54f03e690f1b78cdd22657cb803e28aeefeb1f1`.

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

**One change since you wrote it: only the public functions of a group get their names.** The
others stay without one, as on `main`. A reference assembly can lack the method of a private
function, and then a hidden method with a hand-written attribute can be the only one that
records its name. F# always writes the method of a public one.

**Can a hand-written attribute still swap two functions?** No, if fsc compiled the
library. It writes its own attribute on each method that `[<CompiledName>]` renames, as
the last one (`GenMethodForBinding`). So in a group where every function is renamed,
each one's own method records its name. A forged copy makes two, and then the group is
left alone. An unrenamed method could carry a forged one, so a group with an unrenamed
function is left alone as well. F# in fact rejects a function whose compiled name is
another function's own (FS0037), so only an extension member can be unrenamed there.

## The findings of round 2

1. **Cubic time.** The recorded functions now take their methods before any other function looks
   for one, so nothing checks a list of them, and the lists that the matching goes through are
   indexed once for the module. A test counts the steps with 20, 40 and 80 recorded functions beside
   as many missing ones, against the same module without the recorded names: about the same. With
   the old check back, 20 of each take 9,260 steps instead of about 1,050. A missing function still
   goes through the pool twice, as on `main`.
2. **The package test** keeps `byref`, `inref` and `outref`, and a module of the generated library
   has functions that only those tell apart. It fails without the flag. An `outref<'T>` and an
   `[<Out>] x: byref<'T>` have one compiled signature, so the test writes them alike.
3. **The lost documentation key.** Recorded functions are left out of the pairing. The library has
   two public and two internal functions in one group, and the unit test compares every fact that a
   method has without the recorded names. Both fail without the fix.

**Fact by fact with `main`'s reader:** in the generated library 37 methods gain facts and none
loses one, and over the 191 DLLs 39 gain and none loses, as before.

The findings of round 1 (the hand-written attribute, the hidden helper, the second overload, the
unread probes and the row in `boundaries.tsv`) stay fixed, each with its program in the fixture.

## What the subagent found

A fresh subagent built about 30 libraries against the rule, and compared about 1,000 uses with
the rule on and off.

- **One wrong answer, fixed:** the private function above. It needs `--realsig+`, a reference
  assembly, `InternalsVisibleTo`, and a hidden extension member with a hand-written attribute.
  No use went to the wrong place, since nobody outside can name that function.
- **No use that `main` answers rightly changed.** Two hidden methods lose a number of
  arguments that `main` had given them by mistake.
- **Two gaps in the tests, closed:** the constraints, `CompilerMessage` and
  `RequiresExplicitTypeArguments` of these functions, and their documentation beside a hidden
  one.
- Three of the rule's conditions (the shapes agree, no function of an unknown shape, no two of
  one name) can be weakened together without a test failing. It found no library that needs
  them. I kept them, since they only ever decline.

It also found two older wrong answers. Both need a hand-written `[<CompilationSourceName>]`
on an extension member, so I'd not file them unless you want them on record:

- Alone in its group, the private function above gets the hidden method on `main` too.
- A forged name on an extension member with another number of arguments switches the group
  off, and a bare name goes to an older function, as on `main`.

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
- A unit test goes through every group of two functions of five kinds (renamed, an extension
  member, not renamed, private, and private with its method missing), with every name that a
  method could record, a hidden method or none, and the methods in different orders. Each
  public function that gets a name has its own method, no other method gets one, and any
  other group is as it is without the recorded names.

Undoing each part fails a test: the rule itself, the exclusion of extension members and
unrenamed functions, the last attribute, a name recorded twice, the private functions, keeping
the others off a known method, the documentation, and each function's own rules. Looking at
groups that `main` answers fails one too.

No manifest moves. The line of `DocIdsFs.txt` that moved in the first version is back.

The test's tools have your fixes from round 4 of #2197: struct and long tuples,
`System.Tuple<int>`, a literal `null`, and paths that keep the number of type parameters.

## Checks

On this change on `780c355`. The rebase since had no conflict:

- `cargo fmt --check`, Clippy (workspace, and `assembly` and `sema` without features) and
  strict rustdoc: clean.
- `borzoi-assembly`: all pass (597 library, 501 others, 7 doctests).
- `borzoi-sema`: all pass (377 library, 1,946 others, 4 doctests).
- The sweep over packages, and the dump of 191 DLLs: as above.
- The project gate's first step (`resolution`): passes, and its manifest doesn't move.

On the pushed commit itself: formatting, the new tests, and the reader's 85 tests of the merge.

**Left to CI:** the tests of `borzoi`, `borzoi-corpus-diff` and `borzoi-oracle-harness`, the
`sema` and `lsp` sweeps, and the gate's other steps.

## For whoever merges

The restarted #2197 touches the same file, `fsharp_pickle_merge.rs`. Whichever lands second, I'll
rebase it. The smaller #108 doesn't conflict.
