# Report: the engine restart, round 3 (#2)

**Branch:** `claude/fsyacc-engine-error-places-2`, one commit `1ad0ce6d` on `main` at `d609041d`.
It starts from `b1a066f6`, the parent of `refs/reviews/claude/fsyacc-engine-error-places-2/2`, and
keeps both credit lines. Every check below passed on `1ad0ce6d`, with the grid base in its own
target directory. Rounds 2 and 1 follow below.

## 1. Places in the order they're reported

Nothing is sorted any more.
- **Results:** the corpus, the grids and the deletion sweep came out exactly as before.
- **Order without a directive:** I found no file where F# reports in a different order without a
  directive. Every difference still listed has a reason recorded:
  - the corpus has none;
  - the grids have none;
  - the deletion sweep's 6 are the raising actions;
  - its 11 not-compared files all hold `# line` directives.
- **New test:** your source, `# 4 "a.fs"⏎let x = )⏎# 2 "a.fs"⏎let y = )`, is in
  `a_line_directive_leaves_the_places_not_compared`. Its line reads
  `fsharp[4:8-4:9 2:8-2:9] engine[2:8-2:9 4:8-4:9]`, not compared.

## 2. fcs-dump's own script rule

The rule is `common::is_fcs_script_path`: .NET's `GetExtension` (from the last `.` of the file
name), lower-cased, equal to `.fsx` or `.fsscript`.
- **Used by:** the record check, and `parser_corpus_diff`'s `is_script_path`, which now delegates
  to it.
- **Held to fcs-dump:** `terminals_are_read_under_the_files_symbols` asserts it on every name it
  tries (`a.fs`, `a.fsi`, `.fs`, `a.fsx`, `A.FSX`, `.fsx`, `a.fsscript`, `.fsscript`), against
  what fcs-dump itself does with each.

## 3. The boundaries row, and the hostile sources graded

- **The row:** `boundaries.tsv` has `crates/cst/tests/all/fsyacc_engine.rs	draws	fsyacc_engine_source=source`.
- **The sweep,** `the_grading_holds_over_hostile_source`, grades every text:
  - three fixed sources, under every mutation of the alphabet;
  - 256 generated sources of broken declarations;
  - each run through `grade` against F#.
- **It's cheap:** about 3 s.
- **What fails:** a text that differs fails the sweep, naming it.
- **What's listed:** the census manifest records only which dimensions were reached. So every text
  that isn't simply agreed (not compared, F# stopped, no verdict) is listed by its text in
  `fsyacc_hostile.txt`. There are 6, all not compared, each with a line directive.
- **One adjustment:** the generated pass first missed the byte-order-mark dimension, because the
  library's sampling is deterministic. I changed the generator's length range from `0..16` to
  `1..12`, and it reaches every dimension.

## The audit: could this test pass while the engine and F# disagree?

I went through `fsyacc_engine.rs` and the sweeps that call it, item by item:

1. **The record is for another file, or the other kind of file.** It panics. Each of the five
   record checks, taken out once, fails `the_record_is_checked_before_grading` (round 2).
2. **The two sides read different files' worth of terminals.**
   - The script rule is now fcs-dump's own (2 above).
   - The language version: the terminals are asked for at `LanguageVersion::DEFAULT`, and
     `ast-batch` uses FCS's default. `language_features.rs` holds `DEFAULT` to FCS's
     `defaultVersion`, and fails if it moves.
3. **The places agree as sets but not in order.** Closed: they're compared in order (1 above).
4. **A place F# reports twice, the engine once.** Compared as lists, so it shows.
5. **A syntax error placed on the wrong terminal.** The countdown copy's place is held by the
   mutation that moved it to the first terminal, which the deletion sweep catches.
   `four_inputs` pins a place exactly.
6. **FS0010 taken from the wrong diagnostics.** Only number 10, at any severity. F# makes FS0010
   in one place only (`SyntaxError`).
7. **F# stops and the engine goes on.** Read from F#'s record (FS0192 or FS0193), never
   predicted, and listed as `fsharp-stopped(…) engine-…`.
   - I checked that no action raises an F# `Error`, which would carry another number.
   - So a parse that stops always shows as 192 or 193. A crash of fcs-dump is its own error,
     listed as no verdict.
8. **The engine throws where F# finished.** Listed as `differs end`. Two engine-end mutations
   fail the corpus.
9. **The not-compared class hides a real difference.** Only where the counts are equal and the
   file holds a `#` or isn't UTF-8. Every such file is listed with both lists of places.
   `a_moved_place_is_not_compared_only_beside_a_hash` holds the `#` condition.
   - Remaining: a real difference in a file with a `#` lands here, listed rather than failing.
     The module doc says so.
10. **No verdict passes unseen.** Every such file is listed.
11. **The step limit passes as agreement.** It panics, and the test checks the message.
12. **A whole grading sees too little.**
    - The grids grade every cell.
    - The corpus grades every implementation file, UTF-8 or not, and pins the count.
    - The deletion sweep pins its count of cases.
    - The hostile sweep fails on any difference and lists the rest.
13. **A difference in a hostile text is excused.** It can't be: `Differs` fails that sweep, and
    every other outcome is listed (3 above).
14. **What no grading sees:**
    - the end-of-file countdown's 20 copies, and the pop's threshold of 10, stated at both
      constants and in the module doc;
    - signature files and the other start symbols;
    - every language version but the default.

I found nothing else of this kind.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

```
cargo fmt --check                                                     ok
cargo clippy --workspace --all-targets --all-features -- -D warnings  ok
cargo clippy -p borzoi-cst --lib -- -D warnings                       ok
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst   ok
the same, featureless                                                 ok
cargo test -p borzoi-cst --all-features (1369 unit, 4246 integration) ok
bash tools/ci/corpus-sweeps.sh cst                                    ok
tools/cst-grid-base.sh d609041d (own target directory)                ok (10 bases written, reverted)
```

---

# Report: the engine restart, round 2 (#2)

**Branch:** `claude/fsyacc-engine-error-places-2`, one commit `beff9598` on `main` at `c914fea7`.
It starts from `5638047c`, the parent of `refs/reviews/claude/fsyacc-engine-error-places-2/1`, and
keeps both credit lines. Round 1's report follows below.

## Findings 1 and 2: no directive is recognised

As you suggested, `may_have_line_directive` is gone, and the places are compared first.

| Case | Result |
|---|---|
| places equal | **agree**, directive or not |
| places differ, counts equal, and the bytes hold a `#` anywhere or aren't UTF-8 | **`not-compared: may hold a line directive fsharp[…] engine[…]`**, with both lists (`Graded::NotCompared`) |
| anything else whose places differ | **differs** |

The module doc and the message say that a file whose places really differ can land in the
not-compared class, and that it's listed, not passed.

**New counts:**

| Grading | not-compared | differs | agree |
|---|---|---|---|
| corpus | 0 (round 1 declined 1) | 0 | `prim-types.fs` now agrees, places and all |
| grids | 0 | 0 | every cell |
| deletion sweep | **11** (round 1 declined 95) | 6, unchanged | the rest |

The 11 not-compared deletion cases all come from generated files with `# line` directives:
- 4 in `fslexlex.fs`;
- 5 in `fsyaccpars.fs`;
- 2 in `pathmap.fs`.

In every one, the two lists differ by a constant line offset.

**Test `a_line_directive_leaves_the_places_not_compared`:**
- Each of these leaves a file with a stray `)` not compared, with the engine's place 2:8–2:9 in the
  text:
  - `# 1 "a.fs"`, `#line 3`;
  - **`#42 "x.fs"`**, with no blank after the `#`;
  - `# 7 "b.fs"` after other text on its line;
  - the first again as **UTF-16 with a BOM**.
- `# 2` on line 1, which moves nothing, agrees, and so does a directive in a file with no syntax
  error.
- Round 1's test used `# 2` after `let a = 1`: that also moves nothing, so it had passed only
  because the old rule matched it. This one uses `# 7`.

## Finding 3: the panic tests, and each check taken out once

- **The records:** the two wrong-record cases now carry `Diagnostics: []` and a parse status, so
  each would grade if its check were missing. A new `panic_message` helper checks the message:
  "path did not match" and "script classification did not match". The same record for the right
  file agrees.
- **The step-limit test** now checks its message too ("steps over" and the path).
- **A new test,** `a_moved_place_is_not_compared_only_beside_a_hash`, came out of the run below.
  `let x = )` against a written F# record, whose one FS0010 is elsewhere, differs; with a `#` in a
  comment it isn't compared. No real file moves a place without a directive, so the `#` check
  needed a written record.

**Each check, taken out once, fails a test:**

| Check taken out | Test that fails |
|---|---|
| record's path | `the_record_is_checked_before_grading` |
| script classification | `the_record_is_checked_before_grading` |
| fcs-dump's own error | `the_record_is_checked_before_grading` |
| parse status | `the_record_is_checked_before_grading` |
| unreadable record | `the_record_is_checked_before_grading` |
| the step limit's panic | `running_out_of_steps_is_no_verdict` |
| the not-compared class | `a_line_directive_leaves_the_places_not_compared` |
| its need of a `#` | `a_moved_place_is_not_compared_only_beside_a_hash` |

Removing the `#` check first survived, and the new test is the fix.

## A mistake of mine in the gate, found and undone

The gate's first test run failed `syntax_wire::locks::a_schema_has_a_place_for_every_line_of_its_lock`
(395 against 381). A rerun then failed eight lib tests over hostile sources, each looking for a
manifest under `/tmp/nix-shell…/base/…`.

**The cause was me.** `tools/cst-grid-base.sh` builds its copy of `main` in its own
`target/grid-base`, unless `CARGO_TARGET_DIR` is set. I had set it to the shared target in every
round, so the base copy's build overwrote this checkout's artifacts.

**The fix:**
- I ran `cargo clean` on the five crates both builds share;
- I reran the whole cst suite: 1369 unit and 4242 integration tests, all ok;
- I reran `corpus-sweeps.sh cst`: ok;
- from now on the grid base gets its own target directory.

Earlier rounds' greens came from runs that may have shared the same state. This round's checks are
from the clean reruns.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

```
cargo fmt --check                                                     ok
cargo clippy --workspace --all-targets --all-features -- -D warnings  ok
cargo clippy -p borzoi-cst --lib -- -D warnings                       ok
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst   ok
the same, featureless                                                 ok
cargo test -p borzoi-cst --all-features (after the clean: 1369 unit, 4242 integration)   ok
bash tools/ci/corpus-sweeps.sh cst (after the clean)                  ok
tools/cst-grid-base.sh c914fea7                                       ok (9 bases written, reverted)
```

## 2e

`claude/fsyacc-units-2e` is now `f0054555` locally, on `beff9598`. Its gate is next, then the push.
Its count on round 1 of the restart (the units code is unchanged since):
- 6 of 724 rejected files differ: 0.83%, under the 1% limit;
- all 14,330 grid cells agree;
- with the namespace rule or the `error EOF` rule taken out, the limit fails (38 and 28 files).

---

# Report: the engine restart, graded on where it reports syntax errors (#2)

**Branch:** `claude/fsyacc-engine-error-places-2`, one commit `887636a7` on `origin/main` at
`62ba4c1f`. It starts from `007dac6a` (`claude/parked-fsyacc-engine-port`) and keeps its two
credit lines and the `.gitattributes` rows. Every check below passed on `887636a7`.

## The claim, as you wrote it

The engine makes the moves that FsYacc's `interpret` makes when every grammar action returns a
value. It runs no action, and doesn't say whether F# rejects a file. Over the corpus, the three
grids and a sweep of edited corpus files, it reports syntax errors at exactly the places where F#
reports FS0010, and ends as F#'s parse ends. Any file that differs is listed.

## Deleted

| From | What |
|---|---|
| `verdict.rs` | the whole file |
| `fsyacc_engine.rs` | `REPORTERS`, `Classified`, `is_recover_like`, `code_of`, `calls`, `classify`, `render`, the old `Graded`, and their tests |
| `engine.rs` | `Rejection`, `rejections`, `no_claim`, `uncertain_from`, `mark_uncertain`, `Kind`, `reports`, `is_recover_like`, `Event::Raise`, and the match on what an action reports |
| `common/pars_fsy.rs` | the whole file: nothing else needed it |
| `fsyacc_tables.rs` | the move out of it, so it's `main`'s again |

## Kept and added

**Kept:** the loop, `Event`, `STEP_LIMIT` with its panic, `fcs_terminal_tags_at`, the `#if` test,
the step-limit test, and `four_inputs`, restated as places.

**New in the engine:**
- **`Run { events, end }`**, with `End::Accepted` or `End::Threw(&'static str)`. The message is
  FsYacc's own `failwith` ("shift on end of input!", "empty symbol stack", "parse error", "parse
  error: unexpected end of file"), which F# reports as FS0192.
- **`Event::Error { input: usize }`:** always the terminal F#'s lexer buffer holds when
  `parse_error_rich` runs. That's the lookahead, or for a countdown copy, the input's last
  terminal.

**FS0010 is a closed oracle.** Only `parse_error_rich` makes `SyntaxError`, which is FS0010, at
`LexBuffer.LexemeRange`.

## The grading (`fsyacc_engine::grade`), in order

1. **`BatchMeta` checks first** (round five's other finding), reusing `parser_corpus_diff`'s
   struct:
   - a record for another path, or for the other kind of file, panics;
   - fcs-dump's own error, a record that doesn't read, and one with no parse status are each
     listed as such.
2. **F# stopped:** if F#'s record has FS0192 or FS0193, the file is listed as
   `fsharp-stopped(FS019x) engine-accepted|engine-threw(…)`, read from F#'s record, and nothing
   is compared.
   - I checked F#'s mapping (`CompilerDiagnostics.fs`): `Failure` → 192, any other exception →
     193.
   - No action in pars.fsy or ParseHelpers.fs raises an F# `Error`, which would carry its own
     number. The one `raise` there is `RecoverableParseError`.
3. **End:** an engine that threw, where F#'s parse finished, is listed as
   `differs end engine-threw(…) fsharp-finished`.
4. **Places:** the engine's syntax-error places (the terminals' own ranges from fcs-dump, in
   line/column) must equal F#'s FS0010 ranges as multisets. This uses no byte offsets, so non-UTF-8
   files are graded too.
   - **`#line` (your point 3):** F# applies `#line` when it reports a diagnostic
     (`ApplyLineDirectives`, `CompilerDiagnostics.fs:2195`). Lexer and terminal positions stay
     physical.
   - I decline rather than undo, and only where I must. A directive moves places but not how many
     there are, so a file is declined only when it may hold a directive and both sides report the
     same number of syntax errors, and some.
   - "May hold a directive" means a `#`, an optional `line`, blanks and a digit, anywhere in the
     file. That covers your mid-line `# 1`, and over-matches in strings and comments.
   - So the corpus declines one file (`prim-types.fs`).
   - A differing file is listed with both place lists and F#'s other error numbers, as a lead.

## Results

| Grading | Graded | Differ | F# stopped | Declined | fcs-error |
|---|---|---|---|---|---|
| grids (operand-less-yield, unclosed-begin, bracket-leftovers, every cell) | all | **0** | 0 | 0 | 0 |
| corpus, every implementation file | 6,397 (F# reports FS0010 in **434**) | **0** | 0 | 1 | 2 |
| deletion sweep (new) | 15,403 edited files | **6** | 0 | 95 | 0 |

- **The grids:** `fsyacc_grids.txt` is empty.
- **The corpus:** `fsyacc_corpus.txt` is the count plus `prim-types.fs` (declined) and
  `ComparersRegression.fs` and `LargeSequential-maxtested.fs` (fcs-dump's own error).

**The deletion sweep (your point 5)** is `recovery_sweep::fsyacc_engine_under_deletion`. It runs
in the existing `recovery` step, whose estimate is now ~5.5 min.
- **What it grades:** one implementation file in 3 that our parser reads cleanly, with 8 token
  deletions and one member-name deletion each, using `recovery_sweep`'s own deterministic draws.
- **Its row:** it lives in `recovery_sweep.rs`, which already has a boundaries row. I didn't add a
  new one.

**All 6 differences come after an action that raises `RecoverableParseError`.** In each, the
engine reports one more syntax error than F#:

| File | F# also reports | From |
|---|---|---|
| `CompilerGeneratedNameMapState.fs` | FS0613 | `raiseParseErrorAt` in pars.fsy |
| `collections.fs` | FS0613, FS3565, FS3567 | `raiseParseErrorAt` in pars.fsy |
| `Typed LetBang 02.fs` | FS0604, FS0609 | `raiseParseErrorAt` (FS0609) |
| `Typed LetBang AndBang 06.fs` | FS0604, FS0609 | `raiseParseErrorAt` (FS0609) |
| `Typed LetBang AndBang 13.fs` | FS0604, FS0609 | `raiseParseErrorAt` (FS0609) |
| `SynExprObjExprContainsTheRangeOfWithKeyword.fs` | FS0058, FS0554, FS0583 | `mkSynMemberDefnGetSet`'s `raiseParseErrorAt` (FS0554) |

Where an action raises, `interpret` pops to an error state and the engine doesn't. These are
listed, as you said, not excused.

## Mutations (your point 1)

Each was run against the grids, the corpus and the deletion sweep:

| Mutation | Caught by |
|---|---|
| no end-of-file pop | corpus |
| 2 suppression tokens after an error, not 3 | corpus |
| a shift that leaves the suppression count | grids, corpus |
| popping for `error` without asking the next state to shift the token | deletion sweep |
| a countdown copy's syntax error placed at the first terminal | deletion sweep |
| a discard that doesn't reset the suppression count | deletion sweep |
| **19 end-of-file copies instead of 20** | **nothing** |
| **a threshold of 5 instead of 10 for the end-of-file pop** | **nothing** |

**The corpus and the grids (places and end) caught 3 of the 8 before the sweep existed. With the
sweep, 6 are caught.** The two that survive are stated in the text, as you asked:
- at both constants in `engine.rs`;
- in `fsyacc_engine.rs`'s module doc;
- in the commit message.

The no-end-of-file-pop break was caught by the corpus. I didn't break it down further, so I can't
say whether that was by place or by end.

## Tests (group `fsyacc_engine`)

- **`four_inputs`:**
  - `let x = 1`: no syntax error;
  - `let x = )`: one, at 1:8–1:9;
  - `let x = (`: none, though F# rejects it, with FS0583 from an action;
  - `yield`: none;
  - all four agree with F#.
- **`a_conditional_error_is_read_under_the_files_symbols`:** a syntax error in exactly the two
  files whose symbol is the file kind's, and agreement in all four.
- **`running_out_of_steps_is_no_verdict`:** a limit of 3 panics, naming the file.
- **`where_fsharp_stops_nothing_is_compared`:** these are listed as F# stopped:
  - `open A. .` (FS0193);
  - `type T() =⏎  inherit A. .` (FS0193);
  - inline IL that is no type (FS0192).
- **`a_line_directive_declines_the_places`:**
  - `# 1 "a.fs"`, `#line 3` and a mid-line `# 2 "b.fs"` decline a file with a syntax error;
  - a directive file with none is graded;
  - so is one whose `#`s start no directive.
- **`the_record_is_checked_before_grading`:**
  - a wrong path or a wrong kind panics;
  - an error, an unreadable record and a missing status are no verdict.
- **`engine_over_the_recovery_grids`**, plus the ignored corpus and deletion sweeps.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

```
cargo fmt --check                                                     ok
cargo clippy --workspace --all-targets --all-features -- -D warnings  ok
cargo clippy -p borzoi-cst --lib -- -D warnings                       ok
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst   ok
the same, featureless                                                 ok
cargo test -p borzoi-cst --all-features (whole suite: 1369 unit, 4238 integration)   ok
bash tools/ci/corpus-sweeps.sh cst                                    ok
tools/cst-grid-base.sh 62ba4c1f                                       ok (9 bases written, reverted)
```

## 2e

`claude/fsyacc-units-2e` is rebased onto `887636a7` locally (`78fa395b`):
- its `uncertain` label and `Event::Raise` arm are gone;
- every difference now counts against the 1% limit.

I haven't built or run it yet. That's next, and if the count goes over 1% I'll stop and tell you,
without raising the limit. It isn't pushed: the remote still has `52541897`.
