# #2197, restarted: no answer for a renamed property or literal

Branch `claude/renamed-members-get-no-answer-2197`, one commit on `8147280`: `ac238c88e8facb7ba709cd97e34e342f63a68ff3`.

This restarts `claude/renamed-members-2197` (parked as `claude/parked-renamed-members-2197`),
which took five Codex rounds. This one has had four, and another whose answer was malformed.
**The next is the fifth.**

## What it claims

- **A property, event or literal that `[<CompiledName>]` renames gets no answer,** under its F#
  name or its compiled one, and nothing older or inherited is given instead. A property or event
  that shares a name with one in its type gets none either.
- Where a path names one (`T.Prop`), `T` gets no answer either, since F# may find both in an
  older `T`. So it is where `T` inherits from something in a library that we didn't read.

**The gap it leaves** is in the commit message and in #2510.

## The findings of round 4

1. **Cost.** References are looked up through an index of the assemblies and types by name, made on
   first use. With the 168 assemblies of the .NET reference pack, 235 lookups take 4.6 ms, with the
   index, instead of 160 ms. All 4,800 answers that I compared are `main`'s. A test counts the types
   that are looked at. I left out the flag for the whole environment, as it would save nothing now.
2. **Events.** My last report said that a renamed event gets no answer. **That was wrong:** I had
   seen its names in the list, and not checked that the event was gone. It is now, and the grid has
   events.
3. **The documentation key.** See the next section. A test reads the key that the compiler
   recorded, and fails with the old reading.
4. **The test index** goes by the file's place in the project.

## The two surveys

**Who reads the skipped names.** Fifteen places in three crates, as the LSP has some. Most ask about
members that we couldn't *decode*. At least eight would have needed an exception for renamed ones,
of which finding 3 was the second. So they have **a list of their own** now,
`Entity::renamed_members`, with whether each is static. `SkippedMember` is as on `main`, and so is
every reader of it. The new list is read by the lookups of a name, `open type`, the list of names that
a library has, and two places in the LSP's documentation that ask for a name.

**Which members can carry the attribute,** each tried with the compiler, and with a use by each name:

| | |
|---|---|
| property, indexer, `member val`, on one accessor only, in a `type T with`, event | renamed: refused, and in the grid |
| literal | renamed: refused, and in a grid of its own |
| default indexer (`Item`) | renamed: refused. Not in the grid, as we never answer for `x[1]` |
| `val` field, record field, enum case, union case | accepted, and renames nothing |
| method, operator, C#-style extension | renamed, with its F# name in the metadata, which `main` reads |
| anything else in a module | renamed, with its F# name in the signature, which `main` reads |
| abstract, `default`, `override`, interface implementation | rejected (FS0755) |

## What a fresh subagent found

It read the reworked version with the issue and not my reasoning, and wrote 17 sets of libraries.

**No wrong answer.** It found four ways in which a right answer of `main` was lost:

1. An abbreviation beside a generic base type (`type B = B<int>`) made the base type count as not
   read. **Fixed.**
2. `open type` of a type with a renamed *instance* property hid the file's own values of its
   names. **Fixed.**
3. A member of a type's own gets no answer if a base type renames a property to or from its name.
   **Kept, and in the commit message.** Most lookups decline beside an ordinary base member too.
4. `T` in `T.M` had no answer if a base type near it has `M`, and one further up renames something to
   `M`. **Fixed.**

The grid couldn't see 1 and 2, and can now. A unit test has 4. On its libraries, 32 answers are
back, none is newly wrong, and each answer still lost is of a contested name, or has a parent that
we don't read there.

## How I know

`renamed_members_diff` is a closed grid over the DLL and its reference assembly:

- **Properties:** two members of a type, over twelve kinds of accessor, access, order, types, static
  or instance, nine kinds of type, and eight ways to share names. Types that inherit them, in seven
  ways. Uses by path, on an instance, and after `open type`. An older library has every name, and so
  has a base type.
- **Literals:** in modules, with a literal or an ordinary value beside them, by path, after
  an `open`, and in a pattern.
- For each use the grid says whether it must be refused, and checks that by itself. Anything else
  has no answer or F#'s: the member, its type, whether it is obsolete, and the type in front.
  Some must be answered, and the kinds where we never do are pinned, and the same on `main`.

| | uses | a wrong answer would show | wrong here | wrong on `main` |
|---|---|---|---|---|
| properties | 30,771 | 6,218 | 0 and 0 | 6,125 and 6,159 |
| literals | 990 | 426 | 0 and 0 | 134 and 134 |

(DLL and reference assembly. `main`'s numbers are for 30,607 of the uses, before the additions for
the subagent's findings.) It takes about 200 s.

Undone one at a time, each part fails a test: either name of the two, finding the declaring type,
extension properties, names that don't change, the accessors, events, the retained members, each
reader of the new list in `sema`, parents (interfaces, generic, in a module, unread, beside an
abbreviation, a near one that has the name), and static or instance.

## What it costs

**Nothing in the packages I have.** Over 191 DLLs, 99 of them F# libraries, the reader gives exactly
what `main`'s does, and two literals' names in the new list (ExtCore's `empty` and Suave's
`setCookie`). No library there renames a property or an event. The subagent scanned 365 and found
none either.

What moved in the tests:

- `own_module_contest_grid`: the line `(unread)`, which lists what the reader leaves out of that grid's
  library. 81 names joined, both of each renamed property or event and the F# name of each renamed
  literal. No answer moved.
- `DocIdsFs.txt`: four lines go from `hit` to `miss`, all renamed properties, and three are new, for
  the test of finding 3.
- `the_env_projects_every_member_fcs_bound` and `renamed_record_and_union_properties_…` expect
  renamed properties in the new list.

## Older problems, each worth an issue

- At a name that an interface lacks (`New.J.R`, beside an older `Old.J.R`), or a type with a generic
  base type or one in a module, we stay with the newer type, and F# takes the older one.
- `x.get_Q()`, where the type has a property `Q` and its base type a method `get_Q`: F# takes the
  property's accessor, and we the method.
- `[<assembly: AutoOpen("Imp.V")>]` that names a module: for a literal `id` in it, F# takes that,
  and we FSharp.Core's.
- After `module Q` and then an `open type` of a type with a static `Q`, `Q.z` is the module's to
  F# and the property's to us.

## Checks

All on this commit, one after another:

- `cargo fmt --check`, Clippy (workspace, and `assembly` and `sema` without features) and
  strict rustdoc: clean.
- `borzoi-assembly`: all pass (596 library, 504 others, 7 doctests).
- `borzoi-sema`: all pass (379 library, 1,951 others, 4 doctests).
- `borzoi`'s documentation tests (88 and 158), and `borzoi-corpus-diff`'s 105 library tests: pass.
- The project gate's first step (`resolution`): passes, and its manifest doesn't move.

The dump of 191 DLLs is from before the fixes for the subagent's findings, which change in the
reader only that the list says what is static.

**Left to CI:** the rest of the tests of `borzoi` and `borzoi-corpus-diff`, the `sema` and `lsp`
sweeps, and the gate's other steps.

**Not checked:** compilers older than this SDK's, `--standalone`, and libraries built by VB. Nobody but
me has read the fixes for the subagent's findings.
