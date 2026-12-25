# Report: #1447, ask hostfxr about the install its launcher runs from

- Branch: `claude/either-hostfxr-spelling-1447`
- Commit: `51de67093ba070633f4eea9d78d8911901b8a2ca`, one commit on `7e422d8e`, which was `origin/main` when I rebased. `main` moved during the checks; the branch still merges cleanly, and I did not rebase again.
- Replaces: `6f4e5633`, the port of `d6556679e` that accepted two spellings
- Files: `crates/lsp/src/sdk_discovery.rs`, `crates/lsp/tests/all/sdk_host_crosscheck.rs`

**Result: the simpler fix works, and every requested check passes.** Codex has not seen this version.

## What changed

`confirm` already computes R's real path, to check that R's launcher runs from it (`launcher_runs_from`). `ask_hostfxr` now takes that path and uses it for the `host/fxr` listing, the library and the root hostfxr is asked about. The one spelling `main` accepts, `realpath(root/sdk)/<entry>`, is unchanged. The second spelling, `in_host_install` and their tests are gone. The rest of the product diff is comments.

My earlier argument was that both spellings name one directory. That was true and not enough: it did not show that the launcher runs that SDK.

## What stops it accepting a folder hostfxr did not pick

hostfxr must return success and exactly one directory, byte for byte `realpath(root/sdk)/<entry>` for the root the pick was made in. It is now asked what the launcher asks: its library from R's real path, about R's real path, for the project directory's real path. Anything else declines.

## The Codex finding

Reproduced on Linux: an install whose `10.0.200` is reached through 40 links and which also holds a plain `10.0.100`. Named through one more link, under hostfxr 8.0.34 and 9.0.23:

| Version of the code | Discovery | Launcher runs |
| --- | --- | --- |
| previous port `6f4e5633` | commits 10.0.100 (wrong) | 10.0.200 |
| this commit | declines | 10.0.200 |

## The questions you asked

**Must discovery also read the install through its real path?** Not for a pick to be right. An extra link can only hide entries. If it hides the one hostfxr resolves, discovery picks something else, the two disagree, and the pick declines. The cost is a decline at the link limit. There is one related fault, already on `main`; see "A fault this does not fix".

**Does anything read R's spelling as named?**

- Recorded observations: the hostfxr question now records the real path. `read_checks` asks a recorded question again as recorded. A link in R that moves is still seen, because `launcher_runs_from` reads R's real path through the observer.
- `$host$`: discovery still expands it to R as named. hostfxr expands it itself, now to the real path, as under the launcher.
- Properties handed to the evaluation: unchanged. The SDK's paths have been real paths since #1917, and `roots()` still gives R as named.
- Messages: a decline that names `host/fxr` or the library now shows the real path.

**Does hostfxr 10 and later have the fault on `main`?** No. With `main`'s product file, the new test fails only for 8.0.34 and 9.0.23, and only because a linked root declines. At the link limit 10 and later already disagree with discovery and decline. `main` has no wrong commit under 8 and 9 there either: every linked root declined. The commit message says nothing changes for 10 and later.

**What still declines?**

- Homebrew's layout, a `DOTNET_ROOT` that goes through a link, now **commits** under 8 and 9. I tested that layout, not Homebrew's own build.
- An `sdk` folder that is itself a link still **declines** under 8 and 9, which leave the link in their answer. `main` declines it too. The previous port committed it, correctly, so this is one layout fewer than before. The new test pins it.
- With `sdk.paths`, a pick in another root declines under 8 and 9, which answer R's own SDK.

## The test

`a_linked_host_root_changes_no_pick_under_any_graded_hostfxr` replaces the previous grading test. For each library in `BORZOI_HOSTFXR_GRADING` it crosses:

- how the install holds its newest SDK: plainly, at the link limit, or in a linked `sdk`;
- the install named by its real path or through a link;
- the pick in the install, or in an `alt` listed before it.

The reference is what the install's launcher says it runs (its host trace) with that library installed. A committed SDK must be the one the launcher runs, and each case's verdict is pinned, declines included. The limit is 40 links on Linux and 32 on macOS. The test checks its own fixture: the SDK is readable by the real path and not through the link.

The launcher binary is the devshell's in every case; only the hostfxr library varies.

## Commands and results

All ran on `51de6709` under `nix develop --command`, on x86_64 Linux. The `cargo test` runs also went through `setpriv --bounding-set=-dac_override,-dac_read_search`.

| Command | Result |
| --- | --- |
| `cargo fmt --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi` | pass |
| `cargo test -p borzoi --no-fail-fast` | pass, by target below |

- Unit tests: 1142 passed, 2 ignored. All 73 `sdk_discovery` tests passed.
- `--test all`: 764 passed, 28 ignored. This covers all 17 `sdk_host_crosscheck` tests and every other `sdk*` and `host*` group. The only ignored test in those groups is `host_launcher::every_layout`, a child-process entry point.

## Mutations

Each failed the new test and no other, 1 of 17. Both were restored before the runs above.

1. **`main`'s product file.** Fails under 8.0.34 and 9.0.23: the plain install named through a link declines.
2. **The previous port's product file (`6f4e5633`).** Fails under 8.0.34 and 9.0.23: it commits the older SDK at the link limit. It also commits the linked `sdk`, which is right but not what the test now pins.

**No test that `main` already had catches either.**

## A fault this does not fix

If the link in R's name hides **every** SDK in the install, discovery answers `NotFound`, while the launcher runs one. hostfxr is not asked when there is no pick. I measured the same answer with `main`'s product file, so it is not from this change. By the same reasoning a pin that only a hidden SDK meets would give `VersionNotSatisfied`; I did not test that. Reading R through its real path in discovery should fix both. It would be a change of its own, so I left it.

## Cross-check against #1437's grid (not committed)

I ran `e69b0244`'s test with the night manifest again, then removed them.

- The rows that disagree with hostfxr or the launcher are exactly that test's `KNOWN_WRONG`. This change adds none.
- `root-named-through-link` commits under 8.0.34 and 9.0.23, and the launcher runs that directory.
- 50 rows differ from the night manifest, as in my first report. From reading the code, not bisecting: #1917 moved `root-named-through-link` (spelt by its real path), `sdk-linked-inside` and `entry-linked` (now declined by the model); #1973 changed the reason in the two `paths-*-host*` layouts. None looks like Linux against macOS.
- Whoever ports #1437: its grid asks hostfxr about R **as named**. It should ask about the real path, as discovery now does.

## Conflicts

I rebuilt the change on current `main` rather than replaying the old commit, so there were none to resolve. `sdk_host_versions.txt` is still left out: it belongs to #1437, which is not on `main`.

## Not checked

- macOS, including the 32-link limit there. The finding came from macOS, so please run the new test on it.
- Homebrew's own `dotnet@8`.
- The ignored sweeps (`tools/ci/corpus-sweeps.sh lsp`) and `tools/ci/project-corpus-gate.sh`.
- `cargo test` and `cargo doc` for the rest of the workspace. Clippy did cover the workspace.
- Codex, as instructed.

## Smaller note

`flake.nix` says `dotnet-sdk-sdk8-1xx` is unwrapped because hostfxr 8 spells a linked root another way (#1447). That may no longer be a reason to unwrap. I left it alone.
