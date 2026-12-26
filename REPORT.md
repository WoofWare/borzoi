# Report: #1303 (with #1238), blocked on a prerequisite that `main` lacks

- **Status: stopped, not landed.** `claude/absent-sdk-1303` stays as pushed empty, at `origin/main` `a6b183f`. The work so far is one commit, `c642efb`, on `claude/absent-sdk-1303-wip`, on `origin/main` `8b90ee6`. It is not finished, and its tests fail as below.
- **Why.** `0ba0e3d12` is S4 of the #1300 plan, and stands on S3, `88f2398` ("lsp: name the host root whatever sdk.paths lists"). S3 is on `origin/claude/night/train-lsp` and **not on `main`**. Without it, a `global.json` whose `sdk.paths` doesn't list `$host$` leaves the host root unnamed. `confirm_absence` then has no hostfxr to ask, so every such absence declines. Three tests fail. Two are `main`'s own (`empty_paths_list_returns_not_found`, `version_not_satisfied_unions_available_across_roots`) and one is the port's (`an_absence_under_sdk_paths_needs_a_release_hostfxr`). Each expects `NotFound` or `VersionNotSatisfied` and gets "discovery named no install root whose hostfxr to ask". Making them pass without S3 would mean weakening them to "declines", which BRIEF rules out, so I stopped.
- **`main` hasn't solved it.** It has no `confirm_absence`: an absence is still the model's.

## What you need to decide

1. **Port S3 first, as its own change, then this on top.** S3 is 247+/48− over 6 files. It is not a clean fit: `main` has since landed #1664 ("commit an SDK picked in another `sdk.paths` root where the host starts it") and #1447 ("ask hostfxr about the install its launcher runs from"). S3's "a pick in a relative root that is not R still declines, now as outside the host's install" and its `dotdot_reads_alike` / `is_the_host_root` guards were written against the earlier `confirm`, which #1664 replaced. Porting it means deciding which of its guards still hold under #1664. That's a design question, not a conflict.
2. **Or land 1303 without S3**, with those absences declining. That is sound, but it changes three asserted verdicts from a commit to a decline, so it needs your word. It also costs a commit where `main`'s answer is right for hostfxr 10+, though `main`'s answer for `paths: []` is wrong under hostfxr 8 and 9 (`KNOWN_WRONG` rows `8.0.34 paths-empty` and `9.0.23 paths-empty`).

## What the WIP commit has (for whichever way you choose)

**Conflicts resolved against `main`:**
- **`sdk_discovery.rs`:** `main`'s `confirm` (#1447's `host_install` from `launcher_runs_from`, #1664's runtime start) is kept. It takes the overnight commit's `self.asker(…)`, and its `ask_hostfxr` becomes the overnight commit's `hostfxr_question`, taking `host_install`.
  - `confirm_absence` calls `launcher_runs_from(root)` for the install, and asks hostfxr about that install's real path, as `confirm` does.
  - The overnight commit's side also carried S3's `dotdot_reads_alike` / `is_the_host_root`, which `main` doesn't have. I dropped them.
- **`sdk_host_versions.rs`:** `main`'s 16 layouts plus the overnight commit's two new ones (`paths-alt-empty-pin-refuses`, `paths-alt-pin-refuses`), so 18. S3's `paths-host-by-path` layout is dropped. `KNOWN_WRONG` is deleted, as in the overnight commit.
- **`boundaries.tsv`:** `main`'s row, saying eighteen layouts.
- **`sdk_discovery/tests.rs`:** the overnight commit's side, with `main`'s observer constructor.
- **The manifest:** I took `main`'s, which still has to be regenerated and every moved line explained. Not done: I stopped first.

**The review's P2, done and shown:**
- `a_committed_pick_is_the_directory_hostfxr_resolves` (`sdk_host_crosscheck.rs`) now requires hostfxr's answer, for a committed absence, to be `finds_no_sdk`: return code `0x8000809b` **and** no directory. Before, it only required no directory.
- New: `only_the_hosts_own_failure_confirms_an_absence`. On an install with an empty `sdk/`:
  - the genuine hostfxr's answer is `finds_no_sdk`, and discovery commits `NotFound`;
  - then the stand-in helper answers each of four return codes (`0x8000809b`, `0`, `1`, `0x80008096`) × no directory, one, or two, plus no answer and garbage: 14 answers;
  - only `0x8000809b` with no directory commits `NotFound`, and every other answer declines, naming that the host did not confirm it.
- With `confirm_absence`'s return-code check removed, it fails on the review's case: `0x0 with 0 directories: Err(NotFound)`. Both tests pass on the WIP.

## Commands run

All under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

1. `git worktree add … -b claude/absent-sdk-1303 origin/main`, pushed empty; `git cherry-pick 0ba0e3d12`: conflicts in five files, resolved as above.
2. Rebased onto `8b90ee6`: clean. `cargo fmt`.
3. `cargo test -p borzoi --lib -- sdk_discovery`: 73 passed, 3 failed (the S3 dependency above).
4. `cargo test -p borzoi --test all -- sdk_host_crosscheck::only_the_hosts_own_failure_confirms_an_absence sdk_host_crosscheck::a_committed_pick_is_the_directory_hostfxr_resolves`: 2 passed; with the mutation, the first failed as above.

## Not checked

Everything else: the grid (`sdk_host_versions`) and its manifest, the `ifdef_`, `sdk_`, `fsproj_` and `restore` groups, clippy, docs, and the sweeps. I stopped at the first sign the claim needs S3.
