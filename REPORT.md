# 1473t round 2: a file's modification time is a read of its own

Branch `claude/newer-than-read-1473t`, commit
`2c3c23f541ace24e8c2106b5924d11850c9bcdf7`. It is one commit on `8b90ee6`,
today's `origin/main`.

It replaces f7accc485, the coordinator's rebase of my `889b3d3`. Round 1
reviewed f7accc485 (`refs/reviews/claude/newer-than-read-1473t/1`). Both
credit lines are kept. The branch was force-pushed with `--force-with-lease`,
because its history changes.

## The shape: one path in each read

As the coordinator asked, the two-path `NewerThan { than, answer }` is gone.
In its place are two reads, each of one path:

- **`Observation::ModifiedAt(Result<i128, Failure>)`**, from
  `observed::modified_at(observer, path)`. It reads the file's mtime in ns
  since the epoch, the unit of `FileStamp.mtime_ns`, followed through
  symlinks.
- **`Observation::ModifiedAfter { instant: i128, answer: Result<bool, Failure> }`**,
  from `observed::modified_after(observer, path, instant)`. It reads whether
  the file's mtime is strictly after `instant`.

How the pieces treat them:

- **Cost.** Each costs one `stat`, both in `Observer::record` and in
  `reuse::one_query_per_read`.
- **Memo.** Each has its own memo:
  - `modified_at` is keyed by the path's raw `OsString`;
  - `modified_after` is keyed by `(path, instant)`.
- **`read_checks`.** Both are no fact, so they are asked again in every
  generation, at one `stat` each and no open. `deciders` gives `None` for
  both. Neither enters `EnvChecks::stamped`.

**One path works for 1473s.** The library's time is read once, with
`modified_at` on the DLL. That instant is then the `instant` of
`modified_after` on each recorded source. So a library costs one `stat` per
recorded source and one for the DLL, where `NewerThan` cost two per source.
The 1473s commit on top of this one, `claude/stale-saved-libraries-1473s`,
uses exactly this.

## The seven round-1 findings

| # | Finding | How it is resolved | Held by |
|---|---|---|---|
| 1 | P2: `than` kept as a `PathBuf`, so `b` and `b/` were the same read | By construction: no second path is stored. `Read::key` already keeps the raw `as_os_str` spelling of `path`, and both memos key on the raw `OsString` | `observed::tests::a_time_read_keeps_its_paths_spelling`: `d` and `d/` give 4 reads, and the counts equal `one_query_per_read`. After `d` is replaced by a file, `first_stale` is `Some` |
| 2 | P2: no memo | Each read has a memo (`Memo::modified_at`, `Memo::modified_after`) | `every_sequence_of_queries_asks_each_once`, with `Query` extended by `ModifiedAt`, `ModifiedAfterEpoch` and `ModifiedAfterSecond`. The mutation that drops the memo is caught |
| 3 | P2: the sweep's `names()` touched only `path` | By construction: each read has one path, which `names()` already covers | `a_time_and_a_comparison_with_it_are_moved_and_put_back`, which checks `imprecise == 0` |
| 4 | P2: a missing second operand was never created | By construction: there is no second operand. `CreateAbsent` now includes `ModifiedAt(Err)` and `ModifiedAfter { answer: Err }` | `a_time_read_of_a_missing_file_meets_its_creation`: it checks that `moved(CreateAbsent) >= 1` and `imprecise == 0`. Dropping the time reads from the rule is caught |
| 5 | P2: a retime that failed was undone anyway, which panicked | `apply` pushes `Prior::Time(was)` only after `set_modified` succeeds | `a_file_that_cannot_be_retimed_is_skipped`: the file is 0o444, so `apply` is `Err` with no prior, and its time is kept. Pushing the prior before the set is caught |
| 6 | P3: no retime when the first operand is outside the root | By construction: there is one operand, and the per-path root and symlink rule applies to it alone | Covered by the per-read retime of the tests above |
| 7 | P3: wrong stat count when the first operand is missing | Each read is one `stat`, whatever the answer | `every_sequence_of_queries_asks_each_once` (the counts equal `one_query_per_read`) and the `read_checks` `ask` count |

How the retime is chosen (`retime` in `soundness.rs`):

- For `ModifiedAt(Ok(t))`, the file is set to t + 1s.
- For `ModifiedAfter { instant, answer: Ok(after) }`:
  - if `after` holds, the file is set to `instant`;
  - otherwise it is set to `instant` + 1s.
- A negative time is skipped.

Each retime turns the answer over.

**On "tests that fail on f7accc485".** The new tests name
`modified_at`/`modified_after`, which do not exist on f7accc485, so they
cannot be run there. For the two findings that are not settled by the shape
(the memo, #2, and the undo, #5), the mutation table below reintroduces each
defect into this commit. The test then fails.

## Conflicts

None. The commit was cut from `8b90ee6` directly.

## Commands and results

All were run through `nix develop --command`, with tests under
`setpriv --bounding-set=-dac_override,-dac_read_search`. The worktree had its
own `CARGO_TARGET_DIR`.

| Command | Result |
|---|---|
| `cargo test -p borzoi-msbuild --lib observed` | 26 passed |
| `cargo test -p borzoi --lib read_checks` | 42 passed |
| `cargo fmt` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean after two fixes: a `type_complexity` (the `TimeAnswers` alias), and a missing `Failure` import (now qualified) |
| `cargo clippy -p borzoi-msbuild --lib -- -D warnings` (featureless) | clean |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-msbuild --no-deps --document-private-items` (featureless) | clean |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items` | clean |
| `cargo test --workspace --no-fail-fast` | **stopped at the 2-hour background limit**, while running `borzoi-sema`'s `tests/all`. Every binary before that passed, with 0 failed. That covers every binary of `borzoi`, `assembly`, `astgen`, `corpus-diff`, `cst`, `msbuild`, `nuget`, `oracle-harness` and `print`, and `sema`'s lib |
| `cargo test -p borzoi-sema --test all` (the rest of that run) | exit 0: 1924 passed, 0 failed |
| `cargo test -p borzoi-spawn -p borzoi-stats -p borzoi-verdict` | exit 0: 12 binaries, 102 passed, 0 failed |
| `cargo test --workspace --doc` | exit 0: 19 passed, 0 failed |
| `bash tools/ci/corpus-sweeps.sh msbuild lsp` | exit 0, every step ok |

**Not run: `tools/ci/project-corpus-gate.sh`.** Nothing in this commit reads
the new reads outside tests, so it cannot move what the LSP answers. The 1473s
commit on top of it uses them and runs the gate.

## Mutations

| Mutation | Caught by |
|---|---|
| `modified_at`/`modified_after` skip the memo (finding 2) | `every_sequence_of_queries_asks_each_once` |
| `Prior::Time` pushed before `set_modified` (finding 5) | `a_file_that_cannot_be_retimed_is_skipped` |
| the time reads removed from the `CreateAbsent` rule (finding 4) | `a_time_read_of_a_missing_file_meets_its_creation` |

Each was reverted, and the revert was checked by diff.

## Not checked, and for a reviewer

- **A pre-existing limit, found by reading the code, not run.** The sweep's
  `Rewrite` of a read-only file can still panic in restore, because the write
  fails. That is the same family as finding 5, but for content rather than
  time, and it predates this change. I did not fix it here, so as not to widen
  the commit.
- **Times before 1970.** A negative `i128` time is never retimed by the sweep,
  so the sweep does not exercise such a file. Reads of one are still recorded
  and asked again.
- **Strictness.** `ModifiedAfter` is strict (`>`). A file saved within the
  filesystem's time granularity of the build therefore reads as not after it.
  That matters only in 1473s, and its report covers it.
