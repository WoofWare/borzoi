# Report: #1531, "reference_set_msbuild_diff cannot see a wrong file of the right identity, and no fixture project is strong-named"

- Branch: `claude/reference-set-files-and-tokens-1531`
- Commit: `88e2e56aa3064ef46ef322cef6ca3466ea715236`, the only commit on top of `origin/main` at `6e70d189`. `main` has since gained `2d89a663` and `616014e0`, which touch only `crates/assembly`, `crates/sema` and `docs`; the branch merges with them cleanly and I did not rebase.
- Ported from: `78a3ad014` on `claude/night/fix-lsp-project-refs`
- Result: ported, and every check run passes.

**Only a test file changes** (`crates/lsp/tests/all/reference_set_msbuild_diff.rs`), so a user would notice nothing. The stricter comparison found no product fault: every existing fixture also agrees with MSBuild on files, and nothing new is pinned.

## Conflicts, and what the commit relied on

Both conflicts have one cause. An earlier commit on the night branch, `83ef1c7a` ("a project reference's contribution is exact only where it is the build's", #1189), changed this file, and `main` does not have it. The part of the ported commit that sat on it is only a rename of two calls, so nothing in the claim of #1531 needs #1189.

1. **`server_workspace()`**, a helper #1189 split out. Dropped: `main` builds the workspace inside the function that is now `our_reference_dlls`, and that stays. The renamed `both_references` beside it is kept.
2. **`fsharp_reference_output_assembly_vocabulary_matches_msbuild` and `fsharp_output_item_type_matches_msbuild`.** #1189 rewrote the first and added the second, and both expect its product change. I kept `main`'s version of the first, with only the call renamed to `matching_references`, and left out the second, which is #1189's test. **When #1189 is ported, its tests must use the new names (`both_references`, `matching_references`).**

This is why the group has 23 tests here and 24 in the original commit's message. No test on `main` was removed or weakened.

## One sentence that is now too broad

The module's documentation says "both SDKs the devshell installs bundle one `Microsoft.NETCore.App.Ref` (10.0.12)". On today's `main` the devshell also exports SDK 11 installs, under roots of their own. The conclusion still holds, because the fixtures use only `DOTNET_ROOT`. I noticed this after pushing the commit, and changing it would have needed a second commit or a force-push, so it is left as it was reviewed. Suggested replacement:

```
//! - **Which framework pack of several patch releases**: the devshell's
//!   `DOTNET_ROOT`, which every fixture is built and read with, holds one
//!   `Microsoft.NETCore.App.Ref` (10.0.12), so no fixture offers our locator
//!   a choice between patch releases.
```

## Does the argument still hold on today's `main`?

- `DOTNET_ROOT/packs/Microsoft.NETCore.App.Ref` holds only `10.0.12`, so there is still no choice of patch release for a test to grade. That fault from the ticket stays uncovered; the ticket's alternative, a copy of a producer's output, is the one planted.
- The sidecar still writes under `obj/borzoi/csharp-sidecar`, which is how the test tells a C# project's DLL.
- The SDK still turns reference assemblies on by default from `net7.0` for F# and `net5.0` for C#, as the documentation says (`Microsoft.NET.TargetFrameworkInference.targets`, SDK 10.0.401).
- `main` recently changed how package DLLs are read (#2014), how assets-file paths are read (#829) and which C# references are left unread (#2033). The whole group passes with all three.

## Commands and results

All through `nix develop --command`. `S` stands for `setpriv --bounding-set=-dac_override,-dac_read_search`.

| Command | Result |
|---|---|
| `cargo fmt --check` | pass |
| `S cargo test -p borzoi --test all reference_set_msbuild_diff::` | 23 passed, 0 failed |
| `S cargo test -p borzoi --lib` | 1145 passed, 0 failed, 2 ignored |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi` | pass |

No other test group uses this file's helpers: they are private to the module, and nothing else refers to it but comments and docs.

## Planted faults

There is no product change to undo, so I broke the comparison and put it back.

| Fault | Result |
|---|---|
| No reference carries its file's path (what `main` does today) | only `a_copy_of_the_right_assembly_elsewhere_diverges` fails; the other 22 pass |
| Our side's public-key token is lost on C# project references | only `public_signed_producers_match_msbuild` fails, showing `PublicKeyToken=51407ea607268f3f` against `null`; the other 22 pass |

The first new test also plants faults itself: it swaps our `Lib.dll`, `System.Runtime.dll` and `FSharp.Core.dll`, one at a time, for an identical copy elsewhere.

## For the reviewer

- Two C# projects of one identity are one key, so one of them missing on our side would not show. The documentation says so.
- `docs/completed/fsproj-project-graph-plan.md` still says this test compares "assembly simple-name sets". That was already out of date on `main`, so I left it.

## Not checked

- The rest of `borzoi`'s integration tests, the ignored sweeps and `project-corpus-gate.sh`: nothing they run changes.
- macOS, where the group also runs. The paths on both sides are canonicalised, so `/tmp` and `/private/tmp` should compare equal, but I have not seen it run there.
- No codex review was run, as the brief asks.
