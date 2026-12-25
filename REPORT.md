# #980: our reserved names are held to SDK 11's MSBuild too

- Branch: `claude/reserved-names-sdk-11-980`, commit `75a4f3e3bca8c1bacb9cce54ca1d8cf6947f2298`, one commit on `6e70d189`.
- Source: `f9f426e75`. Test code only.
- **Covers item 1 of the ticket** (SDK 11's reserved list is not graded). Item 2 (the `project` op refusing toolset globals) was closed by #985, as the ticket's comment says. I did not re-check that. With this landed, nothing in the ticket is left that I know of.

## Differences from the reviewed commit: please look at these

1. **`spawn_for_sdk` reads the version and dotnet root from the SDK's real path.** The reviewed version read them from the path as given. `main` has since gained a caller, `an_oracle_pinned_through_a_link_runs_the_sdk_the_link_leads_to`, that names the SDK through a link called `entry`. The reviewed code panics there ("entry is not named by a version").
2. **The released SDK 11 is asked as well.** `main` gained a root holding only the released SDK 11 (`BORZOI_DOTNET_ROOT_SDK11_RELEASE`, #1983). The reviewed commit knew only the root with the prerelease. Leaving the release out would have missed the SDK 11 that users run. It is one more entry in a loop, but it is an addition.
3. The check that an SDK 11 is present is now made for each of the two roots, not once over the whole list.

## Conflict

`crates/msbuild/tests/all/common/mod.rs`: the source branch also had `start_in_project_folder` and `held_body`, from overnight changes that are not on `main`. I left both out and kept `sdk_major`.

## Is SDK 11 there, and does the test fail without it?

The dev shell has 11.0.100-rc.1.26425.128 (`BORZOI_DOTNET_ROOT_SDK11`) and 11.0.100 (`BORZOI_DOTNET_ROOT_SDK11_RELEASE`). Both reserve exactly our names.

`every_installed_msbuild_reserves_our_names` fails, and does not skip, in each of these cases:

| Change | Failure |
|---|---|
| `BORZOI_DOTNET_ROOT_SDK11` unset | "is not set; run under nix develop" |
| `BORZOI_DOTNET_ROOT_SDK11_RELEASE` unset | the same |
| `BORZOI_DOTNET_ROOT_SDK11` pointed at the default root | "must hold an SDK 11" |
| roll-forward disabled in `spawn_for_sdk` | the oracle cannot load `System.Runtime, Version=11.0.0.0` |

Undoing difference 1 fails `an_oracle_pinned_through_a_link…`, as described above.

There is no product change to undo. I did not mutate `MSBUILD_RESERVED_NAMES`: SDK 10 and SDK 11 reserve the same names today, so the existing SDK 10 tests should catch any change to our list. What this adds is notice if SDK 11's list moves.

## Commands

All through `nix develop --command`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

| Command | Result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-msbuild --lib -- -D warnings` | pass |
| `cargo doc` for `borzoi-msbuild`, `-D warnings`, private items, with `--all-features` and without | pass |
| `cargo test -p borzoi-msbuild --test all` on `reserved_global_diff::` and the oracle-pinning tests | first try did not compile (a missing path on `host_fs`), then pass |
| `cargo test -p borzoi-msbuild --no-fail-fast`, first run | **2 failures, caused by my setup** (below) |
| the same, repeated in its own target directory | pass: 1,658 unit, 438 integration (45 ignored), 1 doc |

The two failures were `fsproj_environment_diff::certain_environment_reads_are_exact` and `generated_environment_snapshots_are_certain_implies_exact`, both committing `$(1FOO)`. That run shared a target directory with another worktree, in which I had deliberately turned off the environment name filter. Cargo named the artifacts alike and linked the mutated library. The clean run passes both.

`main` moved to `8d072e9a` during the work. I did not rebase. All three branches of this session merged into it without conflict; the merge passes clippy for this crate and the `reserved_global_diff` tests.

## Not checked

- The ignored corpus sweeps.
- SDK 8's reserved names. The SDK 8 roots are still not asked.
- macOS.

## Left alone

`flake.nix` says in two comments that the net10 oracle cannot load SDK 11's MSBuild. That is still true without roll-forward, which only `spawn_for_sdk` sets.
