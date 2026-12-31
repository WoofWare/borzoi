# Decline a project's value where a library may have the path (#2476)

**The commit:** `150c753` on `claude/library-module-opened-later-2476`, on top of `main` at 26fa99d.

**The 8 wrong answers in FsCheck's tests go, and 45 right ones go with them** in 25 of the 26 projects. In the 26th, B2R2's BinGraph, another 90 go because our reader fails on one of its references. Without that failure, the rule costs nothing there.

## What was wrong, and what we do now

```fsharp
open T                      // the project's own, with `module Gen = let constant (x: string) = x`
open L                      // a library's, with `module Gen = let constant (x: int) = x`
let a = Gen.constant 1      // F#: the library's, opened last. We said the project's.
```

- **One question, asked in one place.** Both ways to a project's value now end in one function, `record_project_value`, which asks first: could a library have this path?
- **It's yes if some library has a module or a namespace of that name, and has the next name for anything at all.** Any depth and any accessibility count. We don't look at scope or order: that code is gone.
- **It's exact about names.** #1996's question looks for pieces of names, so it finds `cons` in `const`. This one wants a whole entry of the library's signature data.
- **A library that we couldn't read could have everything.** An auto-open that can't be resolved doesn't count as that, since it hides no names.
- **`global.H.Leaf` keeps its answer only for a module of an earlier file.** One of the same file isn't there in F#, unless the file is `rec`.

**Only answers are taken away.** We never give the library's.

## Your findings, and the fresh subagent's

| | in the tests |
|---|---|
| your 1, a path found in an earlier file | `a_path_written_in_full_agrees_with_fcs` |
| your 2, 3 and 4: friends, a union's case, `namespace global` blocks | new kinds of cells in the grid |
| your 5, the reason for a decline | looked up over the whole path, then its first name |

**The subagent found three more ways to a library's module, and one to a library's namespace.** F# agrees with all of them, and they're in `other_ways_to_a_librarys_module_agree_with_fcs`, with seven variants:

- **An abbreviation of a library's module** (`module Shared = Lib.Real`), and one of a name that both have. The question is now asked of what the abbreviation stands for too, unless that is written with `global.` and is an earlier file's module. #1996's question had the same gap for union cases, and it's closed there as well.
- **`global.` and a module of the same file.**
- **A library's namespace:** with `open Lib`, `Inner.T.x` can be a type `T` in the namespace `Lib.Inner`.

I ran the subagent once. It hasn't seen the version with these fixes.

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
- **The 90 in BinGraph:** `B2R2.Core.dll`'s signature stops our reader with "osgn tycons slot 59 was never linked by u_osgn_decl". Every dotted value of the project then has no answer. The same happens in any project with a reference that isn't built yet.

## The grids

- **`project_and_library_module_grid`** is new: 2,308 paths against F#. None is wrong, but for 15 that are #2473: there we take the library's, as `main` does.
- **8 lines pinned as wrong under #1355 go:** 6 in `dotted_head_order_grid` and 2 in `global_root_grid`. None is left under #1355 in either, so I took its excuse out of the second. So do 2 lines under #1778, and the 3 that `opened_module_head_grid` called `alias-then-open`, whose excuse is out as well.
- **Right answers that go in the grids:** 72 lines in `dotted_head_order_grid`, 13 in `opened_module_head_grid`, 23 in `global_root_grid` and 19 in `union_rqa_attribute_grid`. In all of them the library has a module or a namespace of the very name.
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
| all tests of `borzoi-sema` | 2,322 pass, none fails |
| the 5 sema sweeps that have a manifest | all pass. One line of `infer_corpus_dump` moves |
| `project-corpus-gate.sh resolution` | passes: no wrong answers. One line of its manifest moves |
| undoing 13 parts, one at a time | a test fails each time |

**The two lines that move:** in WoofWare.Incremental, the project's own `Map.merge` gets no answer now, since FSharp.Core has a `Map` and that name too. In F#'s `Caches.fs`, the type inference gives up at one place for another reason than before. I compared all 15 MB of its output, and that reason is the only difference.

The full tests and the undo checks ran on `main` at 9c524b0. I then recorded the two lines and rebased. After that I ran again, all passing: the whole Clippy, formatting, every group of tests that this change moves, the five sweeps and the gate's step.

**Not run:** the other sweeps, the rest of the gate, the tests of `borzoi`, and codex.

## Follow-up

- **Our signature reader fails on `B2R2.Core.dll`** (0 of its declarations read), with the message above.
