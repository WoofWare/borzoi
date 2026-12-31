# Report: #2199, "Text file busy" when a test runs an executable it just made (round 3)

Branch `claude/copied-executables-under-the-spawn-lock-2199`: one commit,
**`dcd516c`**, on `origin/main` at `d385211`. This round answers codex's
round 2. Only `crates/oracle-harness/tests/executable.rs` changed, plus one
clause in the commit message. The fix is unchanged.

## What changed

1. **The bare-write check can no longer start the child too early.** The
   writer sends on a channel as soon as `File::create` returns, and the test
   waits for that (at most 60 s) before it starts the child. It no longer
   polls for the path, which could exist before the descriptor was in the
   table that a fork copies.
2. **A check that `without_spawns` holds children back.** Inside
   `without_spawns`, the test starts a child through `borzoi_spawn` (the
   held child it already had) and checks that it isn't forked within 300 ms.
   After the lock comes free, it checks that the child is forked within
   60 s, then releases it. With `without_spawns` taking a mutex of its own
   instead of `SPAWN_LOCK`, the test fails 3 of 3 runs, in 0.01 s: "a child
   was forked while `without_spawns` held its lock".
3. **Deleted while there:** the copy check's extra `path_ref` binding and
   `PathBuf` annotation (and the import). The module doc now lists the new
   check.

Neither fix needed new machinery: the channel replaces the polling loop,
and the new check reuses `start_child`.

## Commands and results

All under `nix develop --command`. Tests run under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

| command | result |
|---|---|
| rebase onto `d385211` | no conflicts |
| `cargo fmt --all --check` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo test -p borzoi-oracle-harness` | all pass (library 262, `executable` 1 in 1.6 s, the rest) |
| `without_spawns` takes another mutex | the test fails, 3 of 3 runs |
| `executable` test, 10 runs | 10 pass |
| `executable` test, 10 runs pinned to one core (`taskset -c 0`) with six busy loops | 10 pass |

As asked, I ran no other crate's tests, no subagent and no codex.

## The commit trailer

You asked for a "Claude Opus 5.6" trailer. This session is configured as
Claude Opus 5.5, and the attribution it was given says
`Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`, so that is what
the commit carries. I didn't want to name a model that didn't write it. If
the trailer must say 5.6 anyway, it's a one-line amend.

## Still as before

- **Sites that need nothing:** renames and hard links, libraries (loaded,
  not run), the generator package's packed copy, `step.rs`'s deliberately
  non-executable file, and permission changes on directories.
- **No child is started outside `borzoi_spawn`** in a test process. (The
  hostfxr server forks in its own helper process.)
- **The fixture store's `flock`** is issue #2454; nothing done here.
