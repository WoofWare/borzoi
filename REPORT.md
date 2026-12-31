# Report: #2454, a starting child keeps the fixture store's lock held

Branch `claude/store-lock-freed-at-once-2454`: one commit, **`cd176ca`**, on
`origin/main` at `d385211`.

The store now unlocks its lock file (`flock(LOCK_UN)`, through std's
`File::unlock`) before it closes it, so the lock is free as soon as the
store is dropped, whatever copies of the descriptor a starting child holds.
This takes no other lock, so it can't deadlock with the spawn lock.

Nobody else is working on it: no branch, open pull request or commit on
`main` mentions #2454 or the store's lock.

## What `LOCK_UN` does

`flock(2)` (man-pages, `man2/flock.2`): "duplicate file descriptors
(created by, for example, fork(2) or dup(2)) refer to the same lock ...
the lock is released either by an explicit LOCK_UN operation on any of
these duplicate file descriptors, or when all such file descriptors have
been closed." On Linux, std's `File::unlock` is `flock(fd, LOCK_UN)`
(`library/std/src/sys/fs/unix.rs`). macOS's `flock` is the BSD original,
with the same rule.

The test below shows it: with the fix the lock is free while the child
still holds its copy, and without it the lock isn't.

## The change

- `fixture_store.rs`: the lock file is wrapped in a small `LockFile`,
  whose `Drop` calls `unlock` before the file closes. Because the wrapper
  is made as soon as the file is opened, it also frees the lock on a panic
  while the store holds it: during cleanup (the exclusive lock) or in
  `check_files` (the shared one).
- An error from `unlock` is ignored: the lock is then freed when every copy
  is closed, as before.

## Where each lock is taken while the other is held

| place | holds | takes |
|---|---|---|
| `FixtureStore::open` (`try_lock`, `lock_shared`), `drop` (`unlock`) | nothing else | the store's lock only; it starts no child and never calls `without_spawns` |
| `borzoi_spawn::spawn_serialised` and its wrappers | the spawn lock | nothing else |
| `msbuild/src/observed/soundness.rs:695`, the only `without_spawns` caller on `main` | the spawn lock | opens a FIFO; no store |
| `executable::{copy, write}` (#2199, pull request 2455, not on `main` yet) | the spawn lock | copies or writes a file; no store |

So nothing takes one lock while it holds the other, and the fix adds no
new place: `unlock` never blocks and takes no other lock. Building a
fixture, which can start a child, happens after `open` has returned and
only while the store holds a shared lock, which no `without_spawns` caller
waits for.

## The test

`crates/oracle-harness/tests/fixture_store_lock.rs`, Unix only, in a binary
of its own (its child, while held, holds every other test's descriptors
too):

1. Open a store in a temporary directory, and open its lock file a second
   time.
2. Start `/bin/sh -c 'exit 0'` through `borzoi_spawn`, with a `pre_exec`
   hook that tells the test (over a socket) that it has been forked, then
   waits until the test lets it go (with `poll`, retried after a signal,
   60 s at most).
3. Once the child has been forked, check that an exclusive `try_lock`
   fails (the store holds its lock, and the test has the right file).
4. Drop the store, and try the exclusive lock again: it must succeed.
5. Let the child go and wait for it. The assertions come after this, so a
   failure doesn't wait for the 60 s limit. (The write that lets the child
   go ignores its error: it fails only when the child was never forked,
   and then a clearer panic follows.)

There is no fixed sleep; every wait is bounded.

| | result |
|---|---|
| with the fix | passes, in under 0.01 s |
| `fixture_store.rs` as on `main` | fails: "the store's lock was still held after the store was dropped: lock acquisition failed because the operation would block" |
| 10 runs | 10 pass |
| 10 runs pinned to one core (`taskset -c 0`) with six busy loops | 10 pass |

## Other lock files in test code

None with this problem. A search for `flock`, `LOCK_EX`, `LOCK_SH`,
`try_lock`, `lock_shared`, `File::lock` and lock-file names across
`crates/` and `tools/` finds only:
- the store's;
- `try_lock` on mutexes, in `cst/tests/all/common/mod.rs:284` and
  `sema/tests/all/common/mod.rs:485`;
- NuGet's and Nix's lock files (`packages.lock.json`, `flake.lock`), which
  are data, not locks.

## The independent review

A fresh subagent got the issue and the commit, but not my reasoning, and was
asked to look for a deadlock, a remaining way to keep the lock, a wrong
test, and other lock files.

**It found no real defect.**
- **Deadlock:** none. `without_spawns` has one caller, unrelated to the
  store, and outside the crate the store is reached only through
  `shared()`, whose setup takes no spawn lock. In the test itself, the
  spawning thread holds the spawn lock while the main thread drops the
  store, which works because dropping doesn't need it.
- **Remaining ways to keep the lock:** none found. The exclusive cleanup
  lock is unlocked explicitly, also when cleanup panics. A child forked
  between the unlock and the close gets an already-unlocked descriptor.
  `shared()` is never dropped, so it holds its shared lock until the
  process exits, by design. On macOS, std's `unlock` is `flock(LOCK_UN)` too.
- **The test:** passed 20 of 20 runs, and failed with `main`'s
  `fixture_store.rs`. The store's 24 unit tests pass. Every wait is bounded.
- **Other lock files:** none.

**Nits:**
- If the test panics before letting the child go, the child waits out its
  60 s before `exec`. *Left:* it is bounded.
- If spawning fails, the write that lets the child go panicked on a broken
  pipe and hid the clearer message. *Fixed:* the write now ignores its error.

I ran the test 3 more times after that change; all passed.

## Commands and results

All under `nix develop --command`. Tests run under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

| command | result |
|---|---|
| `cargo fmt --all` | no changes |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-oracle-harness` | clean |
| `cargo test -p borzoi-oracle-harness` | all pass (library 262, `fixture_store_lock` 1, the rest) |

**Not run:** other crates' tests. They use the store only through
`shared()`, which is never dropped, so the change doesn't reach them. Not
compiled on macOS (no macOS target here); the test uses only Unix APIs that
macOS has.
