# 1474a: find-references answers pinned (tests only)

Branch `claude/references-answers-pinned-1474a`, one commit on `origin/main`
(`a143e35`): **`b9a445bd731ce27b96340220eff5437d90caad61`**.

## What it holds

Three overnight commits, squashed, all tests only:

- `f026bc4`: handlers_references_diff also asks without the declaration, and
  pins FALSE_EMPTY.
- `4f2aca3`: the new group references_refusals and its manifest.
- `39b216b`: four harnesses take a references `RequestFailed` as a decline
  (corpus-diff's handler_diff and lsp_client, dispatch_coalescing,
  path_equal_buffers, walk_stack_bound, and `common::is_references_refusal`).

**I added `39b216b`, which your list missed.** It is the first #1474 commit on
`claude/night/train-lsp` (the chain has 8 commits, not 7). `4d1d903` (1474d)
conflicts without it, because it edits `handler_diff.rs` code that `39b216b`
introduced. It is tests only, so it belongs here with the other pins. No
product file changes.

## Conflicts

- `f026bc4` and `4f2aca3` applied cleanly.
- `39b216b` conflicted in `crates/lsp/tests/all/common/mod.rs`. Its context
  held `pub use subscriber::with_subscriber;`, which `main` has since moved
  lower in the file. I kept `main`'s line where it is and added only
  `is_references_refusal`.

## Is its argument still true on today's `main`?

- The FALSE_EMPTY pins are still exactly the five targets, so `main` has not
  closed any of them.
- references_refusals.txt passes byte for byte, so the answers it pins are
  today's.
- `main`'s #1600 change (a file analysed alone resolves against an env
  marked as having read nothing) did not move the manifest.

## Commands run (all through `nix develop`, tests under `setpriv`)

- `cargo test -p borzoi` on the tree without `39b216b` (`3d129d1`): **pass**,
  1161 unit and 771 integration (28 ignored).
- With `39b216b` in, I re-ran the groups that commit touches or that read
  the server's answers: `cargo test -p borzoi --test all --
  dispatch_coalescing:: path_equal_buffers:: walk_stack_bound::
  handlers_references_diff:: references_refusals::`: **pass** (23).
- `cargo test -p borzoi-corpus-diff`: **pass** (104 lib, 45 integration with
  29 ignored).
- `cargo test -p borzoi-oracle-harness hostile`: **pass** (85; this includes
  boundaries.tsv's table check).
- `cargo fmt --check`: **pass**.
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`:
  **pass**.
- `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
  --document-private-items -p borzoi -p borzoi-corpus-diff -p
  borzoi-oracle-harness`: **pass**.
- `bash tools/ci/corpus-sweeps.sh lsp`: **pass** (11 sweeps).

## What I did not check

- The full `cargo test -p borzoi` was not re-run with `39b216b` in. Its
  groups were, and the server does not send a references error at this
  commit.
- No mutation. The commit changes no product code. `39b216b`'s own check
  (making the server answer every empty list with RequestFailed passes the
  three LSP groups, and InternalError fails them) was done overnight; I did
  not repeat it.
- The whole-project gate (`tools/ci/project-corpus-gate.sh`) was not run. It
  can't move: the server sends no new error yet.
- corpus-diff's ignored oracle tests were not run.

## For the reviewer

- The squash message covers all three commits; the history of the plan is
  left out.
- Co-author line: Claude Opus 5.5, the model this session runs as.
