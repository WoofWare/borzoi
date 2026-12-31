# #2171: functions that share a compiled name

Branch `claude/shared-compiled-names-2171`, one commit on `ee4d067`: `66a282daac4d6d1d005286d50c39aa1c9aaaac53`.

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

## The findings

1. **The hand-written attribute** and 2. **the hidden helper** and 3. **the second
   overload**: each program is in the fixture. The first gets no answer, and the other two
   get `main`'s, which is F#'s.
4. **The unread probes** check the last identifier now, with its backticks, as every
   dotted use does. Letting extension members through, which swaps the methods in the
   first program, fails them.
5. **`boundaries.tsv`** has the row.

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
`System.Tuple<int>`, a literal `null`, and paths that keep the number of type parameters. Part 1
of #108 has the last two as well.

## Checks

**These are of `4fd6592`, the same change on an older `main`.** I've since rebased it, without
conflicts, and all its checks are running again. Please wait for them before a review.

- `cargo fmt --check`, Clippy (workspace, and `assembly` and `sema` without features) and
  strict rustdoc: clean.
- `borzoi-assembly`: all pass (596 library, 500 others, 7 doctests).
- The new tests, the sweep over packages and the dump of 191 DLLs: pass. (An earlier push of
  this report said that the dump had this rule. It hadn't, and I've repeated it: the same 39
  methods.)
- `borzoi-sema`: the whole suite passed on the version before the subagent's finding. I'll run it
  on this one, with the project gate's first step, once part 1's has finished, and update this
  report.
- **Left to CI:** the tests of `borzoi`, `borzoi-corpus-diff` and `borzoi-oracle-harness`, the
  `sema` and `lsp` sweeps, and the gate's other steps.

## For whoever merges

Part 1 of #108 has a test that expects these functions to have no F# names, five rows of
`the_reader_counts_what_each_pattern_takes`. Whichever lands second must update them, and I'll do
it. The restarted #2197 touches the same file, `fsharp_pickle_merge.rs`.
