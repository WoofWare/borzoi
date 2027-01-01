# Decline a project's value where a library may have the path (#2476)

**The commit:** `52c3090` on `claude/library-module-opened-later-2476`, on top of `main` at 6688e48.

**The 8 wrong answers in FsCheck's tests go, and 96 right ones go with them** in 25 of the 26 projects. That's 12 to 1, a little over your limit of about ten:

| | right answers lost |
|---|---|
| a module or a namespace of the path's first name | 45, in 5 projects |
| **new: an abbreviation of that name** | **51, all in Unquote** |

In the 26th project, B2R2's BinGraph, another 90 go because our reader fails on one of its references.

**The 51 are more than the handful that you expected.** Unquote writes `module OP = Swensen.Unquote.OperatorPrecedence`, and then `OP.Zero`, `OP.Application` and so on. FSharp.Core has those names somewhere, so we give no answer.

**A cheaper rule that still follows nothing, if you want it:** ask only libraries that have a module called `OperatorPrecedence`, the last name of what is abbreviated. If that is a single name that the file abbreviates too, keep the present rule. I expect it to bring back nearly all of the 51. I haven't built it, since you asked for no exceptions.

## What was wrong, and what we do now

```fsharp
open T                      // the project's own, with `module Gen = let constant (x: string) = x`
open L                      // a library's, with `module Gen = let constant (x: int) = x`
let a = Gen.constant 1      // F#: the library's, opened last. We said the project's.
```

- **One question, asked in one place.** Both ways to a project's value now end in one function, `record_project_value`, which asks first: could a library have this path?
- **It's yes if some library has a module or a namespace of that name, and has the next name for anything at all.** Any depth and any accessibility count. We don't look at scope or order: that code is gone.
- **It's exact about names.** #1996's question looks for pieces of names, so it finds `cons` in `const`. This one wants a whole entry of the library's signature data.
- **If the file abbreviates some module by the path's first name,** it's enough that an F# library has the next name anywhere. We don't look at what the abbreviation stands for.
- **A library that we couldn't read could have everything.** An auto-open that can't be resolved doesn't count as that, since it hides no names.
- **`global.H.Leaf` keeps its answer only for a module of an earlier file.** One of the same file isn't there in F#, unless the file is `rec`.

**Only answers are taken away.** We never give the library's.

## Codex's round 3

| finding | now |
|---|---|
| 1. `module P = global.Twice` | gone, with every rule about what an abbreviation stands for |
| 2. two abbreviations of one name | the same |
| 3. ``WidgetModule`1`` | each library has one set of the names that source could write: as they stand, without the number of type parameters, and without each `Module` at the end |
| 4. the string table read at each use | the set is built once, on first use. A question is one look into it. 2,000 uses of a project's `List.x` beside FSharp.Core take 18 ms, and 17 ms without any library |

**One change to what you asked: for an abbreviation, I ask about the *next* name, not the last.** With `module P = Twice` and `P.text.Length`, the library has a string `text`, and `Length` is .NET's. No library need have it. F# agrees, and it's one of the tests.

**An abbreviation in an earlier file doesn't count,** since F# lets no other file see it.

**Names are compared with F#** in `a_name_is_found_as_source_writes_it`: 6 forms of a name (with `Module` once, twice or not at all, in backticks with a space or a backtick, and behind `get_`), each declared in 9 ways (value, class with 0, 1 or 2 type parameters, union, module, module beside a type, module with the suffix attribute, and value with a compiled name). A backtick in the name goes with values alone, as F# allows no other. Each cell has a name of its own. Before, 6 cells were wrong, and now none is.

**The earlier findings,** yours of round 2 and the subagent's, are still covered by the grid, by `a_path_written_in_full_agrees_with_fcs` and by `other_ways_to_a_librarys_module_agree_with_fcs`, which has 15 shapes now. `an_abbreviation_reaches_a_name_of_the_projects_alone` checks that an abbreviation keeps its answer where no library has the name.

## The cost

| | right | wrong | no answer |
|---|---|---|---|
| 22 projects | 248,405 → 248,323 | 38 → 38 | 263,906 → 263,988 |
| BinGraph | 6,558 → 6,468 | 4 → 4 | 2,946 → 3,036 |
| FsToolkit.ErrorHandling | 9,641 → 9,627 | 93 → 93 | 11,030 → 11,044 |
| FSharp.Data.Core.Tests | 18,955 → 18,955 | 109 → 109 | 4,453 → 4,453 |
| FsCheck.Test | 5,435 → 5,435 | 13 → 5 | 3,873 → 3,881 |

By name only, with the study's harness on `main` at ba7d25d, with and without the change.

- **The 45 without an abbreviation:** 21 in FSharpPlus, 14 in FsToolkit, 7 in Prime, 2 in DiffSharp and 1 in Hedgehog. They're names like `Seq.split` or `Result.zip`, which the project defines and a library's module of that name has too, or mentions.
- **The 90 in BinGraph:** the reference is `B2R2.Core.dll`. Its signature refers to a type that it never declares, and our reader then throws the whole signature away: "osgn tycons slot 59 was never linked by u_osgn_decl". F# only warns about that (FS3186, in `check` of `TypedTreePickle.fs`) and reads on. So it's a gap in our reader, and the 90 come back once it's closed. A project with a reference that isn't built yet loses its dotted values in the same way.

## The grids

- **`project_and_library_module_grid`** is new: 2,308 paths against F#. None is wrong, but for 15 that are #2473: there we take the library's, as `main` does.
- **8 lines pinned as wrong under #1355 go:** 6 in `dotted_head_order_grid` and 2 in `global_root_grid`. None is left under #1355 in either, so I took its excuse out of the second. So do 2 lines under #1778, and the 3 that `opened_module_head_grid` called `alias-then-open`, whose excuse is out as well.
- **Right answers that go in the grids:** 72 lines in `dotted_head_order_grid`, 13 in `opened_module_head_grid`, 29 in `global_root_grid` and 19 in `union_rqa_attribute_grid`. In all of them the library has a module or a namespace of the very name.
- **`global_root_grid` no longer wants an answer for `module A = global.Demo.Calc` and then `A.Zero`.** That was one of its two checks against passing by declining. The other, a plain `open global.…`, stays.
- **Signature tests:** where the project and the library both have the module `ProbeNs.Shared`, eight tests in `resolve_signature_exports` and `resolve_signatures` now want no answer. Those that aren't compared with F# also check that we find the project's without the library.
- **Two floors are lower,** both because of those cells alone: 60 to 44 in the accessibility matrix, and 45 to 36 in the signature matrix. The second also has a new floor of 24 for its 26 answers without a library, which haven't changed.
- **`resolve_fsharp_core`:** a project's `List.rev` in front of FSharp.Core's gets no answer now.
- **`unread_reference_table`:** its 12 lines about a module in a dotted path now all say that both sides give no answer. Before, 6 of them lost an answer without the library.

## It doesn't cover

- a path in a pattern;
- a project's union case or static member against a library's namespace: that's still #1996's question, which asks about modules only.

## Checks

| check | result |
|---|---|
| formatting | passes |
| Clippy, whole workspace, and `borzoi-sema` without features | passes |
| all tests of `borzoi-sema` | 2,329 pass, none fails |
| the 5 sema sweeps that have a manifest | all pass. One line of `infer_corpus_dump` moves, explained below |
| `project-corpus-gate.sh resolution` | passes: no wrong answers. One line of its manifest moves |
| undoing 15 parts, one at a time | a test fails each time |

**The two lines that move:** in WoofWare.Incremental, the project's own `Map.merge` gets no answer now, since FSharp.Core has a `Map` and that name too. In F#'s `Caches.fs`, the type inference gives up at one place for another reason than before. I compared all 15 MB of its output, and that reason is the only difference.

The full tests, the undo checks, the sweeps and the gate ran on `main` at ee4d067. Two undo checks found no failing test at first, so I added one for each and rebased. After that I ran again, all passing: the whole Clippy, formatting, every group of tests that this change moves, the five sweeps and the gate's step.

**Not run:** the other sweeps, the rest of the gate, the tests of `borzoi`, and codex.

## Follow-up

- **Our signature reader refuses a DLL that F# reads with a warning:** `B2R2.Core.dll`, as above.
