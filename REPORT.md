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
