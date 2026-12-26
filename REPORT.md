# Report: 2d round 2, FsYacc's engine (#2)

**Branch:** `claude/fsyacc-engine-2d`, one commit `2ce3bc51` on `36599874` (2cr round 3).

It starts from the parent of `refs/reviews/claude/fsyacc-engine-2d/1`, which is `883f827e`. That's
my f0f2bdb3 with one line of the message corrected. It keeps both credit lines.

## Against round 1, the generated and pinned files change by two lines

```
-    (442, Reports::DependsOnValues { may_raise: false }), // cPrototype: …   (verdict.rs)
+(corpus)	files=6397                                                       (fsyacc_corpus.txt)
```

## P2: non-UTF-8 files were skipped

- **All files graded:** `fsyacc_engine_over_the_corpus` now grades every implementation file,
  UTF-8 or not. The engine needs only the terminals' tags.
- **Tags without spans:** the new `common::fcs_terminal_tags_at(path, lang)` returns the tags
  without reading the source. `fcs_terminals_at`, which maps spans to bytes, is built on the same
  private dump. Nothing asks for a byte span on a file that isn't UTF-8.
- **Count pinned:** `corpus_count_item` writes `files=6397`.
- **No new pins:** the 11 non-UTF-8 files add none. None of them is a file FCS rejects that the
  engine doesn't, and none has a missing FCS verdict.

## P2: the step limit counted as a rejection

- **The engine:** `engine::run(input, start_state, step_limit)` returns
  `Result<Run, StepLimitReached>`.
  - Internally, `interpret` stops with either `Stop::Throws(msg)`, which becomes
    `Rejection::Failed`, or `Stop::StepLimit`, which becomes the `Err`.
  - So the step limit is no verdict and no pin.
- **The harness:** `run_within` / `grade_within` panic with
  `the engine took more than {n} steps over {path}: no verdict`.
- **New test, `running_out_of_steps_is_no_verdict`:** grading `let x = )` (which FCS rejects)
  with a limit of 3 panics, and the message names the file. With the full limit it agrees.
- **Mutation:** reading the step limit as a rejection again fails this test.

**Every way out of `run`, and whose it is:**

| End | In FsYacc's `interpret`? | Now |
|---|---|---|
| accept | yes | accepted |
| `failwith "shift on end of input!"` | yes | rejection (`Failed`) |
| `failwith "empty symbol stack"` (popping a reduction) | yes | rejection |
| `failwith "parse error"` ×2 (popping for `error` empties the stack) | yes | rejection |
| `failwith "parse error: unexpected end of file"` | yes | rejection |
| error event, always-reporting reduction, recover-child guard | the errors FCS reports, which fail the parse | rejection, as before |
| step limit | **no**: FsYacc's loop has no bound | `Err(StepLimitReached)`: no verdict; the harness panics |
| empty state stack at the top of the loop | ends FsYacc's loop, but is unreachable there (see below) | `.expect("a state below every value")` |
| goto with no state | no such end in FsYacc | `.expect` |

- **The empty state stack can't happen:** a state is pushed below every value, and no step pops
  the last one.
- **What changed:** the last two were silent rejections in round 1, and are panics now.
- **So:** the only reachable end that's ours alone is the step limit, and it gives no verdict.

## P3: a word inside a string counted as a call

- **`code_of(action)`** blanks the contents of these, keeping byte offsets:
  - regular, verbatim (`@"…"`) and triple-quoted strings;
  - character literals, so `'"'` doesn't open a string;
  - `//` comments, and nested `(* *)` comments.

  It doesn't handle `(*)`, which pars.fsy's actions don't contain.
- **Callers:** `classify` and `every_reporter_is_called` both read `code_of(action)`.
- **New test, `strings_and_comments_are_not_calls`:**
  - `failwith` in each of those places is no call;
  - one in the code after them is a call, at offsets 24, 18, 7, 17 and 36, computed separately;
  - production 442 reports nothing.
- **Productions that move: only 442** (`cPrototype`, which builds `ident("failwith", …)`). It
  leaves the value-dependent list.
  - Reporting productions go from 373 to 372.
  - The breakdown is 167 that always report (2 raise), 48 that report unless a child is an error
    (1 may raise), and 157 that depend on values (23 may raise). That last group was 158.
- **The 139 corpus files don't move.** No pin listed 442. The manifest's only change is the
  `files=` line.
- **Mutation:** making `code_of` the identity fails both `strings_and_comments_are_not_calls` and
  `verdicts_are_pars_fsy_s`.

## Also

- The stale doc on `engine_over_the_recovery_grids` is fixed.
- `fsyacc_engine::` has 9 tests, and all pass.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

```
cargo fmt --check                                                     ok
cargo clippy --workspace --all-targets --all-features -- -D warnings  ok
cargo clippy -p borzoi-cst --lib -- -D warnings                       ok
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst   ok
the same, featureless                                                 ok
cargo test -p borzoi-cst --all-features (the whole suite)             ok
bash tools/ci/corpus-sweeps.sh cst                                    ok
tools/cst-grid-base.sh 36599874                                       ok (8 bases written, reverted)
```

2e comes next, rebuilt on this commit.
