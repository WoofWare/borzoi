# #2197, restarted: no answer for a renamed property or literal

Branch `claude/renamed-members-get-no-answer-2197`, one commit on `ee4d067`: `d6318434fa5aa07934a0303b5f7dd2e17dee06dc`.

This restarts `claude/renamed-members-2197` (parked as `claude/parked-renamed-members-2197`),
which took five Codex rounds. This one has had one, and a
second whose answer was malformed.

## What it claims

- **A property or literal that `[<CompiledName>]` renames gets no answer,** under its F# name
  or its compiled one, and nothing older or inherited is given instead. A property that shares
  its compiled name with one gets none either.
- Where a path names one (`T.Prop`), `T` gets no answer either, since F# may find both in an
  older `T`.

**The gap it leaves,** also in the commit message: in a reference assembly, a property that a
signature file hides, **or lists without its `[<CompiledName>]`**, can still lend its type or
`[<Obsolete>]` to a visible one of its compiled name. The second half is new, and `main` has it
too. Both halves are in #2510.

## The findings of the second round

1. **A lost answer.** A property that compiles to `get_W` made `open type` drop an unrelated
   static `W`. `get_` now comes off a skipped name only if it may be a real accessor's, as on
   `main`. The grid has the case, and 20 uses fail without the fix.
2. **Which cells F# accepts.** Each cell says so now, and the test compares that with F#'s own
   errors, both ways. A property that can be written is assigned to (3,284 cells), and one that
   can only be written is never read.
   - **F# rejects 918 of 23,835 cells, all declared:** 153 each of reads on an instance of a
     type with a unit of measure, a record, a struct and a union, which have no base type, and
     of static reads of `T<int>` and `T<1>`, where F# doesn't go on to an older type. They check
     that a renamed name gets no answer there either.
   - Before that, more cells were invalid than the setters: `R` in those same types, and any
     assignment after an `open type` of an heir, which doesn't open inherited statics.

## The findings of round 1

- **Qualifiers:** every part of every path is compared with F#. No wrong one turned up.
- **Answers lost for nothing:** an attribute that repeats a property's own name doesn't count,
  and neither does an extension property.
- **Speed:** the set of renamed names is built once. A test pins the types that a lookup reads.

## How

It is `recommended-product.patch`, which I read against the code, with these changes. (Rebasing
it over #2475 took one conflict, where both add a reason to give a path no answer. Both stay.)

- **A hole closed.** The patch took a type for one that has no skipped member where its base
  types can't be followed, which is so for any generic base. `Heir.Shared`, where `Heir`
  inherits `T<int>`, went to the new `Heir`, and F# goes to the older one. Now any type at
  all that renames the name is enough (`AssemblyEnv::may_have_renamed`).
- **Only renamed members cost a path its type.** The patch did that for every skipped member,
  so `JavaMarshal` in `JavaMarshal.Initialize` lost its answer, since .NET has an overload that
  we can't decode. `SkippedMember::is_renamed` tells them apart.
- The record of a skipped property has moved to `SkippedMember`, and comments say what a skip
  can be now.

## What the subagent found

A fresh subagent built about 40 libraries against it, and ran each on `main` too.

- **No regression:** nothing that this version answers is wrong where `main` was right or silent.
- **One wrong answer that `main` has too:** the second half of the gap above.
- **Lost answers of members that nothing renames:** `JavaMarshal` above, now fixed.
- **Two gaps in the test, closed:** types in modules, and a compiled name written as an
  expression (`"" + "S"`).

I replayed its libraries on the final code, before the last rebase: 164 wrong answers of `main` are gone, and none is new.
The answers that go are all of a renamed name, of one that shares its compiled name, or of the
type in front of one.

It found three older problems. Each is worth an issue:

- `x.get_Q()`, where the type has a property `Q` and its base type a method `get_Q`: F# takes the
  property's accessor, and borzoi the method. So does a renamed property's `get_Prop()`.
- `[<assembly: AutoOpen("Imp.V")>]` that names a module: for a literal `id` in it, F# takes that,
  and borzoi FSharp.Core's.
- After `module Q` and then an `open type` of a type with a static `Q`, `Q.z` is the module's to
  F# and the property's to borzoi.

## How I know

`renamed_members_diff` is the closed grid that the verdict describes, over the DLL and its
reference assembly:

- **Properties:** two members of a type, over the accessors of each, access, order, equal or
  different types, static or instance, seven kinds of type, and how they share names: only one
  is renamed, both to one name, one to the other's own name, swapped, and one called
  `get_Z`. Types that inherit them, from an ordinary and from a generic type. Uses by path,
  on an instance, and after `open type`. An older type has every name, and so has a base type.
- **Literals:** in modules, with a literal or an ordinary value beside them, by path, after
  an `open`, and in a pattern.
- A renamed member must have no answer. Anything else has none, or F#'s: the member, its type
  and whether it is obsolete, and the type in front of it.
- `Q`, which nothing renames, and `R`, which only the older type has, must be answered.
  The kinds of use where borzoi never answers for them are pinned, and are the same on `main`.

| | uses | wrong here, DLL and reference | wrong on `main` |
|---|---|---|---|
| properties | 23,835 | 0 and 0 | 5,113 and 5,261 |
| literals | 990 | 0 and 0 | 134 and 134 |

`main` is on the same grid. The kinds of use where borzoi never answers for `Q` or `R` are the
same on both.

Undoing each of the fifteen parts fails a test. That includes the detection as a whole, each of
its conditions, the signature's names, the F# name of a literal, the path, base types known and
unknown, and `open type`.

## What it costs

**Nothing in the packages I have.** I dumped every member that `main`'s reader and this one give
for 191 DLLs, 99 of them F# libraries: none is lost. Two renamed literals, ExtCore's `empty` and
Suave's `setCookie`, are now recorded as skipped under their F# names too.

What moved in the tests is the two that the verdict named:

- `DocIdsFs.txt`: four lines go from `hit` to `miss`. All four are renamed properties, `A` and
  `B` of `Renamed` and `RenamedAlike`.
- `the_env_projects_every_member_fcs_bound` expects a renamed property to be missing, and
  recorded under both names.

Costs that no package shows:

- A property that isn't renamed gets no answer if another one of the same library, even a
  private one or an event, has its name as a compiled name. An event can't in fact share one.
- `static member val P` with a `[<CompiledName>]` had a right answer on `main`.
- `T2.Prop`, where an older *module* `T2` has `Prop` and a newer type `T2` renames its own.

## Checks

All on this commit:

- `cargo fmt --check`, Clippy (workspace, and `assembly` and `sema` without features) and
  strict rustdoc: clean.
- `borzoi-assembly`: all pass (596 library, 501 others, 7 doctests).
- The grid, `borzoi-sema`'s 378 library tests, and its 276 others with "member" in their
  names: pass.
- The dump of 191 DLLs: as described above.
- **Not finished:** the rest of the `borzoi-sema` suite and the project gate's first step. They
  need the machine to themselves, so I run them after part 1 of #108, and will update this
  report.
- **Left to CI:** the tests of `borzoi`, `borzoi-corpus-diff` and `borzoi-oracle-harness`, the
  `sema` and `lsp` sweeps, and the gate's other steps.

The earlier undo checks and `main`'s counts are from before the last rebases.

## For whoever merges

It conflicts with part 1 of #108 in lists that both add a line to, and where both build test data.
Whichever lands second, I'll rebase it.

## Not checked

- The subagent reviewed the version before its own findings were fixed, and nobody has since.
- Compilers older than this SDK's, `--standalone`, and libraries built by VB.
