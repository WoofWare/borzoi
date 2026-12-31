# `borzoi-spawn`

Paths that start `docs/`, `tools/`, `crates/` or `nix/` are from the repository root; the others are from this crate's directory.

The one place in the workspace a child
process is spawned: the process-global spawn lock (macOS leaks raw pipe
descriptors between concurrent spawns, which hangs the reader of an *exited*
child — see the crate docs), and `BoundedCommand`, which runs a child under a
deadline with its stdin streamed and both output pipes drained. `frame` is a
length-prefixed codec, and `ResidentChild` keeps a child that answers many
requests in frames, killing it on any failure. Both start the child as the
leader of a process group of its own and kill the group when they give up on
the child (`tree`): at a deadline, and when a resident child fails or is
dropped. A finished run kills nothing, since what it left running (an
MSBuild node) may serve another build. A group's number can be reused once
its leader is reaped, so `tree` sees the exit without reaping (`waitid` with
`WNOWAIT`), kills the group if it must, then reaps, and never signals after
that, even if the reap failed. Since a child in its own group misses a
terminal's Ctrl-C, a quitting process ends them itself: `end_every_tree`
kills every group whose leader isn't reaped yet (a `Tree` leaves that list
before it reaps), and `end_every_tree_on_signals` (`signals`) does so on
SIGINT, SIGTERM and SIGHUP before letting the signal end the process. The
LSP binary calls both. `budget` decides how long
each of their waits lasts from instants they report, so its tests choose the
instants. Everything that
shells out goes through it — the LSP library, every test harness, the oracle
drivers — because a per-crate lock is not an exclusion. `clippy.toml` bans
direct `Command::{spawn,status,output}` to enforce that. Its one dependency
is `libc`, on Unix.

## Working here

Iterate with `nix develop -c cargo test -p borzoi-spawn`; the repository's root `AGENTS.md` has the pre-push gate.
