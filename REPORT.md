# #1254 step 4: go-to-definition over every symbol set (rebuilt)

Branch: `claude/definition-over-symbol-sets-rebuilt-1254`, one commit
(7c032699), amended on 9a2311da (on main 3605cf15). Round 6's findings are
fixed; ready for round 7.

## Round 6 (on 9a2311da)

1. **P2, test: `answered_over_sets` counted what the fallback can give.**
   Now two counters, both asserted > 0: `in_another_file` (a definition in
   another file: 2 in the 32 cases) and `in_an_undecided_file` (any answer
   in a file reading an undecided name: 86).
2. **P3: `reads` looked at the directive line once per set.** Definition
   already asks about the directive once, before any set. So `reads` now
   answers only whether an `#if` skips the code, and its doc says where the
   directive is asked. Step 5 asks the same way, before its loop.

**The sets switched off** (`symbol_sets_for` returning `None` at once),
every test of the change run:

- Fail: all 3 `symbol_sets_counts`/`states` tests, both `evicting`, the
  generated `answers` test, `a_path_split_by_an_if…`, definition's 3 unit
  tests, the latency scenario in `dispatch_coalescing`, and the FCS
  differential `symbol_sets_fcs`.
- Passed, and strengthened: `a_broken_directive_line_is_not_answered` (it
  only said "no answer on line 4"; now it also needs the sets' answer at
  `b` on line 3) and `a_repeated_module_is_answered_as_told` (it only said
  "something answered"). Both now need an answer the fallback can't give:
  the helper returns those separately (a definition in another file, or
  any in a file reading `NET8_0`). Both fail with the sets off now.
- Still pass, by design:
  - `hover_explains_where_definition_tries_no_set`: its claim is about
    files where no set is tried (the `.fsi`, a file outside the project),
    so the sets can't move it. Its middle element (the implementation
    file has no explanation) holds either way.
  - The `semantic::symbol_sets` and `file_folds` unit tests: they test the
    rule, the scan, the bound, `locate` and `fold_over` directly, not a
    request, so they don't go through `symbol_sets_for`.
  - `directive_lines`: it tests the function alone.

Checks on 7c032699: fmt, Clippy (all targets and features, and the
featureless lib), strict rustdoc, the 10 `symbol_sets_*` tests, the 19
`dispatch_coalescing` tests, and 46 definition/fold/symbol-set unit
tests.

## Round 5 (on 6a28a5b7)

**P1, test: the directive-line sweep was per byte times line.** Fixed in the
test. `directives_are_refused` now asks `on_a_directive_line` at each
directive token's first, middle (first char boundary from halfway) and last
byte. The function answers for the whole line at every char boundary, so
those three stand for every byte. It asserts that no token holds a line
end, so the claim fails loudly if it's ever wrong. The long name stays in
the alphabet.

- Time of `cargo test -p borzoi --lib -- symbol_sets directive_lines
  handlers::definition file_folds` (46 tests): **3,730 s before** (round 4's
  run, with the long name), **178 s after**. The directive-line tests alone
  take 2.5 s.
- The other sweeps that draw hostile source, timed with the long name in
  round 4: `borzoi-cst` unit tests 30 s, `fsyacc_engine` 6 s, `fsyacc_units`
  17 s, `handlers_document_symbol` 16 s, `path_equal_buffers` 35 s,
  `stray_bytes` 91 s (92 s without the entry), `borzoi-oracle-harness` 15 s.
  None does per-byte work.
- In the product, `on_a_directive_line` reads the cursor's line once per
  request, plus once per set (`LocatedFile::reads`): at most 33 reads of one
  line. It's linear already, so there's nothing to change. Step 5 calls it the same way.

Checks on 9a2311da: fmt, Clippy (`borzoi`, all targets and features), the 46
tests above.

## Round 4 (on 20f65ba3)

1. **P2, a long name copied into every file.** Taken the second way: no set
   is tried when the undecided names come to more than 1,024 bytes together
   (`MOST_NAME_BYTES`). The rule returns no verdict, as for a doubted
   `LangVersion`, so the project is refused as before and the name isn't
   spelled into a message. `names_past_the_byte_bound_are_not_tried` checks
   1,024 bytes (tried) and 1,025 (not). The names are `*_OR_GREATER`, because
   a name the build can't add is simply undefined. Undo: without the bound
   the test fails. The plan's limit paragraph says so.
   The hostile sources have a new long run: `#if` over a name of 100,000
   letters ending `_OR_GREATER`, guarding a binding. Every sweep that draws
   hostile source passed with it. One manifest moved,
   `fsyacc_units_hostile.txt`: 2 out, 2 in. Nothing under `crates/cst`
   changed. The new entry shifts which long run each case draws, and both
   pairs are "a start differs" under the same prefixes.
2. **P3, the cap at 0 untested.** `chosen_positions_in_fsharp_core…` now asks
   twice more at `List.map` in each server and counts envs built
   (`end_generation().envs.built`): 0 with envs kept, 1 each time with the
   cap at 0. Undo: with `set_name_table_cap` doing nothing it fails
   ("request 0: envs dropped").

Checks on c1a0eff6: fmt, workspace Clippy, strict rustdoc (`borzoi`,
`borzoi-oracle-harness`), `borzoi-cst` unit tests (1,387), `fsyacc_engine`,
`fsyacc_units`, `handlers_document_symbol`, `path_equal_buffers`,
`stray_bytes`, the 10 `symbol_sets_*` tests, 46 symbol-set/definition/fold
unit tests, and all of `borzoi-oracle-harness`. The full gate has not been
rerun since d1e6a6b5.

**This is a restart** of `claude/definition-alone-over-symbol-sets-1254`
(334bf16a), which took 9 rounds. That branch was itself the restart of
`claude/parked-definition-over-symbol-sets-1254`, which took 5. It follows the
structural verdict on `claude/cloud-notes-1254-step4-structure`, which the user
agreed to.

## Text for the pull request

> **Answer go-to-definition over every symbol set (#1254)**
>
> A project whose files read `#if` names its build may add (`NET8_0`, `TRACE`,
> `NULLABLE`, `NETSTANDARD2_0`, …) is refused by its own fold, and
> go-to-definition there falls back to one file alone, which declines any file
> that reads such a name.
>
> With this change, where step 3's rule says the project's sets are tried (at
> most 5 names, sets × files at most 1,024, `LangVersion` trusted),
> go-to-definition folds the project under every set of values for those names,
> and answers where every set names the same target.
> - **The first set** goes through the project's ordinary entry, which finds the
>   SDK and the env.
> - **Every other set** folds over that env (`fold_over`, which can find
>   neither), and infers over the resolution the request holds.
> - **The env** is held until the answer is given.
> - **No answer, and no single-file fallback,** where a set declines, names
>   another target, or skips the code at the cursor, and on any line that holds
>   `#if`, `#elif`, `#else` or `#endif`.
> - **The fallback, as before,** where the sets aren't tried, the file is a
>   signature file or not compiled, or the first set can't be read: refused for
>   another reason, or its references failed for a moment, which the next
>   request tries again.
> - **The place** (a line index, or a referenced assembly's PDB) is worked out
>   once, for the target the sets agree on.
> - **Sets are made one at a time,** and the first no stops the request: none is
>   made on a directive's line, and a set that skips the cursor's code, declines
>   or names another target leaves the rest unmade.
>
> Hover isn't answered over the sets; in an implementation file where they are
> tried, it no longer says "No definition available". The message says that
> go-to-definition sees other files only where every way the build may define
> the names agrees.
>
> **What it costs.** However many sets there are, a request obtains its env
> once, as an ordinary request does, and folds at most 32 times.
>
> **What it's worth.**
> - **FSharp.Control.AsyncSeq** goes from **0 to 5,941 answered positions**,
>   1,169 of them into its other file, each equal to the answer of a server told
>   each of the four assignments.
> - **Of the 71 projects** in the count with an undecided name, **51 are tried**
>   with the SDKs they pin. The rest:
>   - `LangVersion` in doubt, so not tried: 5;
>   - refused before the sets: Compile items a Paket restore or build step
>     would fetch (5), the language version's shape (4), `DefineConstants`
>     written by a target (2);
>   - no verdict on the sets: 2;
>   - no undecided name, or gone: 2.
> - **No right answer is lost** on the projects measured.
>
> (Those figures were measured on the restarted branch, whose answers this
> one keeps.)
>
> **How it's checked.**
> - **Generated projects:** every definition equals a server told the real
>   symbols' (`Workspace::with_assumed_symbols`) at every position, and FCS's
>   under them (`symbol_sets_fcs`); none is given on a directive's line.
> - **Eviction** (`symbol_sets_evicting`): with the name-table cap at 0, so
>   that every fold drops its env, every position answers as with envs kept,
>   into a small referenced library at every position and into FSharp.Core at
>   one chosen position for each kind of target.
> - **State:** a server that was edited, interrupted at a generated checkpoint,
>   or asked twice answers as a fresh one does.
> - **Fixed shapes** at every character, against every assignment: a split
>   path, a repeated module, a module only one set has.
> - **Directive lines:** every conditional directive's token, over hostile and
>   generated source, is on a refused line.
>
> This restarts `claude/definition-alone-over-symbol-sets-1254` (9 rounds),
> itself a restart of the parked definition-and-hover branch (5 rounds), as the
> structure an independent review proposed.

## Codex round 2

No wrong answer. Two findings, fixed in d1e6a6b5, which is still stacked on
the extraction: #2575 hadn't merged when I pushed.

1. **Look before every set's fold.** `file_resolution_over`, which every set
   after the first goes through, now takes the `Watch` and checks it before
   calling `fold_over`, unless the set's cached fold serves. The first set
   already looks in `resolved_prefix_in` before its fold. So every call of
   `fold_over` has a look on its caller's side.
   - A new scenario in the dispatch-latency sweep
     (`dispatch_coalescing::a_request_stops_for_a_notification_wherever_it_arrives`):
     a cold definition over a project of two files, the first reading
     `NET8_0`, so two sets.
   - Before the fix it failed: a notification as the second set's last file
     parsed (span 15) let `resolve_project` begin before the request stopped.
     With the fix it passes.
2. **The eviction test made cheap, from about 250 s to 12.5 s**, including
   building the small library. It's now two tests:
   - **Chosen positions with the real FSharp.Core:** one per kind of target,
     a member (`List.map`), an entity (the module `List`) and a union case
     (`Some`). Each must answer into FSharp.Core with envs kept, and the same
     with the cap at 0.
   - **The sweep over every position** of 12 generated projects, against an
     env holding only `MiniLibPdb`: `borzoi-assembly`'s tiny F# fixture with
     an embedded PDB and sources, built once by `ensure_minilib_pdb_dll`, with
     no framework reference. 325 answers, 211 into the library.

   Undo check: with every set through the ordinary entry, both tests fail.

## Codex round 1

No wrong answer. Two findings, fixed in f7b46303. It's still stacked on the
extraction (8acf630e), which hadn't merged when I pushed: main was at
e8f93181.

1. **Each set made as it's needed, with the first no stopping the request.**
   - `locate_file_over_symbol_sets` is split. `symbol_sets_for` gives the
     project and the sets to try, parsing nothing. `locate_under` makes one
     set's parses and locates the file in them.
   - The loop checks the cursor's line for a directive before any set is made.
     Then, for each set in order, it locates the file, checks whether that set
     reads the cursor's code, folds it, and compares its target, stopping at
     the first no with `Served(None)`, so nothing falls back.
   - The new test, `a_request_stops_at_the_first_set_that_says_no`, pins parses
     and folds on a fresh server over 32 sets (n = 6 files):

   | cursor | folds | parses | answered |
   |---|---|---|---|
   | a directive's line | 0 | 1 (the project's own fold, stopping at the first file) | no |
   | code the first set skips (inside `#if NET8_0`) | 0 | n | no |
   | a name the sets declare apart (`M0.x0`) | 3 | n + 2 | no |
   | a name every set agrees on | 32 | n + 31 | yes |

   The disagreement is found at the third set, not the second: the sets
   follow the sorted names, so `NET472` flips first and `NET8_0` second.

   Undo check: making every set before looking at the cursor gives 37 parses
   for the dead cursor instead of 6, and the test fails.
2. **Interruptions between two sets.** The state test measures the cold
   request over its starting texts: 15 checkpoints, 2 folds. It draws each
   interruption from 1 to that count, counts the folds an interrupted request
   made, and requires at least one that stopped after some sets and before
   the rest. One does (`between_sets: 1`).

## What changed from the restarted branch

**Gone** (as the verdict lists):
- `SdkRoot`, its parameters, the `test-support` gating of
  `dotnet_root_for_project`, and `borzoi-corpus-diff`'s feature for it;
- `LocatedFile.sdk_root`;
- the `transient` result of `fold_definition` and its switch
  (`transient_inferences`);
- `unread`;
- both searches for another set's fold, resolution and inference;
- the five counts tests: `only_folds_and_parses_grow…`,
  `a_referenced_member_is_looked_up_once`, `a_request_after_a_stopped_one…`,
  `one_line_index…`, `an_inference_that_failed_transiently…`.

**New:**
- `file_resolution_over` folds a set over the env another set's resolution
  holds. It uses the set's cached fold only where that ran over the same parses
  (one allocation, `ProjectParses::same`) and env. Otherwise it calls
  `fold_over`, with its own previous fold as the base where that ran against
  the env, else the first set's.
- `infer_over`, split out of `inferred_prefix_in` as `fold_over` was out of the
  resolution, with `file_inference_over` on it.
- The loop in `definition_over_symbol_sets`: the first set by
  `file_resolution_watched`; stop if retryable; every set's definition with
  `Infer::Over`.

**Stays:** `Found` and locating once, `reads`, the directive-line rule, hover's
text, the answers, states and FCS tests, and
`a_second_symbol_set_costs_a_fold_and_the_files_that_read_its_names` (one env
built, a fold per set, n + sets − 1 parses, a repeat computes nothing). The
transient-references unit test stays too, as the test of the one retryable
check. About 874 product lines are added (the old branch added 934), counting
unit tests inside product files.

## The one new test

`symbol_sets_evicting`: with the name-table cap at 0
(`SemanticState::set_name_table_cap`, behind `test-support`), so that every
fold drops its env, every position must answer as with the default cap.
- **Its first version** (a05e4ef7) swept every position against a project
  referencing FSharp.Core.
- **On the restarted branch it failed,** as the verdict predicted: `None`
  where the kept server went to FSharp.Core's `list.fs`.
- **On the rebuild it passed,** and it failed again with every set through the
  ordinary entry.
- **Its current form** (round 2 above): a sweep against a tiny library, and
  chosen positions against FSharp.Core.

## Checks

- Passed on d1e6a6b5: `cargo fmt --check`; workspace Clippy; featureless
  Clippy for `borzoi`; strict rustdoc, with and without features; the 10
  `symbol_sets_*` integration tests; the `symbol_sets`, `handlers::definition`,
  `file_folds`, `project_deferral` and `parses` unit tests (99); the FCS test;
  and the oracle-harness tests.
- On 20f65ba3, after the rebase: `all_case_groups_are_declared` (reads
  `main.rs`) and the `borzoi-oracle-harness` tests (read `boundaries.tsv`)
  pass; so do `cargo fmt --check`, workspace and featureless Clippy, strict
  rustdoc, the 10 `symbol_sets_*` tests, the 6 `stray_bytes` tests, and the
  symbol-set, definition, fold, deferral and parse unit tests (98).
- The full gate passed on d1e6a6b5: every test of `borzoi` (1,281 unit,
  843 integration), `borzoi-corpus-diff` and `borzoi-oracle-harness`, and the
  `lsp` sweeps.
- The gate of the restarted branch's last commit had one failure under load
  (`a_referenced_member_is_looked_up_once`); that test is gone here.
