# #2197, restarted: no answer for a renamed property or literal

Branch `claude/renamed-members-get-no-answer-2197`, one commit on `870379e`: `76b27d21c1f522a0861cfdd2799fcd79106e4295`.

This restarts `claude/renamed-members-2197` (parked as `claude/parked-renamed-members-2197`),
which took five Codex rounds. This one has had three, and another whose answer was malformed.

## What it claims

- **A property or literal that `[<CompiledName>]` renames gets no answer,** under its F# name
  or its compiled one, and nothing older or inherited is given instead. A property that shares
  a name with one in its type gets none either.
- Where a path names one (`T.Prop`), `T` gets no answer either, since F# may find both in an
  older `T`.

**The gap it leaves,** also in the commit message and in #2510: in a reference assembly, a
property that a signature file hides, or lists without its `[<CompiledName>]`, can still lend
its type or `[<Obsolete>]` to a visible one of its compiled name. `main` has it too.

## The findings of round 3

1. **A wrong type in a path.** `may_have_renamed` follows interfaces as well now. Two more things
   came up:
   - **Unread parents were missed for base types too.** A name that no library *we read* renames was
     waved through before the parents were looked at. That set of names is gone.
   - **"May have when the chain is incomplete" goes too far.** I tried it, and ten right answers of
     `companion_head_diff` went. `base_chain` can't follow a base type that is generic or in a
     module, though we have read it, and types in modules that inherit from each other are
     ordinary F#. So each parent is found by its exact compiled reference
     (`il_type_definition`), and only one that we didn't read counts as "may have".

   F# looks no further than a member that the type itself has, so neither does this: overloads
   on a type with an unread base keep their answer. Nothing else in this change calls `base_chain`.
2. **The grid** says for each use whether it must be refused, and checks that by itself, for the type
   in front of the name as well. `main` gives 13,025 and 13,219 answers that must be refused (DLL and
   reference assembly), types in front included, and this gives none.

**The kinds of parent** are a dimension: a base class, a generic one, one in a module, one in a
library that we don't read, an interface of an interface, an interface of a class, and an
unread interface.

## The findings of round 2, still so

- **The older declarations have a library of their own.** Cells where a wrong answer would show:
  1,358 of 23,835 before that, 5,174 of 23,835 with it, and 7,083 of 37,307 now. For literals it
  has been 426 of 990 throughout.
- `static member val … with private get, set` is found by the signature.
- Local targets are compared by their exact range, and the grader is `use_grade.rs`.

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

It is `recommended-product.patch` with three changes: parents are followed as above; only renamed
members cost a path its type (`SkippedMember::is_renamed`), since `JavaMarshal.Initialize` has
an overload that we can't decode; and the rule above.

## How I know

`renamed_members_diff` is a closed grid over the DLL and its reference assembly:

- **Properties:** two members of a type, over their accessors, access, order, types, static or
  instance, eight kinds of type, and how they share names. Types that inherit them, in seven ways.
  Uses by path, on an instance, and after `open type`. An older library has every name, and so has
  a base type.
- **Literals:** in modules, with a literal or an ordinary value beside them, by path, after
  an `open`, and in a pattern.
- A renamed member must have no answer. Anything else has none, or F#'s: the member, its type,
  whether it is obsolete, and the type in front of it. Some uses must be answered, and the
  kinds where borzoi never does are pinned, and are the same on `main`.

| | uses | wrong here, DLL and reference | wrong on `main` |
|---|---|---|---|
| properties | 37,307 | 0 and 0 | 6,526 and 6,668 |
| literals | 990 | 0 and 0 | 134 and 134 |

F# rejects 2,238 of the property cells, each declared in advance and compared both ways.

**Undone one at a time, each part of the rule fails the grid:** either name of the two, finding
the type, leaving out extension properties and names that don't change, the accessors, the
path's rule, and the prefix rule for `open type`. The accessors' rule matters only where the
signature doesn't say, and has a unit test for that.

**The subagent's 40 libraries**, replayed on this version: 166 wrong answers of
`main` are gone, and none is new.

## What it costs

**Nothing in the packages I have.** I dumped every member that `main`'s reader and this one give
for 191 DLLs, 99 of them F# libraries: none is lost. Two renamed literals, ExtCore's `empty` and
Suave's `setCookie`, are now recorded as skipped under their F# names too.

Costs that no package shows:

- `static member val P` with a `[<CompiledName>]` had a right answer on `main`.
- `T2.Prop`, where an older *module* `T2` has `Prop` and a newer type `T2` renames its own.
- `Red` after `open type U`, where the union has a case `Red` and a property that compiles to `Red`.
- `Heir.Q`, where a parent of `Heir` is in a library that we can't read: `Heir` gets no answer.

What moved in the tests:

- **One line of `own_module_contest_grid`,** which came with today's `main`: `(unread)`, the names that
  the reader leaves out of that grid's library. No name left it, and 81 joined: both names of
  each renamed property, and the F# name of each renamed literal. One kind is an event, which to F# is
  a property. None of the grid's answers moved. I corrected its three comments about #2197.
- Four lines of `DocIdsFs.txt` go from `hit` to `miss`, all renamed
properties (`A` and `B` of `Renamed` and `RenamedAlike`).
- `the_env_projects_every_member_fcs_bound`
expects a renamed property to be missing, and recorded under both names.

## Older problems, each worth an issue

- At a name that an interface lacks (`New.J.R`, beside an older `Old.J.R`), or a type with a generic
  base type or one in a module, borzoi stays with the newer type, and F# takes the older one.
  The grid leaves those cells out, and says so.
- `x.get_Q()`, where the type has a property `Q` and its base type a method `get_Q`: F# takes the
  property's accessor, and borzoi the method. So does a renamed property's `get_Prop()`.
- `[<assembly: AutoOpen("Imp.V")>]` that names a module: for a literal `id` in it, F# takes that,
  and borzoi FSharp.Core's.
- After `module Q` and then an `open type` of a type with a static `Q`, `Q.z` is the module's to
  F# and the property's to borzoi.

## Checks

- `cargo fmt --check`, Clippy (workspace, and `assembly` and `sema` without features) and
  strict rustdoc, on this commit: clean.
- `borzoi-sema`, on this commit but for the line and comments above: all pass (378 library, 1,951
  others, 4 doctests), the grid for that line on this commit.
- `borzoi-assembly`: all pass (596 library, 503 others, 7 doctests), and the project gate's first
  step (`resolution`) passes without its manifest moving. Both are from before the last rebase,
  which had no conflict.
- The dump of 191 DLLs: as described above, from before the last rebases. The reader's part hasn't
  changed since.
- **Left to CI:** the tests of `borzoi`, `borzoi-corpus-diff` and `borzoi-oracle-harness`, the
  `sema` and `lsp` sweeps, and the gate's other steps.

**Not checked:** compilers older than this SDK's, `--standalone`, and libraries built by VB. Nobody
but me has read how parents are followed now.
