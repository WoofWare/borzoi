# Decline a project's value where a library may have the path (#2476)

**The commit:** `b2917d6` on `claude/library-module-opened-later-2476`, on top of `main` at e142fe1.

**The 8 wrong answers in FsCheck's tests go, and 45 right ones go with them** in 25 of the 26 projects: about 6 to 1. Your cheaper rule for abbreviations brought back all 51 in Unquote.

In the 26th project, B2R2's BinGraph, another 90 go because our reader fails on `B2R2.Core.dll`. The reason is below.

## What was wrong, and what we do now

```fsharp
open T                      // the project's own, with `module Gen = let constant (x: string) = x`
open L                      // a library's, with `module Gen = let constant (x: int) = x`
let a = Gen.constant 1      // F#: the library's, opened last. We said the project's.
```

- **One question, asked in one place.** Both ways to a project's value now end in one function, `record_project_value`, which asks first: could a library have this path?
- **It's yes if some library has a module or a namespace of that name, and has the next name for anything at all.** Any depth and any accessibility count. We don't look at scope or order: that code is gone.
- **It's exact about names.** #1996's question looks for pieces of names, so it finds `cons` in `const`. This one wants a whole entry of the library's signature data.
- **If the file abbreviates some module by the path's first name,** we ask the same question with the last name of what is abbreviated in its place. We don't follow it any further. If that is a single name, which the file abbreviates as well, the next name in any F# library is enough.
- **A library that we couldn't read could have everything.** An auto-open that can't be resolved doesn't count as that, since it hides no names.
- **`global.H.Leaf` keeps its answer only for a module of an earlier file.** One of the same file isn't there in F#, unless the file is `rec`.

**Only answers are taken away.** We never give the library's.

## Codex's round 4

| finding | now |
|---|---|
| memory for a name that repeats `Module` | `Module` comes off once and twice. A name that still ends in it is kept one time, and stands for every name that it starts with. A test limits the memory for 3,000 repeats to four copies of the name |
| the reason that hover gives | if only a library that we couldn't read takes the answer away, it's `IncompleteAssemblies` again. The 12 lines of `unread_reference_table` have that reason back |
| `unmodelled_project_binder_failures` | called in the three other tests too, and in the one about abbreviations |

**From round 3, still true:**

- **For an abbreviation, I ask about the next name, not the last.** With `P.text.Length`, the library has a string `text`, and `Length` is .NET's. F# agrees, and it's one of the tests.
- **Names are compared with F#** in `a_name_is_found_as_source_writes_it`: 6 forms of a name, each declared in 9 ways.
- **Speed:** 2,000 uses took 18 ms at round 3's fix, and 17 ms without any library. I haven't timed this version, which asks the same set.

**The other shapes** are in `other_ways_to_a_librarys_module_agree_with_fcs`, which has 16 now. `an_abbreviation_reaches_a_name_of_the_projects_alone` checks that an abbreviation keeps its answer where no library has the name in a module of that name.

## The cost

| | right | wrong | no answer |
|---|---|---|---|
| 22 projects | 248,405 → 248,374 | 38 → 38 | 263,906 → 263,937 |
| BinGraph | 6,558 → 6,468 | 4 → 4 | 2,946 → 3,036 |
| FsToolkit.ErrorHandling | 9,641 → 9,627 | 93 → 93 | 11,030 → 11,044 |
| FSharp.Data.Core.Tests | 18,955 → 18,955 | 109 → 109 | 4,453 → 4,453 |
| FsCheck.Test | 5,435 → 5,435 | 13 → 5 | 3,873 → 3,881 |

By name only, with the study's harness on `main` at ba7d25d, with and without the change.

- **The 45:** 21 in FSharpPlus, 14 in FsToolkit, 7 in Prime, 2 in DiffSharp and 1 in Hedgehog. They're names like `Seq.split` or `Result.zip`, which the project defines and a library's module of that name has too, or mentions.
- **The 90 in BinGraph** come back once our reader accepts `B2R2.Core.dll` (see the follow-up). A project with a reference that isn't built yet loses its dotted values in the same way.

## The grids

- **`project_and_library_module_grid`** is new: 2,308 paths against F#. None is wrong, but for 15 that are #2473: there we take the library's, as `main` does.
- **8 lines pinned as wrong under #1355 go:** 6 in `dotted_head_order_grid` and 2 in `global_root_grid`. None is left under #1355 in either, so I took its excuse out of the second. So do 2 lines under #1778, and the 3 that `opened_module_head_grid` called `alias-then-open`, whose excuse is out as well.
- **Right answers that go in the grids:** 72 lines in `dotted_head_order_grid`, 13 in `opened_module_head_grid`, 11 in `global_root_grid` and 19 in `union_rqa_attribute_grid`. In all of them the library has a module or a namespace of the very name.
- **Signature tests:** where the project and the library both have the module `ProbeNs.Shared`, eight tests in `resolve_signature_exports` and `resolve_signatures` now want no answer. Those that aren't compared with F# also check that we find the project's without the library.
- **Two floors are lower,** both because of those cells alone: 60 to 44 in the accessibility matrix, and 45 to 36 in the signature matrix. The second also has a new floor of 24 for its 26 answers without a library, which haven't changed.
- **`resolve_fsharp_core`:** a project's `List.rev` in front of FSharp.Core's gets no answer now.
- **`unread_reference_table`:** its 12 lines about a module in a dotted path now all say that both sides give no answer: with the library because it has the name, and without it because a reference couldn't be read. Before, 6 of them lost an answer without the library.

## It doesn't cover

- a path in a pattern;
- a project's union case or static member against a library's namespace: that's still #1996's question, which asks about modules only.

## Checks

| check | result |
|---|---|
| formatting | passes |
| strict docs of `borzoi-sema`, with and without features, and of the workspace | pass |
| Clippy, whole workspace, and `borzoi-sema` without features | passes |
| all tests of `borzoi-sema` | 2,331 pass, none fails |
| the 5 sema sweeps that have a manifest | all pass. One line of `infer_corpus_dump` moves, explained below |
| `project-corpus-gate.sh resolution` | passes: no wrong answers. One line of its manifest moves |
| undoing 20 parts, one at a time | a test fails each time |

**The two lines that move:** in WoofWare.Incremental, the project's own `Map.merge` gets no answer now, since FSharp.Core has a `Map` and that name too. In F#'s `Caches.fs`, the type inference gives up at one place for another reason than before. I compared all 15 MB of its output, and that reason is the only difference.

One undo check found no failing test at first, so I added a shape for it: two abbreviations of one name, where the earlier one counts.

**The last change is to one comment:** it linked to `a_library_may_have`, which is called `a_read_library_may_have` (Codex's round 5). On e142fe1 I ran only the docs and formatting. The rest of the table is from 6688e48.

**Not run:** the other sweeps, the rest of the gate, the tests of `borzoi`, and codex.

## Follow-up: why our reader refuses `B2R2.Core.dll`

- **Its signature uses a type that it never declares,** at slot 59 of the table of types. Our reader then throws the whole signature away: "osgn tycons slot 59 was never linked by u_osgn_decl".
- **F# reads it.** `fsc` compiles against the DLL. It warns about the same slot, 59 in `itycons`, but only with `--warnon:3186`, since that warning is off by default.
- **Who uses it:** attributes' arguments, in every use that I looked at. It must be `LogLevel` in `[<DefaultParameterValue(LogLevel.L2)>]`, on the parameters of `IPrinter` in `src/Core/Logging/IPrinter.fs`. I worked that name out from the source, as the signature doesn't give it.
- **What's missing in our reader:** it allows such a slot if only an attribute's *class* uses it (`PhaseOneState::finalize`, `keep_unlinked`). It needs to allow it for an attribute's *arguments* as well.
