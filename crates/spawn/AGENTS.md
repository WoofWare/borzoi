# `borzoi-spawn`

Paths that start `docs/`, `tools/`, `crates/` or `nix/` are from the repository root; the others are from this crate's directory.

The one place in the workspace a child
process is spawned: the process-global spawn lock (macOS leaks raw pipe
descriptors between concurrent spawns, which hangs the reader of an *exited*
child — see the crate docs), and `BoundedCommand`, which runs a child under a
deadline and an output budget, with its stdin streamed and both output
pipes drained. `frame` is a
length-prefixed codec, and `ResidentChild` keeps a child that answers many
requests in frames, killing it on any failure. `budget` decides how long
each of their waits lasts from instants they report, so its tests choose the
instants. Everything that
shells out goes through it — the LSP library, every test harness, the oracle
drivers — because a per-crate lock is not an exclusion. `clippy.toml` bans
direct `Command::{spawn,status,output}` to enforce that. One dependency,
`libc` on Unix, for the process group a bounded child leads and the kill of
it (`group`), and for the check that `SIGCHLD` leaves children waitable,
without which no child is started.

## Working here

Iterate with `nix develop -c cargo test -p borzoi-spawn`; the repository's root `AGENTS.md` has the pre-push gate.
