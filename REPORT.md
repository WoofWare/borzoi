# #2197, restarted: no answer for a renamed property or literal

Branch `claude/renamed-members-get-no-answer-2197`, one commit on `b631b49`: `b655f20873aaa3ac556f08746932ba5776c28f21`.

This restarts `claude/renamed-members-2197` (parked as `claude/parked-renamed-members-2197`),
which took five Codex rounds. This one has had two, and a third whose answer was malformed.

**The rule is narrower than the one that round 2 read**, so please have the next round look at
`refuse_renamed_properties` afresh.

## What it claims

- **A property or literal that `[<CompiledName>]` renames gets no answer,** under its F# name
  or its compiled one, and nothing older or inherited is given instead. A property that shares
  a name with one in its type gets none either.
- Where a path names one (`T.Prop`), `T` gets no answer either, since F# may find both in an
  older `T`.

**The gap it leaves,** also in the commit message and in #2510: in a reference assembly, a
property that a signature file hides, or lists without its `[<CompiledName>]`, can still lend
its type or `[<Obsolete>]` to a visible one of its compiled name. `main` has it too.

## The findings of round 2

1. **The older declarations are in a library of their own now**, for properties and literals, and
   the test checks that they are all there. It brought up no wrong answer.

   | cells where a wrong answer would show | before | with that change | now |
   |---|---|---|---|
   | properties | 1,358 of 23,835 | 5,174 of 23,835 | 5,157 of 26,810 |
   | literals | 426 of 990 | 426 of 990 | 426 of 990 |

   Those are the cells where F# goes to the older declaration or to another member than the
   renamed one. In the others F# has the renamed member itself, or nothing. The last column has
   the new accessors of point 2.
2. **`static member val … with private get, set` was a real fault**: 36 wrong cells in the
   reference assembly once the grid had the shape. F# compiles the two accessors to two properties,
   and only the getter's has the attribute, so there was nothing in the metadata to see. The grid
   has private getters, private setters and `member val` with each now.
3. **Local targets** are compared by their exact range.
4. **The grader** is `use_grade.rs`, as for the other grids, and an unresolved answer fails.

## The rule now

The F# signature lists every renamed property, with its two names and the type that declares it.
The reader finds that type and refuses both names on it. Where the signature doesn't say, an
accessor with another name than its property (`get_Prop` on `Alias`) does.

Round 2 read a wider one: a compiled name was refused in the whole library. I had believed that it
was refused on the declaring type, but that lookup never succeeded, and the wide rule hid it. A
member names its type by a path from the root, even in its own library. With that read properly,
the wide rule and a check for libraries made of several had no test that needed them, and are
gone. What is left of it: if the type can't be found, the names are refused everywhere.

**So a cost is gone.** A property that nothing renames no longer loses its answer because another
type's property compiles to its name. The grid has that case, and requires the answer.

## The findings of round 1, still so

- **Qualifiers:** every part of every path is compared with F#.
- **Answers lost for nothing:** an attribute that repeats a property's own name doesn't count,
  and neither does an extension property.
- **Speed:** the set of renamed names is built once. A test pins the types that a lookup reads.

It is `recommended-product.patch` with three changes: any type that renames the name is enough
(`AssemblyEnv::may_have_renamed`), since a generic base type can't be followed; only renamed
members cost a path its type (`SkippedMember::is_renamed`), since `JavaMarshal.Initialize` has
an overload that we can't decode; and the rule above.

## How I know

`renamed_members_diff` is a closed grid over the DLL and its reference assembly:

- **Properties:** two members of a type, over their accessors, access, order, types, static or
  instance, seven kinds of type, and how they share names. Types that inherit them. Uses by path,
  on an instance, and after `open type`. An older library has every name, and so has a base type.
- **Literals:** in modules, with a literal or an ordinary value beside them, by path, after
  an `open`, and in a pattern.
- A renamed member must have no answer. Anything else has none, or F#'s: the member, its type,
  whether it is obsolete, and the type in front of it. Some uses must be answered, and the
  kinds where borzoi never does are pinned, and are the same on `main`.

| | uses | wrong here, DLL and reference | wrong on `main` |
|---|---|---|---|
| properties | 26,810 | 0 and 0 | 5,089 and 5,231 |
| literals | 990 | 0 and 0 | 134 and 134 |

F# rejects 1,773 of the property cells, each declared in advance and compared both ways.

**Undone one at a time, each part of the rule fails the grid:** either name of the two, finding
the type, leaving out extension properties and names that don't change, the accessors, the
path's rule, and the prefix rule for `open type`. The accessors' rule matters only where the
signature doesn't say, and has a unit test for that.

**The subagent's 40 libraries**, replayed on this version: 164 wrong answers of `main` are gone,
and none is new. Against the version that round 2 read, 28 right answers are back, and two uses
lost one: `Red` after `open type U`, where the union has a case `Red` and a property that compiles
to `Red`.

## What it costs

**Nothing in the packages I have.** I dumped every member that `main`'s reader and this one give
for 191 DLLs, 99 of them F# libraries: none is lost. Two renamed literals, ExtCore's `empty` and
Suave's `setCookie`, are now recorded as skipped under their F# names too.

Costs that no package shows:

- `static member val P` with a `[<CompiledName>]` had a right answer on `main`.
- `T2.Prop`, where an older *module* `T2` has `Prop` and a newer type `T2` renames its own.
- The union case above.

What moved in the tests: four lines of `DocIdsFs.txt` go from `hit` to `miss`, all renamed
properties (`A` and `B` of `Renamed` and `RenamedAlike`). `the_env_projects_every_member_fcs_bound`
expects a renamed property to be missing, and recorded under both names.

## Older problems that the subagent found, each worth an issue

- `x.get_Q()`, where the type has a property `Q` and its base type a method `get_Q`: F# takes the
  property's accessor, and borzoi the method. So does a renamed property's `get_Prop()`.
- `[<assembly: AutoOpen("Imp.V")>]` that names a module: for a literal `id` in it, F# takes that,
  and borzoi FSharp.Core's.
- After `module Q` and then an `open type` of a type with a static `Q`, `Q.z` is the module's to
  F# and the property's to borzoi.

## Checks

On this change on `780c355`. The commit since (#2537) only touches how MSBuild projects are read,
and the rebase had no conflict:

- `cargo fmt --check`, Clippy (workspace, and `assembly` and `sema` without features) and
  strict rustdoc: clean.
- `borzoi-assembly`: all pass (596 library, 501 others, 7 doctests).
- The grid, `borzoi-sema`'s 378 library tests, and its 276 others with "member" in their
  names: pass.
- The dump of 191 DLLs: as described above.
- **Running now on this commit:** the rest of the `borzoi-sema` suite and the project gate's first
  step. I'll update this report.
- **Left to CI:** the tests of `borzoi`, `borzoi-corpus-diff` and `borzoi-oracle-harness`, the
  `sema` and `lsp` sweeps, and the gate's other steps.

**Not checked:** compilers older than this SDK's, `--standalone`, and libraries built by VB. Nobody
but me has read the new rule.
