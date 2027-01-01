# #2171: functions that share a compiled name

Branch `claude/shared-compiled-names-2171`, one commit on `870379e`: `ba91219e91a7430947cc988067cdada629fd07f0`.

## What it claims

- Functions of a library's module that share a `[<CompiledName>]` each have their
  own F# name, type, documentation and source position. Both programs in the issue now
  go to the library. **Active patterns are left out** (round 3).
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

## The findings of round 3

1. **Active patterns are left out:** a group with one stays as on `main`. It costs none of the 39
   methods. One thing differs from the finding: I couldn't see `main` get `Foo limit -> limit`
   right. In `match 1 with IsUnder limit -> limit | _ -> ""`, where `IsUnder` returns a function
   and the file has an older `limit`, `main`'s reader binds a new `limit` as well. So that use is
   as wrong as before. It is #2172's.
2. **The package sweep** groups by the number of parameters too. A test runs it over the generated
   library, which has a group that is told apart beside one of the same compiled name that isn't.
3. **The type writer** has no dot in front of a type without a namespace, and the library has one.

**The second look** is a test now, `a_use_means_what_it_means_to_fsharp`. It uses 31 functions in
14 ways each, and 22 more programs, over each fact that a method has to say once it has its name:
argument groups, functions that return functions, units of measure, constraints and inline ones,
references, explicit type arguments, warnings and errors, operators, and capitals. It compares the
type of every expression and new name, and where each name goes, with F#'s.

**It found one more such fact.** F# finds nothing at a use of a *generic* function that has an
error-level `[<CompilerMessage>]` or `[<Obsolete>]`, and with its name we'd answer. Groups with a
function that has one are left out too. `main` answers for such a function if its compiled name
is its own, which is worth an issue.

## The findings of round 2

1. **Cubic time.** The recorded functions take their methods before any other function looks for
   one, and the lists that the matching goes through are indexed once for the module. A test counts
   the steps with 20, 40 and 80 recorded functions beside as many missing ones: about as many as
   without the recorded names, and nine times that with the old check back.
2. **The package test** keeps `byref`, `inref` and `outref`.
3. **The lost documentation key.** Recorded functions are left out of the pairing.

**Fact by fact with `main`'s reader:** over the 191 DLLs 39 methods gain facts, and none loses one.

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
  would then lose its answer. None of the packages that F# could read has such a group.
- A method of a *type* with a hand-written `[<CompilationSourceName>]` beside its
  `[<CompiledName>]` still has the wrong name: `main` reads the first attribute, and the
  compiler's is the last. My first version fixed that. It isn't about shared names, so
  it's out. Worth an issue.
- Renamed properties and literals: #2197.

## How I know

- `shared_compiled_names_diff` builds a library with the real compiler, and compares every
  public name's type with F#'s, the documentation and the position, where each use goes, and what
  it means (above).
- **All 39 methods have F#'s type.** The sweep over 100 libraries has 29 of them. It couldn't check
  the 10 of Logary, whose dependency `Hopac.Core` was missing, and **my earlier reports didn't say
  so**. With that one added, they are right as well. 13 other libraries can't be read for a missing
  dependency, and the reader tells nothing apart in them.
- A unit test goes through every group of two functions of seven kinds (renamed, an
  extension member, not renamed, private, private with its method missing, an active pattern, and
  obsolete as an error), with every name that a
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

On this commit:

- `cargo fmt --check`, Clippy (workspace, and `assembly` and `sema` without features) and
  strict rustdoc: clean.
- `borzoi-assembly`'s 597 library tests, the new tests and the sweep over packages: pass.

On the same change before the last rebase, which had no conflict, and before one line of
`fcs-dump` that only this sweep uses:

- `borzoi-assembly`: all pass (597 library, 503 others, 7 doctests).
- `borzoi-sema`: all pass (377 library, 1,951 others, 4 doctests).
- The project gate's first step (`resolution`): passes, and its manifest doesn't move.

**Left to CI:** the tests of `borzoi`, `borzoi-corpus-diff` and `borzoi-oracle-harness`, the
`sema` and `lsp` sweeps, and the gate's other steps.

## For whoever merges

The restarted #2197 touches the same file, `fsharp_pickle_merge.rs`. Whichever lands second, I'll
rebase it. The smaller #108 doesn't conflict.
