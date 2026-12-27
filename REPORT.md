# #2278, point 1: `Properties` on a project reference

- **Branch:** `claude/reference-properties-metadata-2278`, one commit, `70c5b53`, on `origin/main` `350c866`.
- **Status:** gated and pushed. Ready for Codex.

## First, a real build: is it wrong for F#? Yes

SDK 10.0.401, in the devshell. Lib is F#, `net8.0;net10.0`, with code under `#if RELEASE` and `#if NET10_0_OR_GREATER`. App is F# `net10.0`. Each App was restored, then built with `dotnet build -t:Build -getItem:ReferencePath`; the table lists what App's build compiles against of Lib.

| App's reference to Lib | App compiles against |
|---|---|
| plain | `Lib/bin/Debug/net10.0/Lib.dll` |
| `Properties="Configuration=Release"` | no Lib at all: `Properties` drops `TargetFramework`, so Lib's outer, multi-framework build runs and gives no output |
| `Properties="TargetFramework=net8.0"` | `Lib/bin/Debug/net8.0/Lib.dll` |

The walk took a `Properties` edge for an ordinary one. So, with Lib's ordinary `net10.0` Debug output on disk (as a user's own build of Lib leaves it), borzoi read `Lib/bin/Debug/net10.0/Lib.dll` where App compiles against something else, or nothing. The test below shows it with a single-framework Lib for the configuration row, where App compiles against Lib's Release build.

## Then the test, then the fix

**Test:** `reference_set_msbuild_diff::fsharp_reference_properties_metadata_matches_msbuild`. Two rows, each a real build, with Lib built alone first so that its Debug output exists:
- `config`: Lib `net10.0` only, `Properties="Configuration=Release"`. MSBuild compiles against `Lib/bin/Release/net10.0/Lib.dll`.
- `tfm`: Lib `net8.0;net10.0`, `Properties="TargetFramework=net8.0"`. MSBuild compiles against `Lib/bin/Debug/net8.0/Lib.dll`.

Each row requires our set to be MSBuild's less Lib (nothing ours-only), and the entry node to be `references_incomplete`.

**Before the fix** it failed: `config: ours-only (we fabricate): ["Lib, Version=1.0.0.0, ... at …/Lib/bin/Debug/net10.0/Lib.dll"]`.

My first version of the test had a multi-framework Lib in the `config` row. That failed on its own precondition, because MSBuild then compiles against no Lib at all; the test now uses a single-framework Lib there.

**Fix:** `Properties` joins `is_unmodelled_significant_reference_metadata` (`crates/msbuild/src/evaluator/item_pass.rs`). An edge carrying it contributes no edge, inexact, as `AdditionalProperties` and `UndefineProperties` already do. The evaluator's own tables of these names gain it:
- `ResolvedItem::unmodelled_reference_metadata`'s doc (`lib.rs`);
- `unmodelled_significant_reference_metadata_is_captured` (`src/tests.rs`);
- `BY_PRESENCE` in `fsproj_project_reference_read_diff.rs`.

After the fix, the new test and both msbuild tests pass.

## Points 2 and 3 of the issue: real builds only, as asked

Same Lib and App. These are MSBuild's answers. I didn't run borzoi's side for these, or change anything.

| case | App's references / properties | App compiles against (`ReferencePath`) |
|---|---|---|
| plain (control) | `Lib` | `Lib/bin/Debug/net10.0/Lib.dll` |
| 2: two references, one `SetConfiguration` | `Lib`, and `Lib SetConfiguration="Configuration=Release"` | `Lib/bin/Release/net10.0/Lib.dll` |
| 2: two references, one `AdditionalProperties` | `Lib`, and `Lib AdditionalProperties="TargetFramework=net8.0"` | `Lib/bin/Debug/net8.0/Lib.dll` |
| 3: `ReferringTargetFrameworkForProjectReferences` | App sets it to `.NETCoreApp,Version=v8.0`; `Lib` | `Lib/bin/Debug/net8.0/Lib.dll` |
| 3: `NuGetTargetMoniker` | App sets it to `.NETCoreApp,Version=v8.0`; `Lib` | `Lib/bin/Debug/net8.0/Lib.dll` |

So for F# projects too, each moves App off Lib's ordinary `net10.0` Debug build. Each build exited 0.

From reading the code, not running it: for point 2 the walk keeps the plain edge and drops the other, which marks the entry incomplete but still reads the ordinary build. For point 3 nothing in the walk sees either property. So borzoi very likely reads `Lib/bin/Debug/net10.0/Lib.dll` in all four. The issue's suggested declines for 2 and 3 would close them; that's for a later change.

## Gate

On `5fe0270` (on `fb13839`), all under `nix develop`:
- passed: `cargo fmt --check`; `borzoi-msbuild`'s featureless clippy and docs (`cargo clippy -p borzoi-msbuild --lib`, `cargo doc -p borzoi-msbuild --no-deps --document-private-items`); `borzoi` and `borzoi-msbuild` docs with `-D warnings`; `cargo test -p borzoi-msbuild` (1670 + 454); `cargo test -p borzoi` (1232 + 788); `bash tools/ci/corpus-sweeps.sh msbuild lsp`;
- failed: workspace clippy, on one line of the new test, which read a file with `std::fs::read_to_string` where the crate wants `host_fs`. Fixed, and rerun clean.

Then `origin/main` moved twice:
- To `73ae41f` (#2283 among others): rebased without conflict, and reran fmt, workspace clippy, `cargo test -p borzoi-msbuild` (1670 + 454) and `cargo test -p borzoi` (1233 + 790). All passed.
- To `350c866` (#2280, `lsp`): rebased without conflict, as `70c5b53`, and reran workspace clippy, `reference_set_msbuild_diff::` (33 passed) and `borzoi-msbuild`'s unit tests (1670). Both passed. The full `borzoi` suite and the sweeps weren't rerun on this last base.

The whole-project gate wasn't run. It needs the corpus materialised, which means cloning repositories outside this session's scope; it may move answers for F# projects whose references carry `Properties`, now unread.
