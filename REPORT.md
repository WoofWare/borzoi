# Report: #1437, the hostfxr version grid

- Branch: `claude/sdk-host-version-grid-1437`
- Commit: `6257d331d90f8907ffcd9a199216e31370a170b9`, one commit on `feefd59` (`origin/main` when I pushed)
- Ported from: `e69b02440` on `origin/claude/night/train-lsp`
- Files: `.gitattributes`, `crates/lsp/tests/all/{main.rs,common/hostfxr.rs,sdk_host_versions.rs}`, `crates/lsp/tests/manifests/sdk_host_versions.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`. These are all tests. No product file changes.

**Result: ported. All 50 moved manifest rows come from three named `main` commits, which I confirmed by running the grid before and after each. `KNOWN_WRONG` is unchanged: no entry has come right and none was added. Every requested check passes.**

## What changed from the night commit

1. **hostfxr is asked about R's real path.** `hostfxr_answer` now takes the library from `<realpath(R)>/host/fxr/<version>/` and asks about `realpath(R)`, for the project directory's real path. That is how `ask_hostfxr` has asked since #2067 (`b09e233`). The doc comment says so. Nothing else in the test file changes.
2. **The manifest is regenerated** on today's `main`. 50 rows differ from the night's, as #1447's report said. The next section explains each group.
3. **Commit message rewritten.** The night message's "hostfxr 8 and 9 spell a linked R unresolved, and discovery declines" paragraph is no longer true on `main` (see group D), so I dropped it.

## Conflicts

One conflict, in `crates/oracle-harness/src/hostile/boundaries.tsv`. `main` had added the `sdk_paths_restore_launcher_e2e.rs` row at the place where the night commit added `sdk_host_versions.rs`. I kept both rows, in path order (`sdk_host_versions` comes before `sdk_paths_restore…`). After I rebased onto `feefd59` (#2077, which edits two other rows of that file), it applied cleanly.

## The 50 moved rows, measured

Method: in a separate worktree I ran the grid (night test file plus the manifest updater) at each commit below. Until #2067 the grid asked hostfxr about R as named, which is how discovery asked then. I made one measurement-only edit: the `KNOWN_WRONG` assertion printed instead of failing, so that each run wrote its manifest. All runs were on x86_64 Linux under `nix develop`.

| Run | Rows differing from the previous run |
| --- | --- |
| `2e5554a^` (before #1917) | 0 against the **night manifest**, so the night's base is reproduced exactly |
| `2e5554a` (#1917) | 28 |
| `3ba7aad^` | 0 |
| `3ba7aad` (#1973) | 20 |
| `b09e233^` | 0 |
| `b09e233` (#2067), grid asking as named | 2 |
| `b09e233`, grid asking about the real path (this port) | 2 (the same 2 rows, hostfxr column only) |
| `origin/main` `15a59e8`, this port | 0; byte-identical to the committed manifest |

28 + 20 + 2 = 50. #2067's two rows move once for the product change and once more for the test change.

### A. `entry-linked`, all 10 versions (#1917): committed → `declined by the model`
`R/sdk/10.0.200` links to `$S/outside/10.0.200`. Since #1917, `lies_as_an_sdk_of_its_name` (msbuild) refuses an SDK whose real path is not under a directory called `sdk`, because a build takes its .NET install from two levels above the real path. hostfxr and the launcher both still run `R/sdk/10.0.200`, so this is a new decline. No commit became wrong.

### B. `sdk-linked-inside`, all 10 versions (#1917): committed (10 and later) / `declined: another answer` (8, 9) → `declined by the model`
`R/sdk` links to `R/sdk-real`. The real path's parent is `sdk-real`, not `sdk`, and the same check refuses it.

### C. `root-named-through-link`, 10.0.11 to 11.0.1 (#1917): committed `$S/R-link/sdk/10.0.200` → committed `$S/R/sdk/10.0.200`
The verdict is the same directory, spelt by its real path, because #1917 makes `running_sdk_dir` answer with the real path. Its rightness is unchanged, since the grid compares by real path.

### D. `root-named-through-link`, 8.0.34 and 9.0.23 (#2067): `declined: another answer` → committed `$S/R/sdk/10.0.200`
Before #2067, discovery asked hostfxr 8 and 9 about `R-link`, and they answered `R-link/sdk/10.0.200`, which did not match byte for byte, so discovery declined. Since #2067 discovery asks about R's real path and commits. The launcher runs that directory, so the row is right. With the grid still asking as named (the `b09e233` named run), the hostfxr column read `[$S/R-link/sdk/10.0.200]`. It now reads `[$S/R/sdk/10.0.200]`, which is what discovery itself sees. On Linux this changes only the column's spelling and not any row's rightness, because the grid compares by real path either way.

### E. `paths-alt-host` and `paths-host-alt-no-host-sdk`, all 10 versions (#1973): `declined: pick outside the host root` → `declined by the model` (10 and later) / `declined: another answer` (8, 9)
Since #1973, a pick in another `sdk.paths` root is no longer refused outright. Instead it is checked:
- **8 and 9**: hostfxr ignores `sdk.paths` and answers `R/sdk/10.0.200`, or nothing when R's `sdk` is empty. That does not match the pick `alt/sdk/10.0.600`, so discovery declines.
- **10 and later**: hostfxr and the launcher do run `alt/sdk/10.0.600`, but `starts_on_a_runtime_of` declines, because the grid's fixture SDK has no `dotnet.runtimeconfig.json` (the log says: "which version it needs cannot be said: …/dotnet.runtimeconfig.json cannot be read"). The grid's reason table (`spell_verdict`'s `WHY`) has no entry for this reason, so the row shows the fallback label "declined by the model". The label is wrong: the decline is the runtime check's. I left the table as the reviewed commit had it, and a reviewer may want a `WHY` entry for "runs on the runtime".

#1447's report guessed #1973 "changed the reason in the two `paths-*-host*` layouts". That guess was right. It put `root-named-through-link` under #1917, which is right only for 10 and later; for 8 and 9 that row moved in #2067 (group D).

## KNOWN_WRONG

Unchanged: 24 entries. Every one is still wrong on `main`, and no other row is (the bidirectional assertion passes).
- `8.0.34`/`9.0.23` × `paths-empty`, `paths-alt-empty`: discovery answers NotFound, while hostfxr and the launcher run `R/sdk/10.0.200`.
- every version × `launcher-linked-no-sdk`, `launcher-linked-pin-refuses`: discovery answers NotFound or VersionNotSatisfied, while the launcher runs `$S/other/sdk/11.0.100`.

I added nothing, so the brief asks for no smallest example.

## Does the reviewed argument still hold on today's `main`?

What I checked:
- **Grading by real path.** Since #1917, discovery commits real paths, and the grid's rightness test canonicalises both sides, so it is unaffected. Group C confirms this: the spelling moved and the rightness did not.
- **How hostfxr is asked.** This was the one restriction that moved (#2067), and the port follows it. On Linux the change alters no verdict. It matters wherever a hostfxr's *answer* about a linked R could name a different directory from its answer about the real path. That case is #1447's link-limit case, which this grid does not lay out.
- **KNOWN_WRONG's comment.** It says hostfxr 8 and 9 ignore `sdk.paths`, and that discovery never asks whether a linked launcher runs from R when it has no pick. Both are still so on `main`: `confirm` is reached only with a pick, and the launcher-linked rows have none.
- **#1973 has lifted a restriction the grid relied on ("never commit outside R").** The grid still grades such a commit correctly: a commit in `alt` is right only where hostfxr and the launcher both name it. But **no row of the grid reaches #1973's commit path**, because the fixture SDK has no `dotnet.runtimeconfig.json` and no `alt/shared/Microsoft.NETCore.App`. So the grid does not test #1973's commits under any hostfxr version. Covering them would need new layouts, which would widen this change, so I didn't add them. That may be worth an issue.
- **#1622 and #1915** (every build started by the host's own `dotnet`; MSBUILD_EXE_PATH declines) moved no row (`2e5554a^` equals the night manifest).

## Mutations

Each was applied to `crates/lsp/src/sdk_discovery.rs` on the port, run with `--test all sdk_host_versions::`, and reverted:

1. **`confirm` skips comparing hostfxr's answer** (`if false && (…)`). The grid fails on its manifest: 4 rows (`8.0.34`/`9.0.23` × `paths-alt-host`, `paths-host-alt-no-host-sdk`) move from `declined: another answer` to `declined by the model`. No commit becomes wrong, because the runtime check still declines (group E).
2. **`confirm` returns `Ok(())` at once.** The grid fails on `KNOWN_WRONG`: six rows become wrong (`8.0.34`/`9.0.23` × `paths-alt`, `paths-alt-host`, `paths-host-alt-no-host-sdk`, each committing `alt/sdk/10.0.600` while hostfxr and the launcher run `R/sdk/10.0.200` or nothing).
3. **The port's own change, reverted** (asking about R as named), measured at `b09e233`: the manifest moves on 2 rows (`8.0.34`/`9.0.23 root-named-through-link`, hostfxr column `R-link/…` against `R/…`).
4. **#2067's product change, reverted** (`b09e233^` against `b09e233`): the manifest moves on the same 2 rows, from declined to committed.

## Commands and results

All under `nix develop --command`, on x86_64 Linux. I ran `cargo test` through `setpriv --bounding-set=-dac_override,-dac_read_search`.

On `15a59e8` plus the port (before the rebase):

| Command | Result |
| --- | --- |
| `cargo test -p borzoi --test all sdk_host_versions::` with the night manifest | fail, as expected: 50 removed, 50 added (above); the `KNOWN_WRONG` check passed |
| the same with `BORZOI_UPDATE_MANIFESTS=1` | pass; manifest identical to the bisect's `main` run |
| `cargo fmt --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi` | pass |
| the same, `-p borzoi-oracle-harness` | pass |
| `cargo test -p borzoi-oracle-harness --no-fail-fast` | pass: 255 unit tests + 8 + 15 + 5 + 1 integration, 6 ignored |
| `cargo test -p borzoi --test all -- sdk_host_versions:: sdk_host_crosscheck:: all_case_groups_are_declared` | pass, 19 |
| `cargo test -p borzoi --no-fail-fast` | pass: lib 1145 (2 ignored), `--test all` 768 (28 ignored), main 0 (2 ignored), doc 1 |
| mutations 1 and 2 | fail as described, then reverted |
| grid at 8 commits (bisect table) | each passed once the manifest updater and the printed assertion were in place |

On the pushed head `6257d33` (after the rebase onto `feefd59`): I reran everything on this head, and all of it passed: `cargo fmt --check`; workspace clippy; both `cargo doc` runs; `cargo test -p borzoi-oracle-harness --no-fail-fast` (same counts as above); `cargo test -p borzoi --no-fail-fast` (lib 1146 with 2 ignored, `--test all` 768 with 28 ignored, which includes `sdk_host_versions::` against the committed manifest, `sdk_host_crosscheck::` and `all_case_groups_are_declared`; main 0 with 2 ignored; doc 1). #2077, the one commit between the two bases, touches nothing in SDK discovery.

## macOS

I could not run anything on macOS. I looked for rows that could differ there:

- **`/private/tmp` and `/var` → `/private/var`**: the grid spells every path from the scratch directory's *real* path (`$S`), names R under it, and since this port asks hostfxr about `realpath(R)`. No row should differ.
- **Case-insensitive file names**: no two names in the fixture differ only by case (`R`, `R-link`, `sdk`, `sdk-real`, `outside`, `outside-sdk`, `other`, `w`, `alt`, numeric version names), and #2054's upper-case check concerns SDK directory names, which here are all digits. No row should differ.
- **The 32-link limit**: the longest link chain in any layout is 2. No row comes near it.
- **One group that could differ: `launcher-linked-*` (20 rows, all in `KNOWN_WRONG`).** Their launcher column (`$S/other/sdk/11.0.100`) depends on the muxer finding its install from its own *resolved* path. On Linux it reads `/proc/self/exe`, which is already resolved. On macOS it uses `_NSGetExecutablePath`, and whether the host then resolves links is something I believe but did not check against the runtime's source. If it does not, those rows run R's own (empty) install, become right, and the test fails on macOS on `KNOWN_WRONG`. **Please run `sdk_host_versions::` on the Mac.**
- The grading set names the same ten versions on both systems (`nix/hostfxr-grading.nix` asserts that each version has both builds), so the keys match. I did not check that the devshell's own hostfxr is the same version on both.

## Not checked

- macOS (above).
- The ignored sweeps (`tools/ci/corpus-sweeps.sh lsp`) and `tools/ci/project-corpus-gate.sh`. The change is tests only, and adds no sweep.
- `cargo test` and `cargo doc` on crates other than `borzoi` and `borzoi-oracle-harness`; clippy covered the workspace.
- Codex, as instructed.

## For a reviewer

- `spell_verdict`'s fallback label "declined by the model" now also covers #1973's runtime-check decline (group E, 18 rows) as well as #1917's link refusals. The manifest is accurate but the label is not. A `WHY` entry would fix that; I left it to keep the port to its claim.
- No row of the grid reaches #1973's commit-in-another-root path (above).
- The commit's `Co-Authored-By` line is `Claude Opus 5.6` as the brief directs. This session ran on Opus 5.5.
