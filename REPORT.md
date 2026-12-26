# 1473t: an order of two files' modification times as a read of its own

Branch `claude/newer-than-read-1473t`, commit
`889b3d34dd6817effc9e18db230328f002f1740b`, one commit on `a6b183f`
(today's `origin/main`). It is the change the coordinator asked for ahead of
1473s round 2 ("if that needs a new kind of read, it's a change of its own
before this one").

## Why a new kind of read

No existing read kind could do the job:

- `Stamp` (`read_stamped_whole`) records the time, but it is confirmed by
  its digest once an event or the racy window makes the time doubtful. A
  rewrite of the same bytes in place therefore leaves the read standing
  while the order of the times has turned. That is 1473s round-1 P1.
- `Identity` holds the device and inode only.
- Nothing else reads times.

## What changes

- **`borzoi-msbuild` `observed`.** A new
  `Observation::NewerThan { than, answer: Result<bool, Failure> }`, and
  `observed::newer_than(observer, path, than)`. It compares the two files'
  mtimes, both followed through symlinks. `answer_now` asks again, and it is
  counted as 2 stats (in `record` and in `reuse::one_query_per_read`).
- **`borzoi` `read_checks`.**
  - It is no fact (`a_fact` is false), so it is asked again in every
    generation: two `stat`s and no open.
  - `deciders` returns no witness for it.
  - `ask` counts 2 stats.
  - `workspace::answered` handles it.
  - It never enters `EnvChecks::stamped`, so no watch event drops an env
    for it.
- **The soundness sweep (`observed/soundness.rs`).**
  - `Edit::Retime`, with `Why::Retime`, turns each recorded order inside the
    root over: the newer side is given the other's time, or the older side
    that time + 1s. `than` is moved too, where it is inside the root.
  - `Prior::File` now carries the mtime, and a restore puts it back, so a
    restore never leaves an order stale. `Prior::Time` restores a retime.
  - `CreateAbsent` includes an absent `NewerThan`.
- **Docs.** `docs/incremental-lsp-plan.md` gains the section "Follow-up: an
  order of two files' times is a read of its own".

## Conflicts

None. The commit was cut from `a6b183f` directly.

## Commands and results

All were run through `nix develop --command`, with tests under
`setpriv --bounding-set=-dac_override,-dac_read_search`. The worktree had its
own `CARGO_TARGET_DIR`.

| Command | Result |
|---|---|
| `cargo test -p borzoi-msbuild --lib observed::soundness` | 3 passed |
| `cargo test -p borzoi --lib read_checks::content_tests::an_order` | passed |
| `cargo fmt` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean, after replacing a banned `OpenOptions::open` with `host_fs::open_for_writing` |
| `cargo clippy -p borzoi-msbuild --lib -- -D warnings` (featureless) | clean |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-msbuild --no-deps --document-private-items` (featureless) | clean |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items` | clean |
| `cargo test --workspace --no-fail-fast`, first run | **died, out of disk** (exit 2, 0 MB free). I deleted 305 stale `/tmp/nix-shell.*` dirs and this worktree's 23G `target`, then reran |
| `cargo test --workspace --no-fail-fast`, rerun | exit 0: 50 binaries, 13881 passed, 0 failed, 238 ignored |
| `bash tools/ci/corpus-sweeps.sh msbuild lsp` | exit 0, every step ok |

Not run: `tools/ci/project-corpus-gate.sh`. Nothing in this commit reads
`NewerThan` outside tests, so it cannot move what the LSP answers. The 1473s
commit on top of it uses the read and runs the gate.

## Mutations

| Mutation | Caught by |
|---|---|
| `restore` of `Prior::File` without `set_modified` (times not put back) | `an_order_of_times_is_turned_over_and_put_back` |
| `>=` in place of `>` in `newer_now` | `an_order_of_times_is_turned_over_and_put_back` |

Each was reverted, and the revert was checked by grep.

The control test is `an_order_of_times_read_unrecorded_fails_the_sweep`. It
computes over an order compared without recording it, and the sweep must
fail. Note that it fails through the rewrite of the other, unrecorded file,
not through a retime: a retime of the recorded file always stales its
recorded read.

## Not checked, and for the reviewer

- **The sweep has a gap, recorded in the plan.** It does not catch a time
  read unrecorded on a file whose bytes are recorded. Every perturbation of
  that file except a retime also moves its bytes, so the recorded read goes
  stale anyway.
- **Each `NewerThan` costs 2 stats per generation**, and `than` (the DLL in
  1473s) is stat'd again for every source. Batching several reads against
  one `than` was not attempted.
- **Retimes use ±1 s.** A file system with coarser mtimes than that would
  fail to turn the order. It is not one CI or the devshell uses.
