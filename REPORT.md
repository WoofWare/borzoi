# #1254 step 1: a project's folds keyed by its symbol set

Branch: `claude/folds-by-symbols-1254`, one commit (5ad9a25a) on origin/main 8b51c731.

## What it does

`SymbolSet` (in `workspace.rs`) gives values to `#if` names that a project's
evaluation leaves undecided. `SymbolSet::apply` fills those values into a
project's `FileSymbols`. It never changes a name that the evaluation decides,
and it doesn't touch a project whose own defines are unknown. Applying the
empty set (`SymbolSet::served()`) changes nothing.

`DecidedSymbols::AllButAdded` gets an `absent` field, for names that a set
treats as undefined. Under the served set it is always empty. The
diagnostics `resultId` hashes it only when it isn't empty, so served ids
don't change.

In `semantic.rs`, a project's parses, resolution, inference, previous fold,
refusal and stale fold are now cached by `FoldKey`: the project plus a
`SymbolSet`. The assembly env still has one cache entry per project, shared
by every set. The public entry points fold under the served set. There are
private `*_in` versions that take a set. When an env is past its name cap,
the env and every fold against it are dropped. That is the same as before
when there is only one set.

`docs/symbol-sets-plan.md` is part of this commit, and says step 2 is done
(#2477).

## Why no answer changes

Every caller still uses the served set. Applying the served set changes
nothing (a unit test pins this), and the served `resultId` stays the same.

## Tests

- `a_project_folds_under_each_symbol_set_apart`: under the served set the
  project is refused. It folds under each set that gives the name a value.
  Each set keeps its own parses and resolution, and the served refusal
  stays recorded.
- `a_symbol_set_fills_in_only_undecided_names`.
- Undo check: when `apply` is a no-op, both tests fail.

## Checks

- Passed: `cargo fmt --check`; `cargo clippy --workspace --all-targets --all-features -D warnings`; strict rustdoc for `borzoi`.
- Passed, from a clean build: `cargo test -p borzoi` (1265 unit, 823 integration) and `cargo test -p borzoi-corpus-diff`.
- Still running when I pushed this: `tools/ci/corpus-sweeps.sh lsp`. No answer changes, so no manifest should move. If it finds something, I'll push the fix and say so here.
- Left to CI: `tools/ci/project-corpus-gate.sh`. This session can't reach the corpus repositories.

## A note on the first run

The first test run had 8 unit-test failures in `borzoi` (the hostile-name
tests) and 2 in `borzoi-corpus-diff`. They were stale builds, not this
change. Cargo decides whether a crate needs rebuilding from the absolute
source paths of whichever checkout last built it. So two worktrees that
share a target directory reuse each other's builds without saying so. Here,
`borzoi-oracle-harness` still had the `CARGO_MANIFEST_DIR` of a worktree I
had deleted. After cleaning the workspace's crates, the checks above ran
from a clean build. Each worktree now has a target directory of its own.
