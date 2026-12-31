# #1392, second half: end every child when the server quits

- Branch `claude/end-children-on-quit-1392`, commit `7b0f46d`, one commit on
  top of `claude/kill-the-process-tree-1392` (`324c938`, on `origin/main`
  `8b51c73`). It touches `borzoi-spawn` and the LSP's `main.rs`, plus tests.
- It lands with the first branch: that one takes the terminal's Ctrl-C away
  from the children, and this one gives the server a way to end them.

## What it claims

When the server ends, by the client's `exit`, a closed pipe, a failure, a
panic, or SIGINT, SIGTERM or SIGHUP, every child it started through
`BoundedCommand` or `ResidentChild` is killed with its group, and no new one
starts. A signal that was ignored when the server started (`nohup`) stays
ignored. A signal kills the server as before (it dies *of* the signal).

Not claimed: SIGKILL; children started with `spawn_serialised` directly
(in the server, only the C# sidecar, which no host turns on and which item 4
deletes); a descendant that left its group.

## The shape, after round 1

**One lock, never held across a start** (finding 1). It guards the list,
"quitting", and a count of starts under way.
- Starting: lock; refuse if quitting; count one more; unlock. Start. Lock;
  count one less, wake waiters; if quitting by now, kill the child, unlock,
  reap it and refuse; otherwise list it.
- Ending (`Tree::end`): lock; `kill_tree` (the group, then the leader); off
  the list; unlock; reap. `Tree::reap`: lock; off the list; unlock; reap.
- Quitting: lock; set quitting; `kill_tree` every listed child; wait on a
  condition variable until no start is under way, for at most
  `QUIT_WAIT` (5 s). A start that hangs longer isn't covered (docs say so).

**The leader too** (finding 2): `kill_tree(id)` sends SIGKILL to the group
and to the leader, under the lock, before the child comes off the list;
`end` and quitting share it.

**The mask hook can't pile up** (finding 3): `spawn_serialised`,
`status_serialised` and `output_serialised` take the `Command` by value, as
does `Tree::spawn`; `BoundedCommand::run` destructures itself. Every caller
in the workspace already built its `Command` for one start (oracle-harness,
the LSP's tests and sidecar, corpus-diff), so the change there is
mechanical.

**No signal handler.** `end_every_tree_on_signals` must be called before
any other thread starts (the server calls it first in `main`). It blocks
the signals whose action isn't `SIG_IGN`, and one thread `sigwait`s: it
ends every tree, restores `SIG_DFL`, unblocks the signal in itself, raises
it. Rust's `Command` passes the caller's mask on (measured: `SigBlk` held
SIGTERM by `posix_spawn`, with `process_group`, and by `fork`), so once
blocked, `spawn_serialised` adds a `pre_exec` that unblocks the signals we
blocked. An ignored signal is neither blocked nor waited for (a
blocked one stays pending even if ignored, and `sigwait` would take it).

## Tests

`borzoi-spawn`, each race test in a copy of the unit-test binary (quitting
is process-wide), with a hook that stops a thread at a point and is called
with no lock held:

| Test | What it shows |
|---|---|
| `quitting_while_a_child_starts_kills_it` | stopped between "started" and "listed" (outside the lock); quitting is seen to reach "one start under way, quitting set" and not finish; let go, the start refuses and its job reads killed; a later start is refused |
| `a_start_that_hangs_holds_up_quitting_no_longer_than_its_wait` | quitting returns after `QUIT_WAIT` and within 5 s more, the start still stopped; let go, it refuses and its job reads killed |
| `a_slow_start_holds_up_no_deadline` | a 400 ms deadline beside a start stopped after it began: it ends `Wedged` within 2.4 s |
| `quitting_while_a_tree_ends_never_signals_it_after_the_reap` | stopped between the kill and "off the list" (inside the lock): quitting can't get the lock; the child's steps are exactly `[Killed, Reaped]` |
| `ending_a_child_that_left_its_group_kills_it`, `quitting_kills_a_child_that_left_its_group` | a copy that joins its parent's group with `setpgid`, then runs the job: both read killed |
| `a_tree_is_listed_until_it_is_reaped` | listed from start, still as a zombie, off after `reap` and `end` |
| `tests/quit.rs` (`harness = false`, each case a copy whose `main` sets its state first) | per signal, default: both jobs read killed and the copy died of the signal; ignored: the copy asserts `SIG_IGN` and not blocked, and both jobs kept running; a child's own SIGTERM ends it, by `posix_spawn` and `fork`; quitting kills both jobs, and a later run is refused with the quitting error itself |

`borzoi` (`server_quit_children`): the server with a stand-in `dotnet` that
runs the job as a restore; SIGINT, SIGTERM or SIGHUP to the server: the
job reads killed, within 30 s of the restore's start (the restore's own
deadline), and the server died of that signal.

Undoing each part, each caught: no signal setup in `main` (server test:
`ByItself after 61 s`); quitting killing nothing (`quit`: `ByItself`);
the lock held across a start (three race tests); a late start not killed;
quitting not waiting for starts; waiting without a limit; the leader not
killed (both mover tests); the mask not restored; ignored signals blocked.

## Round 2

- **A signal blocked before we started** is left as it was, like an ignored
  one: we wait only for a signal that would have ended us. New `quit.rs`
  case per signal: the copy blocks it first, signals itself, survives, and
  both jobs kept running. Undoing the rule fails it (the copy dies of the
  signal).
- **The server test** starts the server with SIGINT, SIGTERM and SIGHUP at
  their default actions and unblocked (a `pre_exec`), whatever the runner
  did with them.
- **The hook** stops only a thread that asked (`stop_me()`, a thread-local
  flag); every other thread passes. All four tests that use it mark the one
  thread they mean: both starting threads, the slow start, the ending.

## Round 3

- **The slow start hangs inside `Command::spawn`** now, under the spawn
  lock: its `pre_exec` writes "here" to one pipe and waits on another. The
  quick command's 400 ms deadline must pass (and end `Wedged` within 2.4 s)
  while it hangs; only then is it released. Undo check: `Tree::end` taking
  the spawn lock first makes the test deadlock and fail.
- **"Stays pending" is checked:** in the copy, `kill` must succeed, and for
  the blocked case `sigpending` must hold the signal before the copy exits.
- **The server test sets `TMPDIR`** to a folder in its own temporary folder;
  no `borzoi-restore-*` folder is added to `/tmp` by a run any more (the 29
  in this machine's `/tmp` are from earlier runs, before this fix).
- **Yes, a real user is left one folder per interrupted restore:** the
  restore's scratch folder (`borzoi-restore-*` in the temporary folder) is
  removed when the restore returns, and a signal now ends the server, after
  killing the restore, without returning there. Before this branch the
  server died of the signal too, so it left the same folder then; not fixed.

## Round 4, and a pass over both test files

- **The hung start can't hang for good:** in its `pre_exec` the child closes
  its own copy of the write end first, then waits with `poll` for at most a
  minute; all four pipe ends are close-on-exec, so no other child keeps one.
- **Each `quit.rs` case sets the whole signal state:** `set_signal` sets the
  action and the mask; every copy first sets all three signals to default,
  unblocked, then the case sets the one it tests (ignored, or blocked).
- **What a failed test leaves behind** (both files): a copy killed by its
  time-out leaves only children that end within a minute (jobs; the sleeps,
  now `LONG` = 60 s instead of 600; the hung start, which also sees its pipe
  close); the resident `cat` ends when its input closes; failures inside a
  test unwind, and dropping each `Tree` and `Job` ends them.
- **What a test takes over from its starter:** in `quit.rs`, nothing about
  the signals any more; the server test clears its environment, resets the
  three signals and sets `TMPDIR`; the tree tests' copies take only the
  variables they are given.

## Round 5

- **If the listener thread can't start,** the mask is put back as it was and
  the error returned; `BEFORE` (the mask children get back) is set only
  once the thread runs. The cached result is gone: the function must be
  called once (docs), and a second call returns an error (checked in
  `quit.rs`'s mask case).
- **The lint exemption is narrow now:** `allow(clippy::disallowed_methods)`
  sits on the four functions of the job helper that touch the job's own
  files (`new`, `has_started`, `release`, `run_here`), not on the module the
  LSP's test includes; nothing in the helper starts a process. (This edits
  `tests/jobs/mod.rs`, which `1392` added, in this branch's commit.)

## Round 6

- **The mask cases test the mask.** The child is a copy of the test binary
  that, before anything else, reads its own mask with `pthread_sigmask` and
  prints it for SIGINT, SIGTERM, SIGHUP and SIGUSR1, which the copy blocked
  before the block. It must equal the copy's mask from before the block
  (`0001`). Two cases: "the caller has a hook of its own" (a `pre_exec` of
  the caller's) and "it hasn't". Undo check: without the restoring hook the
  child reports `1111`.
- **`boundaries.tsv`** has a `not-applicable` row for
  `crates/spawn/tests/quit.rs`: the states of a signal are a closed set, as
  for `sdk_host_signals.rs`. The hostile-table checks pass.

## Round 7

- **The child unblocks only what we blocked:** `install` keeps the set it
  blocked (`BLOCKED`, set once the listener runs; `BEFORE` is gone), and the
  child's step is `sigprocmask(SIG_UNBLOCK, BLOCKED)`. It runs after any
  hook of the caller's, so what that set stays. In `quit.rs`, the caller's
  own hook blocks SIGUSR2, and the child reports INT, TERM, HUP unblocked,
  USR1 (blocked before) and USR2 blocked: `00011`; without a hook `00010`.
  Undo check: a child that sets its whole mask reports `00000`.
- **The slow start overlaps the deadline:** the quick child starts first as
  a resident child with no deadline; the slow start then hangs inside
  `Command::spawn` and says so; only then does the quick child's timed ask
  (400 ms) begin, and it must end within 2.4 s, the start still hanging.
  Undo check: `Tree::end` taking the spawn lock first fails it.

## No test signals, or names, a process that isn't its own child

The jobs here are `1392`'s pipe helper. The only signals left go to the
copy itself, to the server (the test's own child), and to a SIGSTOP test's
own child.

## Checks

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | passed |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | passed |
| `cargo clippy -p borzoi-spawn --all-targets -- -D warnings` | passed |
| strict rustdoc, `borzoi-spawn`, `borzoi`, `borzoi-oracle-harness` | passed |
| `cargo test -p borzoi-spawn` | passed (45 + 16 + quit's 12 cases + 3) |
| `cargo test -p borzoi-oracle-harness hostile` | passed (90) |
| `cargo test -p borzoi-oracle-harness` | passed |
| `borzoi --test all`: `server_quit_children`, `sdk_host*`, `withdrawn_csharp_option`, `host_launcher` | passed |
| `borzoi-corpus-diff` tests compile | yes |

## For the macOS check

- `tests/quit.rs`: `sigwait`, `pthread_sigmask`, and whether macOS's
  `Command` passes the mask on too (the fix applies either way).
- The two race tests run a copy of the unit-test binary.
- `server_quit_children`: the server's stand-in `dotnet` is a `/bin/sh`
  script.
