# #1254: fold over an env it is given (the extraction)

Branch: `claude/fold-over-a-given-environment-1254`, one commit (8acf630e) on
`origin/main` 81472803. Ready for Codex round 1. First of the two changes from the structural
verdict (`claude/cloud-notes-1254-step4-structure`). It changes no behaviour.

## What it does

`resolved_prefix_in` in `crates/lsp/src/semantic.rs` is split in two:
- **Its first half, unchanged:** the fast path for a cached fold, then
  finding the SDK root, the served framework, the parses and the assembly env.
- **Its second half, moved as it stands** into
  `fold_over(key, parses, want_len, given, base)`: the incremental or cold
  fold, caching it unless the env is retryable, keeping the deeper previous
  fold, and dropping an env past its name cap.

`fold_over` takes the env it folds against as a `FoldEnvGiven` (env, shortfall,
retryable), and takes no `Workspace`. So it can find neither an SDK nor an
env. `base` names the key whose previous fold an incremental fold starts from.
Today's one caller passes its own key, so the lookup is exactly the one it
replaces.

The diff is 44 lines added and 3 changed: the struct, the function's head and
doc, `base` in place of `key` in the one lookup, and the return value no
longer wrapped.

## Checks

- Passed on 8acf630e: `cargo fmt --check`; `cargo clippy --workspace
  --all-targets --all-features -D warnings`; featureless Clippy for
  `borzoi`; strict rustdoc for `borzoi`.
- The full gate passed on 8acf630e: the whole of `cargo test -p borzoi`
  (1,274 unit tests, 833 integration tests) and `-p borzoi-corpus-diff`, and
  the `lsp` sweeps, with no manifest moved. The test of a no-op is that the
  existing tests, counts and manifests hold, and they do.
- Not run: `tools/ci/project-corpus-gate.sh` (it needs the corpus, which this
  machine doesn't have). No answer can move: the fold is the same code, fed
  the same values.
