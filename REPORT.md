# Decline a project's value where a library may have the path (#2476)

**The commit:** `5776c072e`, pull request #2559, on `claude/library-module-as-written-2476`, on top of `main` at 8147280. It has the exact content of my last state.

**This is a restart,** as the independent review on `claude/cloud-notes-2476-2476` asked. It restarts `claude/library-module-opened-later-2476`, which had six rounds of Codex and is parked as `claude/parked-library-module-opened-later-2476`.

**The 8 wrong answers in FsCheck's tests go, and 45 right ones go with them,** about 6 to 1, over all 26 projects. BinGraph loses none any more.

## PR text

TITLE: Decline a project's value where a library may have the path (#2476)

```fsharp
open T                      // the project's own, with `module Gen = let constant (x: string) = x`
open L                      // a library's, with `module Gen = let constant (x: int) = x`
let a = Gen.constant 1      // F#: the library's, opened last. We said the project's.
```

If the project and a library both have a module of one name, F# tries them newest first and takes the first that has the next name. We always took the project's.

Now a project's value gets no answer if a library that we've read has a module or a namespace called by a part of the path as it's written, and has the next name for anything at all. We don't look at scope or order, and we never give the library's answer instead.

**Over 26 projects, 8 wrong answers go, and 45 right ones go with them.** The 8 are in FsCheck's tests. The 45 are 21 in FSharpPlus, 14 in FsToolkit.ErrorHandling, 7 in Prime, 2 in DiffSharp and 1 in Hedgehog. They're names like `Seq.split`, which the project defines and a library's module of that name has, or mentions. Writing the module's whole path doesn't bring these answers back, as the question is asked of every part of a path. `global.` in front does, for a module of an earlier file.

**It doesn't cover** a path through a module abbreviation (#2541), a library that we couldn't read, or a path in a pattern.

This restarts `claude/library-module-opened-later-2476`, which took six rounds of Codex and is parked as `claude/parked-library-module-opened-later-2476`. An independent review asked for the narrower rule.

## What was wrong, and what we do now

```fsharp
open T                      // the project's own, with `module Gen = let constant (x: string) = x`
open L                      // a library's, with `module Gen = let constant (x: int) = x`
let a = Gen.constant 1      // F#: the library's, opened last. We said the project's.
```

**The rule:** a project's value gets no answer if a library that we've read has a module or a namespace called by a part of the path as it's written, and has the next name for anything at all. Any depth and any accessibility count. We don't look at scope or order.

- **One question, asked in one place:** both ways to a project's value now end in `record_project_value`, which asks it first.
- **`global.H.Leaf` keeps its answer only for a module of an earlier file.** One of the same file isn't there in F#, unless the file is `rec`.
- **Only answers are taken away.** We never give the library's.

## After round 9, which had no findings: two manifests for CI

- **`crates/corpus-diff/manifests/generator_metrics.txt`:** the new cause `LibraryMayHavePath` adds 14 metric paths. CI's `Whole-project resolution` failed on them, in the tests of `borzoi-corpus-diff`. I hadn't run that crate's tests after I added the cause.
- **`crates/lsp/tests/manifests/xml_doc_source_projects.txt`:** one line goes, for the project's own `Map.merge` in WoofWare.Incremental. That's the lost answer that `project_corpus.txt` has as well. F# has no doc comment for it, so hover loses the name and no text. It would have failed a later step of the same job, and I found it by running that step.

No other file changed.

**Every step of `project-corpus-gate.sh` passes on this content:** `resolution`, `corpus-diff-tests`, `assembly-projection`, `existence-index`, `restore-graph`, `restore-cone`, `xml-doc-source` and `project-load`.

## Codex's round 8 of the restart: this grid's own grader is gone

Both findings were about how the grid graded. It now calls the grader of `global_root_grid`, and so do the 17 programs and the path written in full.

- **The grader moved to `common/answer_grade.rs`,** because it needed one parameter: which files of the project to grade. `global_root_grid` graded the last file only, and it still does. Its manifest doesn't move. A failure prints the line now, and not the whole file.
- **It grades every answer in the probe files,** not only those in the cells' paths: at its exact place, with F#'s declaration there. So a value at `Leaf` instead of `H.Leaf` fails.
- **The known wrong answers are written out:** the cell, the name in its path, and the library's declaration. Nine cells have 15 such answers: the module in each, and its `Leaf` in six. The nine programs under #2541, and the two in which F# has nothing without the library, are in tables of the same kind. The test fails if one of them goes missing.
- **No kind of cell had to be left out.**

**On six broken resolvers the grid fails each time,** with the product change on:

| resolver | what the grid shows |
|---|---|
| another cell's declaration | 50 wrong |
| a second, wrong answer beside the right one | 50 wrong |
| a value at `Leaf` instead of `H.Leaf` | 50 wrong |
| an answer for the module alone | 50 wrong |
| the library's for the project's | 50 wrong |
| the last name always declined | 50 lines of the manifest move |

## Codex's round 7 of the restart, and the whole question closed

**The finding:** the grid compared only whose an answer is. Now each answer is compared with the very declaration that FCS has (`unmodelled_contributor_grid::agrees`). The three letters are for the manifest alone, in which no line moves. Each cell's head is a name of its own, and each `Leaf` of the project has a line of its own, so no two look alike.

**What each test of this change compares, and what it missed until now.** Everything in the third column is fixed.

| test | compares | missed, until this round |
|---|---|---|
| `a_projects_module_and_a_librarys_agree_with_fcs` | every answer in the probe files: its exact place, and its declaration with FCS's. Where FCS has none, any answer fails. For a decline, the manifest has the reason | another cell's `Leaf`; a second answer at one place; an answer at a place that is no name of the path; an answer where F# rejects the path; in the cells under #2473, any answer of the library's |
| `each_cell_is_a_program_of_its_own` | the text of each cell's library and project | nothing that I know of |
| `a_path_written_in_full_agrees_with_fcs` | with the library and without it: FCS's full name, every answer inside the path, and that one is recorded | which `H.Leaf` either side has; an answer at a single name |
| `a_name_is_found_as_source_writes_it` | FCS's full name; the question for that name, another name, and another module | a name that FCS takes from another module; a yes for any module |
| `other_ways_to_a_librarys_module_agree_with_fcs` | with the library: FCS's full name, and every answer of ours. The project's under #2541 is the declaration that FCS has without the library. Without the library: the same comparison | which declaration of the project we have, in both runs |
| the eight older tests that now expect no answer | every answer inside the path, and FCS's declaration | an answer at a single name of the path; in `resolve_fsharp_core`, which item we have without the library |
| `a_library_has_the_names_of_its_modules_and_namespaces`, `every_spelling_of_a_name_is_found` | names that must be found, names that mustn't, and the space that the keys take | too many names found only costs answers, so the list of those that mustn't is short: 8 |
| the two shapes in `walk_cost_scaling` | the growth of the work, on macOS alone; that they parse, everywhere | whether the library is asked at all. `the_shapes_about_a_librarys_modules_ask_about_them` checks that, everywhere |

**Tested on broken resolvers,** with the product change on: one that gives another cell's declaration, and one that puts a second, wrong answer beside the right one. Each has 50 wrong cells in the grid, and fails the 17 programs too. Neither would have shown before.

**Still outside all of them:** a path in a pattern, and what the change doesn't cover, as listed below.

## Codex's round 6 of the restart: two tests

Round 5 had no findings.

| finding | now |
|---|---|
| 1. the 17 programs took any answer but the project's for a decline | each name of the path has to be declined, or the whole is the project's, for the nine under #2541. F#'s answer is compared with the very declaration in the library, such as `PS.Lib.Twice.x` |
| 2. an older test didn't say what F# answers any more | every older test that expects no answer now asserts that F# has the project's declaration, in the signature file or in the earlier file |

- **The older tests are** three in `resolve_signatures`, four in `resolve_signature_exports` and the one in `resolve_fsharp_core`. `assembly_fall_through_agrees_with_fcs` did it already. The two matrices count the cells in which F# has the project's and we decline beside the library: 17 and 18, with a floor for each. F# has what the tests said, in all of them.
- **On a resolver that always takes the library's,** 11 of the 17 programs fail. Before, none would have.

## Codex's round 4 of the restart: a test again

**The finding:** 20 of the 47 probes in the spelling test have no answer without the library either, so "no answer" proved nothing. `a_name_is_found_as_source_writes_it` now asks the question itself, for each module and name of the compiled library: that name yes, and another name no. F# finds the library's in each.

**The same check for every other test that expects no answer:**

- **With the product change off, each of them fails:** 17 tests, among them the five older grids, eight signature tests, one of `resolve_fsharp_core`, and three of the new file.
- **Three of the 17 programs in `other_ways_to_a_librarys_module_agree_with_fcs` were empty:** we have no answer there without the library either, `module rec` among them. The test resolves each program without the library too now, and lists those three by name.

## Codex's round 3 of the restart: all about the tests

| finding | now |
|---|---|
| 1. the module's answer was taken for the leaf's | each cell has a verdict for the module, for `Leaf` and for the whole path. The manifest says for each whose F# has and whose we have |
| 2. the two scaling shapes didn't parse | they start with a `module` header, without the prelude. `every_flat_repetition_parses_cleanly` checks every shape, on Linux too. It found that `namespace_module_lets`, which is on `main`, never parsed either, so a `namespace` header goes without the prelude now as well |
| 3. 968 cells were doubles | the other order of the `open`s is there only where the probe opens both. `each_cell_is_a_program_of_its_own` compares the cells' programs. It found more doubles: above and below the `open`s, in a probe without any. 1,254 cells are left, and each is a program of its own |

**The grid tested on broken resolvers,** each time with the product change off:

| resolver | positions that the manifest shows as moved | wrong answers that it names |
|---|---|---|
| the change off, nothing else | 196 at the leaf, 128 at the whole path | 64 |
| (a) the last name always declined | 50 right answers go: 25 at the leaf, 25 at the whole path | 0 |
| (b) an answer for the name before the last alone | 221 at the module, 178 at the leaf, 25 at the whole path | 74 |
| (c) always the library's | 221 at the leaf, 153 at the whole path | 310 |

The test fails each time. I did this once, by hand, so no standing test does it.

## Codex's round 2 of the restart

| finding | now |
|---|---|
| 1. the grid didn't look at an answer over the whole path `H.Leaf.Length` | it compares that with F# as well. The manifest says whose `Length` each side has |
| 2. the manifest's line in `.gitattributes` | added |

**The cells that go on tested nothing before.** The project's `Leaf` was a string in them, and we never answer `.Length` on that, with the change or without it. Now it's a module with a `Length`, so the whole path is a value of the project's.

## Codex's round 1 of the restart

| finding | now |
|---|---|
| the scaling test built `fcs-dump` in the child | the parent finds FSharp.Core and hands its path to the child |
| a C# library's namespace was reported as an F# module that contends | the question has a cause of its own, `LibraryMayHavePath`. In the manifests only that label changes, in every line that moves |

## What went since the parked branch

- **Everything about abbreviations.** Paths through them stay as on `main` (#2541).
- **Giving no answer because some reference couldn't be read.** `main` keeps its answers there, as for types (#2460).
- **The list of long names.** Each library has one set of keys: each name cut at the backtick, then without any `Module` at the end, however many. The name that's asked for is cut in the same way.

## The cost

| | right | wrong | no answer |
|---|---|---|---|
| 22 projects | 248,405 → 248,374 | 38 → 38 | 263,906 → 263,937 |
| BinGraph | 6,558 → 6,558 | 4 → 4 | 2,946 → 2,946 |
| FsToolkit.ErrorHandling | 9,641 → 9,627 | 93 → 93 | 11,030 → 11,044 |
| FSharp.Data.Core.Tests | 18,955 → 18,955 | 109 → 109 | 4,453 → 4,453 |
| FsCheck.Test | 5,435 → 5,435 | 13 → 5 | 3,873 → 3,881 |

By name only, with the study's harness on `main` at ba7d25d, with and without the change.

**The 45:** 21 in FSharpPlus, 14 in FsToolkit, 7 in Prime, 2 in DiffSharp and 1 in Hedgehog. They're names like `Seq.split` or `Result.zip`, which the project defines and a library's module of that name has too, or mentions.

## How we know

- **`project_and_library_module_grid`** is new: 1,254 paths against F#. None is wrong, but for 9 cells that are #2473: there we take the library's module, as `main` does, and in 6 of them its `Leaf` too.
- **Round 6's third finding is fixed there:** every name of a path is compared even if F# rejects a later one, and the line starts with `accepted` or `rejected`.
- **17 programs in `other_ways_to_a_librarys_module_agree_with_fcs`.** Nine go through an abbreviation and take the project's. They're pinned under #2541, and the test fails if the list of wrong ones changes in either direction. Four give no answer because of this change. One gives none beside the library with the change or without it, and three give none even without the library.
- **Every spelling that a simple model makes of a name is found** (`every_spelling_of_a_name_is_found`), and the keys take at most three times the space of the names.
- **Two shapes in `walk_cost_scaling`:** N abbreviations with N uses, and N long names that a library has too, with N uses. That test only counts on macOS. Here I counted CPU time for it by a temporary patch: the work grows 10 and 8.6 times for 8 times the input. With a lookup that reads every name, it grows 61 times and the test fails.
- **Every moved line of the five older grid manifests** goes from an answer of `main` to none. I checked that with a script, once. No standing test does it.

**Lines pinned as wrong that go:** 8 under #1355 (6 in `dotted_head_order_grid`, 2 in `global_root_grid`), 2 under #1778, and the 3 that `opened_module_head_grid` called `alias-then-open`. None is left under #1355 in `global_root_grid`, nor of the last kind, so their excuses are out.

**Right answers that go in the grids:** 72 lines in `dotted_head_order_grid`, 13 in `opened_module_head_grid`, 11 in `global_root_grid` and 19 in `union_rqa_attribute_grid`. In all of them the library has a module or a namespace of the very name.

**`unread_reference_table`:** with the library, its 12 lines about a module in a dotted path now give no answer. Without it, they're as on `main`, so 6 of them read `unsupported` instead of `agrees`, and 6 `agrees` instead of `lost`.

**Two floors are lower** because of such cells alone: 60 to 44 in the accessibility matrix, and 45 to 36 in the signature matrix, which also has a new floor of 24 for its answers without a library.

## It doesn't cover

- a path through a module abbreviation (#2541);
- a library that we couldn't read;
- a path in a pattern;
- a project's union case or static member against a library's namespace: that's still #1996's question, which asks about modules only.

## Checks

| check | result |
|---|---|
| formatting | passes |
| Clippy, whole workspace, and `borzoi-sema` without features | passes |
| strict docs of `borzoi-sema`, with and without features, and of the workspace | pass |
| all tests of `borzoi-sema` | 2,330 pass, none fails |
| the table of hostile inputs | passes |
| `project-corpus-gate.sh corpus-diff-tests` | 190 pass, none fails |
| the 5 sema sweeps that have a manifest | all pass. One line of `infer_corpus_dump` moves |
| `project-corpus-gate.sh resolution` | passes: no wrong answers. One line of its manifest moves |
| undoing 14 parts, one at a time | a test fails each time |

**The two lines that move:** in WoofWare.Incremental, the project's own `Map.merge` gets no answer now, since FSharp.Core has a `Map` and that name too. In F#'s `Caches.fs`, the type inference gives up at one place for another reason than before.

**On 8c26b39,** after round 8, which only changed tests, I ran Clippy, formatting, and every group of tests that this change moves or adds, `own_module_names_grid` and `own_module_contest_grid` included. All pass, and no manifest moves.

**On 70531a8,** after round 4, which only changed tests and a function for them, I ran again: Clippy, formatting, the docs, the tests of the new file and the check that the scaling shapes parse. The tests of `borzoi-oracle-harness` ran there after round 3, and every other group whose manifest moves after round 2. The gate's `resolution` step is from 1d7d33f, after round 1. The full sema tests, the undo checks and the sweeps are from 780c355, before round 1.

**Not finished when this was written:** the last of `lsp`'s five sweeps (the first four pass), the tests of `borzoi`, and all of `sema`'s sweeps on this base. **Not run:** the sweeps of the other crates, and codex.
