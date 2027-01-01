# #2171: functions that share a compiled name

**On hold until 6 January. Where it stands:** `752b3d54106ff0f56856badd24ed109940eeb61a` is the version of round 6 (`3a5ab63e0`) with one line changed in a
unit test, for its finding 2 (the reversal works on a copy). **I haven't compiled or run that line.** Still to do: put this
on top of #2197 and `type-args`, and take the exception for rejected type arguments out of the comparison, except
for constraints (finding 1). The rest of this report is of `3a5ab63e0`.

Branch `claude/shared-compiled-names-2171`, one commit on `3605cf154`: `3a5ab63e0bfc4a076d7bd58328305f262b5cc1c2`.
The reader is as rounds 4 and 5 read it. Since round 5, one test file and the commit message have changed.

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

## The findings of round 5

**Finding 1 is case A: `main` names an ordinary function in both uses.** I added four ordinary functions
to the library, two with a compiled name that nothing shares and two with none. All four have an answer in
`needStruct<string> "x"` and in `makePair<int> (1, 'c')`, and F# records nothing there. It is the same with this
change's rule switched off, and then the functions of this issue have none. So it isn't fixed here,
and the commit message has a sentence on it.

The two uses are in the comparison now, under a rule: if F# rejects type arguments that are written
at a name, and records nothing at it, borzoi may name the function of that very name.

Text for an issue:

> **sema: a library's function has an answer where F# rejects the type arguments written after it**
>
> With a library that has
>
> ```fsharp
> module Lib
> let needStruct (a: 'a when 'a: struct) = 1
> let makePair (a: 'a * 'b) = [ a ]
> ```
>
> borzoi gives the library's function at the name in each of these:
>
> ```fsharp
> let a () = Lib.needStruct<string> "x"    // `string` isn't a struct
> let b () = Lib.makePair<int> (1, 'c')    // one type argument, and it takes two
> ```
>
> F# reports an error in each, and records no use at the name. Without the type arguments
> (`needStruct "x"`) it does record one, although that is an error too.
>
> The answer is the function that the code means, so this matters little. But it is an answer where F# has none.
> #2171 gives more functions their F# name, and so this as well.
>
> **Done when** a name with type arguments written after it has no answer if their number is wrong, or if one
> breaks a constraint that we read, and a test holds both to F#.

2. **The operators' uses are compared,** each with a range of its own. All five are right.

## The findings of round 4

Your suggestion is right, and I've built it with one change: **an attribute and not a body**.
Each function and member of the library has its F# name in a `[<Description>]`. The compiler writes
that on the function's own method, as it does the body, and the reader never looks at it. So it
proves the pairing just as well. It needs no code that reads method bodies, and it works
for `inline` functions, whose body the compiler replaces.

1. and 2. **The pairing isn't judged by types any more.** The library has both of Codex's cases: functions without
   a parameter (`askUnit ()`, `askType<'a>`, and `askText ()`), and `walkMetres` beside one whose
   method has the same types. All are paired rightly.
3. **The type writer is gone.**

**`fcs-dump` is as on `main` again.** The package sweep is gone too, and not only its verdicts: a test that
counts and never fails is not a test. What it would count is in this report, from dumps of 191 DLLs.

**Is anything weaker?** One thing. Nothing in the repository now holds a *real* package's pairing
to F#'s. The earlier sweep did that once, and all 39 methods had F#'s own type. Its two faults could
hide a group or call a right pair wrong, but neither could make a swapped pair of different types agree.

**What the new test shows that the old one hid:** every public function that the reader can't place is
on one list by its F# name. That adds `mixTwo`, which shares its compiled name with an active pattern, so a bare
use of it goes to an older `mixTwo`, as on `main`.

**Less code:** the change is about 380 lines shorter, although the library is longer by its descriptions.
`borzoi-assembly`'s test support has a helper of about 30 lines that reads the descriptions, and
`borzoi-sema`'s tests turn that feature on, as those of two other crates do.

## The findings of round 3

1. **Active patterns are left out:** a group with one stays as on `main`. It costs none of the 39
   methods. One thing differs from the finding: I couldn't see `main` get `Foo limit -> limit`
   right. In `match 1 with IsUnder limit -> limit | _ -> ""`, where `IsUnder` returns a function
   and the file has an older `limit`, `main`'s reader binds a new `limit` as well. So that use is
   as wrong as before. It is #2172's.
2. and 3. were about the package sweep and the type writer, which are gone.

**The second look** is a test now, `a_use_means_what_it_means_to_fsharp`. It uses 34 functions in
14 ways each, and 26 more programs, over each fact that a method has to say once it has its name:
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
2. was about the package test, which is gone.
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

- `shared_compiled_names_diff` builds a library with the real compiler, and checks that every method has
  the name of its own function (above), its documentation and position, where each use goes, and what
  it means to F#.
- **In the packages, all 39 methods had F#'s type** in the earlier sweep, which isn't in this version. It
  read 100 libraries, and Logary's 10 methods with its missing dependency added. 13 other libraries
  can't be read for a missing one, and the reader tells nothing apart in them.
- A unit test goes through every group of two functions of seven kinds (renamed, an
  extension member, not renamed, private, private with its method missing, an active pattern, and
  obsolete as an error), with every name that a
  method could record, a hidden method or none, and the methods in different orders. Each
  public function that gets a name has its own method, no other method gets one, and any
  other group is as it is without the recorded names.

**Against the new tests** I undid five things in the reader: the rule, the last attribute, each
function's own facts, the exclusion of extension members, and the pairing itself, by swapping
the methods of each group. Each fails at least two of the four tests, and the swap fails all four.

Earlier, undoing each part failed a test: the rule itself, the exclusion of extension members and
unrenamed functions, the last attribute, a name recorded twice, the private functions, keeping
the others off a known method, the documentation, and each function's own rules. Looking at
groups that `main` answers fails one too.

**One manifest moves, which my earlier version had missed.** `own_module_contest_grid` came to `main` just
before my last rebase, and would have failed CI. It gains nine lines and loses none. All nine are bare uses of `Hd` from
a module in which `Hd` and `Unrelated` are both compiled as `Shared`, which now have an answer, as
this change is for. The grid holds each answer to F#'s, and adds a line with "is wrong" if they differ. It added none.

## Checks

On this commit:

- `cargo fmt --check` and Clippy on the workspace: clean.
- The new tests, the two `own_module` grids and those of `fcs-dump`: pass.
- The project gate's first step (`resolution`): passes, and its manifest doesn't move.

On the same reader, one or two commits of `main` earlier (which change `cst`, its printer and `corpus-diff`):

- Clippy for `assembly` and `sema` without features, and strict rustdoc: clean.
- `borzoi-assembly`, `borzoi-sema` and `borzoi-oracle-harness`: all pass, but for the nine lines above.

**Left to CI:** the tests of `borzoi` and `borzoi-corpus-diff`, the `sema` and `lsp` sweeps, and the
gate's other steps.

## For whoever merges

#2197 touches the same file, `fsharp_pickle_merge.rs`, and waits for now. The smaller #108 doesn't conflict.
