# #2277 / #2279, part 1: borzoi stops offering to read C# project references

- **Branch:** `claude/withdraw-csharp-option-2277`, one commit, `3568d02d`, on `origin/main` `fb13839`.
- **Status:** round 2, after Codex's first review (`refs/reviews/claude/withdraw-csharp-option-2277/1`). Gated and pushed.

## What changed

- **`enableCSharpProjectReferences` switches nothing on.** The handling of the initialization options moves from `crates/lsp/src/main.rs` into `State::apply_initialization_options` (`crates/lsp/src/server.rs`), so a test reaches it as the server does. `main` calls it.
  - `enableOnDemandRestore` behaves as before.
  - Where a host sets `enableCSharpProjectReferences: true`, the server logs a warning: the option is ignored, because borzoi doesn't read C# project references yet, as it can't yet be sure to read the builds of them MSBuild chooses (WoofWare/borzoi#2279). Each one is then reported as unread.
- **`CSHARP_REFERENCES_DISABLED`** (`semantic.rs`) now reads: "borzoi does not read C# project references yet: it cannot yet be sure to read the build of one that MSBuild chooses (WoofWare/borzoi#2279)". A user sees this text as the reason a reference is unread.
- **Text:**
  - `README.md` line 25: borzoi doesn't read C# `<ProjectReference>`s yet, linking #2279; each is reported as unread, and the option is ignored.
  - `crates/lsp/AGENTS.md` line 9: the server runs the C# sidecar for no host yet, the option is ignored, and only tests and library embeddings switch it on (`set_csharp_project_references_enabled`).
  - The doc comments on `csharp_project_references_enabled` and `set_csharp_project_references_enabled`, the doc of the off-by-default test, and the module doc of `tests/all/csharp_sidecar/sdk_choice.rs`.
  - Two plans in flight (`docs/incremental-lsp-plan.md`, `docs/project-corpus-diff-runner.md`), which said a host could switch it on.
  - `docs/completed` is untouched.
  - `git grep enableCSharpProjectReferences` outside `docs/completed` now finds only the README and AGENTS.md text saying it's ignored, the new test, and the new option handling.
- **Kept:** the helper, `set_csharp_project_references_enabled`, and every test that uses them. No manifest moved, and the `lsp` sweeps passed unchanged.

## The test, written first

`semantic::tests::a_host_that_sets_the_withdrawn_option_starts_no_helper`. A `State` takes `{"enableCSharpProjectReferences": true}` through `apply_initialization_options`, as the server does. It is then given `csharp_ref_fixture_with_stub_dotnet`'s workspace: an F# App referencing a C# project, with a stub `dotnet` that leaves a sentinel file if it is ever started. The test asserts:
- the env is incomplete;
- the C# edge is `Unread { why: CSHARP_REFERENCES_DISABLED }`, and the reason names #2279;
- no sentinel, so no helper was started;
- nothing under `obj/borzoi`.

**Run before the fix**, with the option handling moved but still switching the option on, it failed: the edge was unread for "the sidecar produced no metadata assembly", meaning the stub was started as the helper. After the fix it passes.

## Round 2: the review's one finding

**P2, `server.rs:269`.** The default build installs no tracing subscriber, so the `tracing::warn!` that said the option is ignored went nowhere without the `otel` feature. I said in round 1 that the warning wasn't tested, and a test would have found this.

- **Fix:** `crate::log_warn!`, which writes to stderr in the default build and forwards to tracing with `otel`.
- **Test, against the real server:** the new case group `withdrawn_csharp_option` (`crates/lsp/tests/all/withdrawn_csharp_option.rs`). It starts `CARGO_BIN_EXE_borzoi` through `borzoi_spawn::BoundedCommand`, with the four messages framed on stdin: `initialize` (with the options), `initialized`, `shutdown`, `exit`. It reads stderr.
  - `a_host_that_sets_the_option_is_told_it_is_ignored`: with `{"enableCSharpProjectReferences": true}`, stderr holds "`enableCSharpProjectReferences` initialization option is ignored" and "#2279".
  - `a_host_that_does_not_set_it_is_told_nothing_of_it`: with `{}` and with the option `false`, stderr doesn't hold it.
  - **Seen failing first:** with `tracing::warn!`, the first test failed. stderr held only `borzoi: starting on stdio` and `borzoi: shut down cleanly`. With `log_warn!` both pass.

I started from `0c8bcef` (signed) and kept its credit lines; the change is amended in place.

## Gate (on `4486ed1`, on `440c578`, all under `nix develop`)

- `cargo fmt --check`: passed.
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`: passed.
- `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi`: passed.
- `cargo test -p borzoi`: lib 1233 passed; `tests/all` 789 passed, the two new `withdrawn_csharp_option` tests among them.
- `bash tools/ci/corpus-sweeps.sh lsp`: passed.
- Not run: the whole-project gate (`tools/ci/project-corpus-gate.sh`). The change moves no answer for F# references, and C# references were already off by default.

Then `origin/main` moved twice:
- **#2276** (`generator`): I rebased without conflict and reran workspace clippy and `cargo test -p borzoi` (lib 1233, `tests/all` 789); both passed, as `c477e30`.
- **#2272**: it touches only `AGENTS.md`, `crates/print/AGENTS.md`, `tools/ci/corpus-sweeps*.sh` and a CI workflow, no Rust. I rebased onto it without running anything again, as `3568d02d`.
