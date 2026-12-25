# Report: port of 7ec3f278b (#1781, stage S1) — "every generic-items list's verdict is pinned"

**Commit:** `0abb93b` on `claude/generic-list-verdicts-pinned-1781`, one commit on top of `origin/main` `15a59e8`.
Test-only: `.gitattributes`, `crates/msbuild/tests/all/common/mod.rs`,
`crates/msbuild/tests/all/fsproj_generic_items_generative_diff.rs`,
`crates/msbuild/tests/manifests/generic_item_verdicts.txt` (regenerated).
The other two commits of #1781 (`22a65dd22`, `b89a312e9`) are left out; the message says "part of #1781".

## Conflict

- `crates/msbuild/tests/all/common/mod.rs`: on the overnight base, `list_verdict` sat between
  `parse_fsproj_with_imports` and `parse_fsproj_with_imports_costed`. Today's `main` has no
  `_costed` helper and a reworked `parse_fsproj_with_imports` (reference vs reused evaluation).
  The commit only adds the free function `list_verdict`, which touches neither, so I placed it
  unchanged after `parse_fsproj_with_imports`. The file has a module-level `#![allow(dead_code)]`,
  so no per-function attribute is needed.
- `.gitattributes` and `fsproj_generic_items_generative_diff.rs` auto-merged.

## Does the argument still hold on today's main?

What the test relies on, checked against today's code:

- **`check()` picks the spelling after counting the case**, so case `i` uses `SPELLINGS[(i+1) % len]`: still true (`tally.cases += 1` comes first).
- **`with_path_item`, `IMPORTED`, `project()`, `ITEM_TYPES`**: still there. `check()` now also probes
  `PATH_ITEM`, and the pin does not (as in the original), which is fine because the pin's lines are per `ITEM_TYPES`.
- **`ItemRead`/`ItemRow` fields**: unchanged.
- **The generator draws what the graded sweep draws**: the commit leaves the generator alone. But **today's generator differs from the overnight one**: #1893 (`fe97f7e`)
  added four `VALUES` and a 1-in-8 `xmlns="urn:x"` attribute. That changes the RNG stream, so every case
  is a different project. The empty environment the pin uses vs `oracle_environment()` in the sweep: the new values read only `$(Name)`, a document property,
  so the "reads no name either supplies" argument still holds.
- **"held to MSBuild unless MSBuild rejects the project"**: #1893 changed what happens on rejection. Now only a rejection the walk
  is *certain* of withdraws a project, and a project MSBuild rejects is out of domain (crate AGENTS.md).
  So the pin can now hold `exact` lines for projects MSBuild rejects, and no oracle grades those. I measured it with a temporary print in `check()`, not committed,
  running `clean_generic_lists_match_msbuild` over 300 cases: **MSBuild rejects 29 of the 300 pinned projects, and 73 of the 1074 `exact` lines are in those 29.**
  The commit message's claim is already scoped to projects MSBuild evaluates, so it still holds. A reviewer may still want to know that about 7% of the pinned exact lines rest on the walk alone.
  This is in domain as the maintainer has ruled, not a defect.

## The manifest: why it differs from the overnight one

1139 of the 2100 lines differ from the overnight manifest. I split this into two parts by running the pin with the **overnight generator restored** (the #1893 generator hunks reverted temporarily, in a scratch copy).

1. **Product movement, same projects (501 lines, all one direction).** On today's product, the overnight generator moves 501 lines,
   **all `not exact` → `exact`**, over 120 of the 300 cases. By type: Helper 105, Known 102, ProjectReference 92, PackageVersion 79,
   GlobalPackageReference 69, FrameworkReference 27, PackageReference 27. None moves from exact to a decline.
   **Cause:** the pin, with the overnight generator, on `3ba7aad` (parent of `fe97f7e`) reproduces the overnight manifest exactly, with 0 lines differing.
   On `fe97f7e` (#1893, "that MSBuild might reject a project withdraws nothing") it reproduces today's result exactly, with 0 lines differing.
   So all 501 lines come from #1893 withdrawing a whole project less often, which matches the pattern: whole cases flip across most of their types together.
2. **Generator movement (the rest).** Today's generator draws other projects, so the remaining differences are between lines about different documents and can't be compared one by one. The new `xmlns` attribute shows up as
   `unknown xmlns` on 10 lines.

Today: 1026 `not exact`, 1074 exact (825 with 0 rows, 198 with 1, 46 with 2, 5 with 3). The overnight manifest had 1531 `not exact`, and the overnight generator on today's product gives 1030.

**Determinism:** regenerated twice with `BORZOI_UPDATE_MANIFESTS=1`, and the two files were byte-identical. The checked-in manifest also passed
with `TMPDIR` pointed at another directory (so different tempdir paths) and under `env -i HOME PATH TMPDIR` (no `DOTNET_*`/`NUGET_*`).
The test passes an empty environment and no SDK or glob resolver, so installed SDKs are never consulted. `SPELLINGS` has the same five entries on every Unix,
so macOS draws the same spellings. **Not checked on macOS.** The canonicalised tempdir there is `/private/var/...`. Nothing in the generated
projects compares the path's text, but I have not run it there.

## Commands and results

All under `nix develop --command setpriv --bounding-set=-dac_override,-dac_read_search …`.

| Command | Result |
|---|---|
| pin test against the overnight manifest, before regenerating | FAIL, as expected (whole-file movement, see above) |
| pin with the overnight generator restored, on today's main / on `3ba7aad` / on `fe97f7e` (scratch worktree) | regenerated; compared as above |
| `BORZOI_UPDATE_MANIFESTS=1 … every_lists_verdict_is_pinned` ×2 | pass; files identical |
| pin with another `TMPDIR`; pin under `env -i` | pass, pass |
| `cargo fmt --all --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-msbuild --lib -- -D warnings` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-msbuild` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-msbuild --no-deps --document-private-items` | pass |
| `cargo test -p borzoi-msbuild` (whole suite, on the final commit) | pass: lib 1657 passed; `all` 442 passed, 45 ignored (1568 s); doc 1 |
| hand-edited manifest line (`case 0001 Known`) | pin FAILS; reverted |

## Mutation (the pins do something)

The change is test-only, so there is no product change to undo. Instead I mutated `crates/msbuild/src/evaluator/reads.rs` in `read_items`'s dependency branch, and reverted it afterwards.

- **Tried first:** `let spelled_as_written = dependency_rows.is_empty() && …` (any dependency list with a row declines). The pin
  fails. `clean_generic_lists_match_msbuild` passes, but **`most_lists_are_clean` also fails**, because its per-type floor sees only 16/200 exact PackageReference lists.
  So the existing tests catch this one, and it doesn't serve as the demonstration.
- **Used:** `let spelled_as_written = dependency_rows.len() < 2 && …` (dependency lists of 2+ rows decline). Running the whole
  `fsproj_generic_items_generative_diff::` group: **`every_lists_verdict_is_pinned` FAILS (17 lines `exact, N rows` → `not exact`)**;
  `clean_generic_lists_match_msbuild`, `most_lists_are_clean` and the other two pass. The pin catches an exact verdict turning into a decline, which the graded differential and its floors do not.

## Not checked

- The `#[ignore]`d sweeps (`tools/ci/corpus-sweeps.sh msbuild`) and `tools/ci/project-corpus-gate.sh`. The change is test-only and touches none of them, so I did not run them.
- macOS (see Determinism).
- No `codex` review, as the brief says. The coordinator runs it.

## For the reviewer

- The commit message is rewritten. It drops the overnight run log and the claim that "only two of the 300 projects update a plain type after an Include". With the new generator I did not recount it, so the message says only that few projects exercise `Update`.
- The trailer is `Co-Authored-By: Claude Opus 5.5`, not the brief's "Opus 5.6", because this session ran on Opus 5.5. Change it if the convention is fixed.
- The branch first had the bare cherry-pick (`41f8079`, with the stale manifest) pushed while work was in progress, because the environment's stop hook demanded it. That push was replaced by a force-push of `0abb93b`.
- The 73 exact pinned lines in projects MSBuild rejects (above).
