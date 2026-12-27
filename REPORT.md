# 1473s, round 14: the racy window reaches the DLL-reading workers

Part of #1473. Round fourteen's review (`refs/reviews/.../14`) was on
`ad0e183`.

- Branch: `claude/stale-saved-libraries-1473s`.
- Commit: `7d61e3c`. It is one commit on `350c866` (`origin/main`).
- It is your `ad0e183` (your conflict resolution in the plan kept), with the
  changes below.

## The gap, confirmed on the stamps

I printed the racy flag of every whole-file read in
`env_read_set_soundness::a_library_build_read_is_in_the_env_read_set`'s
read set, under its `ZERO` window, before the fix. The env has two DLLs, so
`build_env_through` read them on workers.

| Read | Read on | Before the fix | After |
|---|---|---|---|
| `System.Runtime.dll` (contents) | a worker | `racy=true` | `racy=false` |
| `Q.dll` (contents) | a worker | `racy=true` | the same read as the next row, so the two collapse into one |
| `Q.dll` (resolution) | the test's thread | `racy=false` | `racy=false` |
| `Q.pdb` (resolution) | the test's thread | `racy=false` | `racy=false` |

Your reading was right:
- the workers judged by the two-second window, so they recorded files
  written moments before as racy;
- the test's thread, under `ZERO`, sees them as settled;
- `FileStamp`'s equality includes the flag, so the contents' reads could
  look stale with nothing moved.

After the fix the test still passes, now with every stamp settled. So it no
longer passes for the wrong reason.

## The fix: what a reader thread takes on

`crates/msbuild/src/observed.rs`: `ReaderContext`.
- `ReaderContext::here()` captures, where readers are started, what the
  calling thread chose: its racy window, with the `test-support` feature.
- `context.enter(f)` runs `f` with it on the reader's thread.
- Without the feature it is a zero-sized type: `here()` is empty and
  `enter(f)` is `f()`. So a product build has nothing new, and `FileStamp`
  and `racy` are unchanged.

`build_env_through` (`semantic.rs`) takes `ReaderContext::here()` before it
spawns its workers, and each worker runs its loop inside `context.enter`. It
sits beside the span the workers already take on.

`with_racy_window`'s doc says that the product's reader threads take the
window on.

## The test of its own

`semantic::tests::an_envs_workers_judge_its_stamps_by_the_building_threads_window`:
- two copies of the reference pack's `System.Runtime.dll`, read by
  `build_env_from_dll_paths` on two workers whatever the machine's cores;
- `build_points::with_workers(2, …)`, a new test-only thread-local, forces
  the workers, so a one-core machine checks the same thing;
- under `MAX`, both whole-file stamps the env holds are racy; under `ZERO`,
  neither is;
- preconditions: both DLLs are read, and there is one whole-file read of
  each.

**Seen to fail without the change** (the workers given
`ReaderContext::default()`): under `ZERO`, both stamps were `racy=true`.

## Other threads that take a stamp

I looked at every `thread::spawn`, `thread::scope` and `thread::Builder`
under `crates/lsp`, `crates/msbuild`, `crates/assembly`, `crates/sema` and
`crates/nuget`, outside tests. My last report missed the DLL-reading
workers: I had looked only at the matrix's hooked builds, which read on the
calling thread.

| Thread | Takes a stamp? | Why it is fine |
|---|---|---|
| `semantic.rs` `build_env_through`'s workers | yes, the env's contents | they take the context on (this change) |
| `main.rs`, the server's thread | yes, all of the server's reads | it is the thread that would choose the window; tests drive `State` on their own thread |
| `inbox.rs`, the input thread | no | it forwards messages |
| `server.rs`, the SourceLink fetch pool | no stamp of an env's reads | it fetches sources and writes its cache |
| `csharp_sidecar/process.rs` | no | it reads the sidecar's pipe |
| `borzoi-assembly`'s pickle-walk thread (`fsharp_pickle/mod.rs`) | no | a pure walk over bytes already read, on a thread with a larger stack |

The other spawns are in tests: `observed.rs`, `observed/directory.rs`,
`goto_source.rs`, `test_trace.rs`, `fsharp_pickle/measure.rs`, `sema`'s
`ty.rs` and `names.rs`, `nuget`'s `regular_file.rs`, and `msbuild`'s
`soundness.rs` watchdog.

The matrix's builds are hooked, so they read on the calling thread and were
unaffected, and its manifest did not move.

## Commands and results

These ran on `7d61e3c`, through `nix develop --command`, with
`CARGO_TARGET_DIR=/home/user/borzoi-s2/target`. Tests ran under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

| Command | Result |
|---|---|
| the soundness test with a temporary print of the stamps, before and after | as in the table above |
| `cargo test -p borzoi --lib -- an_envs_workers_judge` | passed; with `ReaderContext::default()` in the workers, **failed** under `ZERO` (both `racy=true`). File restored, `cmp` confirmed |
| `cargo test -p borzoi --test all -- stale_reference_sessions::a_racy env_read_set_soundness::a_library_build_read` | 2 passed |
| `cargo fmt --all -- --check` | exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | exit 0 |
| `cargo clippy -p borzoi-msbuild --lib -- -D warnings` (featureless) | exit 0 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-msbuild --no-deps --document-private-items` (featureless) | exit 0 |
| `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features --document-private-items` | exit 0 |
| `cargo test -p borzoi --no-fail-fast` | 5 binaries, 2066 passed, 0 failed |
| `cargo test -p borzoi-msbuild --no-fail-fast` | 3 binaries, 2125 passed, 0 failed |
| `bash tools/ci/corpus-sweeps.sh lsp` | **one step failed**: `path-equal-buffers`, whose `package_swap_tests::deep_…` panicked with "No space left on device" (`df`: 1.6 G free). Every other step passed, and no manifest moved. I freed 27 G of `target/debug/incremental` and ran that step again: 4 passed, exit 0 |

`git status` was clean after every run.

## Not checked

- macOS and Windows.
- The whole-project gate, and the `cst` and `sema` tests.
