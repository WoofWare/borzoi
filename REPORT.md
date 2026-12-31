# #1254 step 4: go-to-definition over every symbol set (restart)

Branch: `claude/definition-alone-over-symbol-sets-1254`, one commit (3af835dc),
on step 3 (`claude/find-the-symbol-sets-1254`, c8fffe5d; not on main yet). Round
1's findings are fixed; ready for round 2. This restarts the parked
`claude/parked-definition-over-symbol-sets-1254` (55c6faff), which took 5 Codex
rounds, as round 1, following the independent review's verdict (definition
alone).

## What it does

It's the verdict's sketch, checked:

- **Definition** (`handlers/definition.rs`, `definition_over_symbol_sets`).
  Where the project's own fold is refused and its refusal records that every
  set is tried, each set is located and folded in turn. The loop stops with no
  answer at the first set that can't be folded, has the cursor in code its
  `#if` skips (`LocatedFile::reads`), had references fail for a moment, or
  declines or differs.
- **Hover** answers nothing over the sets. Where the sets are tried, it no
  longer says "No definition available". It reads the refusal the project's own
  fold recorded, without folding again.
- **The message** gets one sentence: hover and find-references don't see other
  files, and go-to-definition does only where every way the build may define
  the `#if` names gives the same answer.
- **Gone from the parked version:** `handlers/symbol_sets.rs`, hover over the
  sets and "Depends on the build's `#if` symbols", `RequestEnv`, and the
  verdict's phrases and `version_doubted`.
- About 357 added product lines in `crates/lsp/src` (including unit tests in
  those files), against about 720 before.

## What I checked in the sketch, and changed

1. **The transient-failure rule had no test.** Now it does, with a test-only
   switch in `semantic.rs` (`fail_next_resolutions`) that marks the next
   reference resolution retryable, as a timed-out restore does.
   `a_set_whose_references_failed_transiently_answers_on_the_next_request`:
   the first request answers nothing and the next answers `A.a`. Undo check:
   without the rule the first request answers, and the test fails.
2. **The skipped-code check.** The split path (`A.` then `a` in both branches)
   didn't need it to pass "equals the told server". At the `a` that
   `NET8_0 = false` skips, the server told `false` also answers: its definition
   range for the path `A.a` covers the skipped lines and the directives. (The
   hunt saw the same for a tuple's hover.) So it can't catch an answer in
   skipped code. The fixed cases now also assert, directly, that no definition
   is given on a line one assignment skips. Undo check: without the check,
   `a_path_split_by_an_if_is_answered_where_every_set_reads_it` fails at 4:0.
   The told server's own answer there is an older quirk, not this step's.
3. **The fixed cases** (`symbol_sets_answers`). Both are held at every
   character, end of line included, against servers told each value of
   `NET8_0`:
   - the split path, in both forms (`A.` / `a`, and `A` / `.a`);
   - round 5's repeated module (`module B` in two files), and a twin module.
   
   Hover is also held never to say "No definition available" where definition
   answers. Undo check: with hover's silence off, the repeated module fails.
4. **The generated test** is held to the claim alone: a definition given is
   the told server's, and hover never says there is none where definition
   answers. It no longer compares hovers. 31 projects refused, 48 definitions
   given over the sets, 170 declines.
5. The `expect(dead_code)` in `semantic/symbol_sets.rs` is gone, and one call
   in the eviction test was fixed to the sketch's `resolved_prefix_in(&FoldKey, …)`.
6. **The plan.** Step 4 is definition alone. Hover over the sets is step 4c,
   after the grading step 4b: "the hover every world gives, or none", with
   "found, but nothing to describe" as a case of its own.

## Codex round 1

Three findings, all fixed in 3af835dc.

1. **Declined over the sets fell back to the single file.**
   `definition_over_symbol_sets` now returns the handler's own three results:
   - **the location**, where every set gives the same one;
   - **no answer and no fallback**, where a set declines, gives another
     location, or skips the cursor's code (a told server would give none);
   - **the fallback**, where the sets aren't tried, the file is a signature
     item, or a set can't be read (refused for another reason, or its
     references failed for a moment) and nothing declined.

   The new fixed case, `where_the_sets_differ_no_single_file_answer_is_given`,
   is the reviewer's shape: a module only one set has, beside a local module of
   the same path. **It passes with the old fallback too.** I tried four shapes,
   and the single-file analysis answered nowhere that a told server disagreed.
   It declines every name after an `open` it can't resolve alone, and nothing
   from an earlier file can reach a local declared before its use without one.
   So the fix is right by construction, but I have no input it changes.
2. **`tries_symbol_sets` asked only the project.** Hover now also asks whether
   the first Compile item naming the file is an implementation file, the same
   check definition makes, using one shared `first_item_named`. Test:
   `hover_explains_where_definition_tries_no_set` checks a `.fsi`, an
   implementation file and a file beside the project that it doesn't compile.
   Only the implementation file stays silent. Undo check: asking only the
   project fails it.
3. **`with_assumed_symbols` after evaluation.** It now panics unless no project
   has been found or evaluated, as `with_ownership_ceiling` does. A
   `should_panic` unit test checks it.

### What finding 1 costs on real projects

Main's answers came from a probe of the step 3 build (main plus step 3, which
changes no answer), at every identifier of every Compile item. This branch's
answers came from the same probe on 3af835dc, beside servers told each
assignment. All runs used a real SDK and restored projects.

| project | names | served over sets? | positions | main | this branch | lost | gained |
|---|---|---|---|---|---|---|---|
| Elmish (`netstandard/Elmish.fsproj`) | `NETSTANDARD2_0`, `NET8_0_OR_GREATER` | no: `DefineConstants` untrusted (`DecidedSymbols::Only`) | 2,802 | 520 | 520 | 0 | 0 |
| FSharp.Control.AsyncSeq | `NETSTANDARD`, `NET` | yes | 20,845 | 0 | 5,941 | 0 | 5,941 |
| Farkle's calculator sample | `NULLABLE` | no: `Only`, as Elmish | (not run) | | | | |

- **No right answer is lost.** Elmish isn't served over its sets, so it
  answers as main does. On AsyncSeq, main answers nothing: both files read the
  names, so the single-file analysis declines them both. Each of this branch's
  5,941 answers equals the answer of every told server, and 1,169 of them
  point into the other file.
- **Lost answers are possible only in a file that reads no undecided name, in
  a project served over its sets, at a name where the sets disagree.** Neither
  project had one.
- **Most of these projects aren't served over their sets yet.** Two of the
  three are `DecidedSymbols::Only` under a real SDK: the evaluation doesn't
  trust their `DefineConstants`. The count of 71 read `DefineConstants` from
  MSBuild itself, so it overstates what step 4 serves; the rest wait for
  step 7. Aether, FSharp.Data, TypeShape, Fantomas and Equinox wouldn't
  restore here (Paket, fetched sources, an incompatible package), so I
  couldn't add a third project served over its sets.

## The fresh review

A fresh subagent was given the commit, the verdict and the issue, but not my
reasoning. It found **no defect**.
- **Hand-written shapes:** 20 shapes and 5 edit sequences on one long-lived
  server, 4,102 positions, 298 definitions given. It covered paths split in
  three ways, declarations only some sets have, conditional `[<AutoOpen>]` and
  `[<RequireQualifiedAccess>]`, `(*` and triple-quoted strings swallowing
  directives, `.fsi` pairs, and `DefineConstants` deciding a name and then not.
- **Generated projects:** 600 cases with a split path in each, 1,991
  definitions over the sets.
- **Results:** 0 definitions that differ from a told server's, 0 in skipped
  code, 0 hovers saying "No definition available" where definition answered.
- It disabled the transient rule, and its test failed: the test is honest.

Concerns from reading, none of them wrong answers:
- **Cost.** It checked whether a set skips the cursor's code only as the loop
  reached that set, after folding the earlier sets. Fixed in ad1678b2: every
  set is checked before any is folded. The undo check still fails without it.
- **Lost explanations.** Where the sets are tried, hover no longer explains a
  missing definition, also in a `.fsi` file or at a position where the sets
  decline. The verdict accepted this.
- **The single-file fallback** still answers where the sets decline, but only in
  files that read no undecided name. Probed, no violation.
- **The env's name table** doesn't grow per set: 508 to 512 entries over 16
  sets.

## SDK searches in a cold request

Item 5 of your message. A project with no recorded SDK root and 5 names (32
sets), two files, a release build, a real SDK under `nix develop`, one cold
definition request:
- **32 searches, together 18.9 ms**, of a 26 ms request. The first took 5.4 ms
  and the others 0.43 ms on average (at most 1.4 ms).
- A warm request makes none and takes 0.4 ms.

Looking at the env first needs a request-wide env, which the verdict removed,
so it isn't a few lines. I left it.

## Tests

- `symbol_sets_answers`: the generated test, the split path, and the repeated
  module.
- `symbol_sets_states`: a server that was edited, interrupted or asked twice
  answers definition, hover and the message as a fresh one does. An
  interrupted request must stop exactly at the checkpoint it was cancelled at
  (`seen == at`) or finish before reaching it. 7 requests stopped at their
  checkpoint.
- `symbol_sets_counts`: a second set builds no env, and parses only the files
  that read a name it changes.
- `symbol_sets_fcs` (`corpus-diff`): every definition over the sets equals
  FCS's under the real defines.
- The unit test for the transient rule.

## Checks

- Passed on 3af835dc: `cargo fmt --check`; `cargo clippy --workspace
  --all-targets --all-features -D warnings`; strict rustdoc for `borzoi`; the
  five `symbol_sets_*` integration tests; the `symbol_sets`,
  `project_deferral` and `file_folds` unit tests, and the new one; and the undo
  checks above.
- Running on 3af835dc: the whole of `cargo test -p borzoi`,
  `-p borzoi-corpus-diff` and `-p borzoi-oracle-harness`, and the `lsp` sweeps.
  I'll add the results.
- Step 3's full gate passed on c8fffe5d: formatting, Clippy, rustdoc, every
  test of `borzoi`, `borzoi-cst` and `borzoi-oracle-harness`, and the `lsp`
  sweeps.

## The hunt on the parked version

`claude/cloud-report/1254-hunt` (no code branch). Nothing wrong over 49 shapes
and 19,377 positions. It missed the split path, which the parked version's
check already covered.

## Not covered

- Real projects: step 4b.
