# Port report: #1612 (unbuilt-reference hover note)

- Ported commit: `ee1fee5a4d2e99e5787a7fb7716aa21a148176e4` on `claude/decline-names-the-build-1612`, one commit on top of `origin/main` at `15a59e8`.
- Source: `aa7566f9c` on `origin/claude/night/train-lsp`.

## Conflicts and how they were resolved

The only conflict was in `crates/lsp/src/handlers/definition_availability.rs`. It had two causes.

1. **`RepeatedImplementation` (#1598) is not on `main`.** The overnight commit's parent had an `UnavailableReason::RepeatedImplementation` and an `in_env` arm keeping its analysis under every shortfall. `main` has neither, so the port drops every mention of it:
   - its predicate arm;
   - its doc paragraph on `in_env`;
   - its clause in `WithoutBuiltReferences`' doc;
   - its arm in the new unit test.
   `in_env`'s analysis match is `main`'s two-tuple `(analysis, shortfall)` with the new `NotBuilt` arm added. The arm is guarded by the post-mapping `reason`, as overnight. The exhaustive table test's `want_analysis` match becomes a three-tuple `(reason, analysis, shortfall)`, because the new arm needs the reason.
2. **`main` gained `OpenedOverUnread`** (b922126, #1600). `in_env` now also maps `IncompleteAssemblies` to `OpenedOverUnread` for a file analysed alone. I merged the doc text of both sides.

## Decisions for reasons and shortfalls `main` gained

- **`UnavailableReason::OpenedOverUnread` gets no note** (`an_unbuilt_reference_may_be_behind` returns `false`).
  - `in_env` gives it only when the analysis is `SingleFile` or `Signature`. The note arm requires `Analysis::Project`, so the two can't meet through `in_env` anyway.
  - The exhaustive match still has to choose. `false` is the honest choice: its own sentence already says what the analysis hasn't read, and a file analysed alone has no project reference to build.
  - The unit test pins it alongside `UntrackedName`: no note, and no "build" in the body.
- **`ReferenceShortfall`: no new variants on `main`** (`Unread`, `NotBuilt`, `UnreadAndNotBuilt`, `Declined`). The note is still gated on exactly `NotBuilt`.

## Does the argument still hold on today's `main`?

I checked the `main` commits that touched this file since the merge base. Note the overnight branch's own parent carried #1598, which `main` lacks.

- **`dee811c` (#1611)** made the `ReferencesNotBuilt` sentence say where output is looked for. The new note's "no built output where the analyzer looks for it" is consistent with it.
- **`3881afd` (#1723)**: `ShadowableType`'s sentence names every possible source, still including a referenced assembly. A missing assembly may still be behind it, so the note still applies. The manifest rows for it did not move.
- **`84f97ab` (#1782)**: with a reference unread, an `open` withdraws earlier names as `IncompleteAssemblies`. Under `NotBuilt` these still map to `ReferencesNotBuilt`, whose reworded sentence now covers "an `open` after its declaration could bring in again". They get no second note, which is correct.
- **`b922126` (#1600)**: handled above (`OpenedOverUnread`).
- **`c627b10` (#1476)** and **`7a5ff50` (#686)** do not bear on this.
- **The hover call site** (`hover.rs:306`) is unchanged: `classify(...).in_env(shortfall)`. The single-file path passes `None`, so the note can't appear there.

## Manifest `crates/lsp/tests/manifests/unbuilt_reference_answers.txt`

- **Against the overnight rows,** the first run moved exactly 5 rows:
  - `11:35-11:37 "* "`
  - `14:16-14:21 "sqrt "`
  - `7:51-7:62 "MethodInfo."`
  - `8:24-8:35 "MethodInfo)"`
  - `9:21-9:28 "String)"`
- **Why they moved:** each is a `ReferencesNotBuilt` explanation. The spans and verdicts are identical; only the text differs. It is `main`'s current `ReferencesNotBuilt` sentence (#1611 and #1782 rewordings: it names `bin/<configuration>/<target framework>/` and mentions an `open` after the declaration).
- **Regenerated** with `BORZOI_UPDATE_MANIFESTS=1`, then rerun: pass.
- **The other 14 explanation rows match overnight exactly**:
  - `ShadowableType` and `QualifiedAccess` rows carry the note;
  - `UntrackedName` rows have no note.
- None of the movement is Linux-vs-macOS.

## Commands and results

Everything ran under `nix develop --command`. Tests also ran under `setpriv --bounding-set=-dac_override,-dac_read_search`.

- `cargo test -p borzoi --lib definition_availability`: 19 passed.
- `cargo test -p borzoi --test all unbuilt_reference_answers::`
  - first run against the overnight manifest: FAILED (the 5 rows above);
  - after regenerating: 3 passed, twice.
- `cargo fmt --check`: clean.
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`: clean.
- `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi`: clean.
- `cargo test -p borzoi` (whole suite): pass.
  - lib: 1146 passed, 2 ignored;
  - `tests/all`: 767 passed, 28 ignored;
  - doctests: 1 passed.
- `bash tools/ci/corpus-sweeps.sh lsp`: exit 0. Every step passed: lsp-parser-corpus, path-equal-buffers, xml-doc-shipped, xml-doc-source, inheritdoc.

## Mutation check

I replaced the new `in_env` arm's guard with `if false && …`. The note arm never fires, and both test groups failed:

- unit tests: `a_decline_an_unbuilt_reference_may_be_behind_says_to_build_it` and `the_shortfall_changes_only_the_explanations_it_bears_on` FAILED;
- `unbuilt_reference_answers::an_answer_committed_before_the_reference_is_built_is_the_built_answer` FAILED (9 entries removed, 9 added).

I then restored the file; `git status` was clean apart from the intended manifest.

## Not checked

- **Codex review:** not run, per the brief; the coordinator runs it.
- **`tools/ci/project-corpus-gate.sh`:** not run. The change is hover text only, and that gate checks name resolution.
- **The `cst` and `sema` sweeps:** not run; those crates are untouched.
- **macOS:** not checked.
- **Clippy and doc for the featureless crates:** not needed; no `cst`, `assembly`, `msbuild` or `sema` changes.

## For the reviewer

- **The `OpenedOverUnread` decision** is the one new judgement call.
- **Co-author trailer:** the commit ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`, not the brief's "Opus 5.6". This session runs on Opus 5.5, and I wrote the accurate name. Amend it if the coordinator wants the brief's line verbatim.
- **Still part of #1612 only:** a name the built state also declines still gets the hedged note (#1778 is needed to distinguish them).
