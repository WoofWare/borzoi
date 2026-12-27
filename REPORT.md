# Report: #2032, restarted with plain closures only

- **Commit:** `458cd0e` on `claude/plain-framework-producers-2032`, one commit on `origin/main` `1880a1e`.
- **Restart:** this restarts `claude/producer-framework-is-the-builds-2032` (round 1 reviewed as `9d7eb8f`; the branch is kept at `d258d42`, with its `Build` type and one-walk design). That branch took one round. This is round 1 of the restart.
- **Report branch:** `claude/cloud-report/2032`. The earlier report is in this branch's history.

## The claim

The sidecar is asked for a C# reference only where every build of every project in its closure is plain: its alias is the framework it really targets, with no platform. There, choosing builds by alias is NuGet's choosing by framework, so `main`'s rule is right.

One further decline:

- **Built twice.** A project of the closure that the entry's own build references (its recorded framework) as another build than the closure's. MSBuild builds that project twice, and the sidecar emits one.

Each declined reference is unread, with its reason. A reference whose own assets file doesn't read is asked of the sidecar as on `main`, which refuses its empty closure.

**What changed in the code** (157 lines added and 18 removed outside the tests, under the 200 you expected):

- `project_assets::builds_are_plain(project)` reads each `project.frameworks` entry from the project's own assets file. The alias is `targetAlias`, else the key. The effective framework is `framework`, else the key. That covers both SDKs' shapes.
- `semantic::csharp_build` is the per-reference part of `plan_csharp_builds`, factored out with the checks added.
- `planned_csharp_build` (`test-support` only) lets the differential hold the plan itself.
- The #2232 non-claim is written beside the claim.

`main`'s walk (`entry_ref_tfms`, `resolve_transitive_project_tfms`, `pick_producer_tfm`), its plan, its fallback, and every path and lookup in them are untouched.

## In the plain domain nothing changes from main

- **The grid's rule:** every plain cell must be named as MSBuild builds it, or declined for a reason `main` declines it for: no producer TFM, an unknown platform, or a closure without the reference itself, which the sidecar refuses on `main` (`MissingProjectTfm`; the grid counts such a plan as unread). Losing a plain cell to the plainness check or the two-builds check fails the test. None did.
- **Finding 2 (SDK 8's key and alias):** `sdk_8_s_assets_files_read_alike` runs the grid on SDK 8.0.425, for consumers `net8.0` and `net8.0-browser` and producers from `net8.0`, `netstandard2.0`, `netstandard2.1` and `net8.0-browser`: 31 cells, 12 named (all MSBuild's), 12 declined as `main` declines, 7 not plain (none named), 1 incompatible. `builds_are_plain` reads the key-as-framework shape, and `main`'s own lookups are untouched.
- **Finding 3 (long names in `targets`):** `netstandard2.1` is in that same run, since SDK 8 keys its `targets` by `.NETStandard,Version=v2.1`. Plain producers with it are named, by `main`'s unchanged lookup. `builds_are_plain` reads only `project.frameworks`, not `targets`.
- **Finding 5 (linked folders):** `a_linked_folder_reads_its_references_beside_its_real_directory`. `ws/Mid` links to `vault/Mid`, which references `../Deep`. A decoy `ws/Deep`, where `ws/Mid/../Deep` would lead read by its text, declares a browser build. The plan names Mid and Deep as MSBuild does (`net10.0`, `net10.0`), reading `vault/Deep`; reading the decoy would have declined as not plain. One fact for you: restored *through* the link, Mid's own restore records no references at all (`restore.rs` documents this: NuGet drops relative references of a project reached through a symlinked directory), so the test restores Mid by its real path too.

## Finding 1, in the plain domain

**Yes, two builds of one project can be chosen with every build plain.** Take App (`net10.0`) → X (`net8.0`) → Deep (`net8.0;net10.0`):
- X's build takes Deep's `net8.0`;
- App's build takes Deep's `net10.0`, through the transitive reference the SDK adds;
- so MSBuild builds Deep twice, and compiles App against `net10.0`.

`main` serves X's plan, whose closure holds Deep's `net8.0`, so App's env reads Deep's `net8.0` metadata. That is wrong.

Your shape (App `net10.0` → Mid `net8.0;net10.0` → Deep, with Mid also reached through a `net8.0`-only project) is the same pattern one level up: Mid is built twice.

**The fix is a few lines.** For each project of a reference's closure, compare its build there with the framework the entry's own restore recorded for it (`project_ref_tfms`, the entry's view). Where they differ, decline. For plain builds the recorded framework is the alias, so the comparison is exact.

`a_project_the_entry_builds_otherwise_is_not_served` holds it against real builds both ways:
- Deep `net8.0;net10.0` is built twice, and X is declined (`CSHARP_CLOSURE_BUILT_TWICE`);
- Deep `net8.0` only is built once, and X is named with Deep `net8.0`.

Two limits:
- It compares against the entry's own view only. A project two *C#* projects inside one closure choose differently is decided by the reference's own restore, which records one; the sidecar emits that one, and I haven't checked what MSBuild does there.
- Where our own restore clears the entry's recorded frameworks (#2029), there is nothing to compare, as on `main`.

## The grid against real builds

`producer_framework_msbuild_diff`, offline, with the browser platform.

**Setup.**
- **Consumers** (F#): `net10.0`, `net8.0`, `net10.0-browser` (1.0), `net10.0-browser` at 3.0, `net8.0-browser`, and a custom alias `app` (browser 2.0).
- **Producer builds:** `net8.0`, `net10.0`, `netstandard2.0`, browser at its default and at 2.0, `net8.0-browser`, `banana` (`net10.0`), and `NET8.0`.
- **Two Apps per consumer:** one referencing every producer, and one referencing only the plain producers. `main`'s entry recovery is all or nothing, so a non-plain producer beside a plain one can leave the plain one unrecovered.

| Run | Graded | Named, all MSBuild's | Declined as main declines | Not plain, none named | Incompatible, none named |
|---|---|---|---|---|---|
| Pairs, ordinary suite | 206 | 51 | 17 | 138 | 34 |
| Whole grid, ignored | 454 | 60 | 20 | 374 | 56 |

**What declining costs outside the domain.** With the plainness check removed, the plan (`main`'s, with this change's other two declines) names 86 of the whole grid's non-plain cells: 72 MSBuild's build and 14 another. So the domain gives up 72 right answers to remove 14 wrong ones. That is the trade you ruled on.

**`SetTargetFramework` (#2232), two pins:**
- On the entry's reference: a real build takes the metadata's `net8.0`, and the graph never follows the reference.
- Inside a C# closure, pinned as the known gap: Mid's `net10.0` references Deep with `SetTargetFramework="TargetFramework=net8.0"`. MSBuild builds Deep `net8.0`; the plan names the `net10.0` the restore recorded.

**Mutations**, each restored:

| Mutation | Result |
|---|---|
| No plainness check | 24 cells wrong in the pairs grid, 3 in the SDK 8 run: non-plain producers named |
| No two-builds check | `a_project_the_entry_builds_otherwise_is_not_served` fails |

## Not checked

- The Windows platform: it needs a feed.
- RID-specific targets.
- macOS.
- The whole-project gate.
- Two C# projects within one closure choosing a third differently (above).

## Commands

All under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

1. `git checkout -b claude/plain-framework-producers-2032 origin/main` (`1880a1e`), pushed empty.
2. `cargo test -p borzoi --test all -- producer_framework_msbuild_diff:: --nocapture`. The first run failed in two ways, both fixed:
   - Non-plain producers were named. `main`'s fallback names the entry's recorded `net10.0` for a `banana`-only producer, its closure lookup fails, the map comes back empty, and my check over the map saw nothing. The fix checks the reference's own builds too.
   - The linked-folder test passed the link path, where the plan is handed canonical paths.

   The second run failed only the linked-folder test: Mid's restore through the link records no references (above). After that fix, all pass.
3. The whole grid (`--ignored`): as in the table.
4. The two mutations, and a count of what the plan names outside the domain without the plainness check: 72 right, 14 wrong.
5. The first gate run, on `4e91091`, failed in two places:
   - The docs: `planned_csharp_build` linked to the private `csharp_build`.
   - Three lib tests (`csharp_references_opted_into_drive_the_sidecar`, `changing_the_csharp_references_option_drops_cached_envs`, `a_recorded_framework_is_built_only_for_an_entry_with_no_platform`). Their C# producers have no assets file of their own, and I had added a decline before the sidecar is asked for an unknown closure. `main` asks the sidecar, which refuses.

   The outcome was the same (unread), but the sidecar was no longer started, which those tests pin, and you asked that nothing change from `main` there. So I dropped that decline: a reference whose own file doesn't read now goes the way it does on `main`. The grid's helper counts a plan whose closure lacks the reference as unread, as the sidecar refuses it. The tallies didn't move.
6. The gate on `458cd0e`, all passing:
   - `cargo fmt --check`;
   - workspace clippy with all features;
   - `borzoi` docs with `-D warnings`;
   - `hostile::`;
   - `cargo test -p borzoi`: lib 1216 passed, `tests/all` 793 passed;
   - the whole grid: 454 / 60 / 20 / 374 / 56;
   - `bash tools/ci/corpus-sweeps.sh lsp`.

   After the reference check changed, the no-plainness mutation was run again on this commit: 24 cells wrong in the pairs grid and 3 in the SDK 8 run, as before.
