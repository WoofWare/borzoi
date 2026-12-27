# Report: #2032, restarted with plain closures only

- **Commit:** `4535061` on `claude/plain-framework-producers-2032`, one commit on `863d1f4`, which main has moved past. Round 6, held back from review pending an independent design review: see Round 6 below. Round 5's final state was `1c34e46`, reviewed as `3a73a0f`. Earlier rounds:
  - round 1: `458cd0e`, reviewed as `b03561f`;
  - round 2: `0a26f85`, reviewed as `5847e02`;
  - round 3: `79d1300`, reviewed as `5729aaf`;
  - round 4: `4614e61`, reviewed as `fc4083b`.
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

## Round 2: the first review's three findings

I started from `b03561f`, the signed `458cd0e` with an identical tree, and kept its credit lines. The change is amended in place to `0a26f85`, still one commit, rebased onto `c914fea`.

### 1. Every project in the closure is built once (P1)

**Reproduced.** In App `net10.0` → X `net10.0` → Y `net8.0` → Deep `net8.0;net10.0`, App and X record Deep as `net10.0`, and Y builds against Deep's `net8.0`. The plan accepted X, so the sidecar would substitute Deep's `net10.0` into Y.

**The rule.** The plan's choice of builds is unchanged; it is `main`'s, now named `csharp_build_by_alias`. `csharp_build` keeps a plan only where, for the entry and for each member at the build the plan gives it, every project that build references is the plan's build of that project.

What each build references comes from the project's own restore: `project_assets::recorded_project_frameworks(project, build)` reads its `targets` entry for that build through `main`'s own `enumerate_one_for_tfm`, so a long `targets` key is found. That list covers the project's own references and the transitive ones the SDK adds, recorded as the build MSBuild chooses for them. The review's App and X recording Deep at `net10.0` is that.

A member whose own file doesn't read, or which records a project the closure leaves out, declines too. The reason string, `CSHARP_CLOSURE_BUILT_TWICE`, now says all of this.

**Held to real builds.** `every_project_of_a_named_closure_is_built_once` checks two things:
- where a plan is named, every build that reads a project of its closure chooses the same build of it, the plan's: App's build and each member's at its planned build, as reported by `PrepareProjectReferences`;
- where a plan is declined for a project not built once, MSBuild really does build some project of the alias-only plan's closure twice.

| Case | Expected | Result |
|---|---|---|
| App → X (`net8.0`) → Deep (`net8.0;net10.0`) | X declined | declined |
| The same, Deep `net8.0` only | X named | named |
| App → X (`net10.0`) → Y (`net8.0`) → Deep (the review's chain) | X declined | declined |
| The same, App also referencing Y | Y declined, and X declined too | both declined |
| Diamond App → A, B → Deep, both `net10.0` | both named | both named |
| Diamond with B `net8.0` | B declined, A named (Deep `net10.0`, as App and A take it) | as expected |

**The property.** `a_named_closure_builds_each_project_as_every_referrer_chooses`, a fixed-seed generator over 80 graphs of two to five plain C# projects, with builds from `net8.0`, `net10.0` and `netstandard2.0` and forward edges only. Each project's assets file is written as a restore records it: for each build, every reachable project at the build `borzoi_nuget`'s `get_nearest` picks for it. For each of an F# entry's references, the plan is either declined, or builds every project of its closure as every build referencing it chooses (the entry's, and each member's at its planned build). Both outcomes occur.

**Mutation:** without the per-member check, keeping the entry's, both fail.
- The property: a plan builds a member whose build takes another project as another build.
- The real-build chain test: "X's plan builds Deep as net10.0, which MSBuild builds as each of these".

### 2. The linked folder, asked of MSBuild through the link (P2)

Through `ws/Mid/Mid.csproj`, the path App references, MSBuild resolves Mid's `../Deep` beside the link, so the decoy `ws/Deep` is built. I made the decoy plain `net8.0` so App's build succeeds and there is an answer to hold.

Restored through the link, Mid's own restore drops the relative reference and records none. So `main`'s plan, and this one (the test checks they are equal), names Mid with a closure holding no Deep. The sidecar opens `vault/Mid`, finds `vault/Deep` among its references, and refuses the closure (`MissingProjectTfm`), so the reference is unread.

`a_linked_folder_s_reference_is_left_to_the_sidecar_to_refuse` pins this: MSBuild's reading through the link (Deep `net8.0`, the decoy), and the plan's closure holding Mid alone. My earlier version restored and queried `vault/Mid`, which isn't what App's build does.

### 3. "Declined as main declines" is checked (P2)

`planned_csharp_build` (`test-support`) takes a `guarded` switch. For every plain cell, the grid now requires the guarded plan to equal the plan without the guards exactly, whether named (same build and closure) or declined (same reason), and a named cell to be MSBuild's build. So losing, for example, SDK 8's long-key lookup would now fail on the cells it moves.

### Commands, round 2

All under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

- `cargo test -p borzoi --test all -- producer_framework_msbuild_diff::`: 6 passed, 1 ignored. Pairs grid 206 / 51 / 17 / 138 / 34; SDK 8 run 31 / 12 / 12 / 7 / 1, the same tallies as round 1.
- `cargo test -p borzoi --lib -- a_named_closure_builds_each_project`: the first run failed. The test compared the closure's keys, spelt `P0/../P2/P2.csproj`, with canonical paths. That was the test's own fault; it canonicalises now, and passes.
- The mutation above.
- The full gate on `8cfc13b` (on `f5a34d6`), all passing:
  - `cargo fmt --check`;
  - workspace clippy with all features;
  - `borzoi` docs with `-D warnings`;
  - `hostile::`;
  - `cargo test -p borzoi`: lib 1223 passed, `tests/all` 793 passed;
  - the whole grid: 454 / 60 / 20 / 374 / 56, the 20 now checked equal to the unguarded plan;
  - `bash tools/ci/corpus-sweeps.sh lsp`.
- `origin/main` then moved twice: #2238 (`generator`, `boundaries.tsv`, `flake.nix`), then #2240 (`cst`). I rebased with no conflict each time.
  - After #2238: workspace clippy, `hostile::` and `cargo test -p borzoi` (1223 + 793) passed.
  - After #2240, on `0a26f85`: workspace clippy and `cargo test -p borzoi` (1223 + 793) passed.
  - The fmt, docs, whole-grid and sweep steps weren't rerun after the rebases. The rebases touched no file of this change.

## Round 3: the second review's four findings

I started from `5847e02`, the signed `0a26f85` with an identical tree, and kept its credit lines. The change is amended in place to `79d1300`, still one commit, on `c914fea`. Following your request, each fix is the smallest that declines rather than handles more.

### 1. Two projects of one file by a link (P2): declined

**The rule.** `recorded_project_frameworks` now keys each project by the path as the restore spells it, beside the project, normalised as text (`paths::lexically_normalize`, as `ProjectId` does). That is MSBuild's notion of a project, and two spellings of one linked file are two projects.

`csharp_build` collects every spelling the restores recorded, the entry's (`entry_recorded_frameworks`) and each member's. Where two different spellings lead to one file of the closure, it declines with the new `CSHARP_CLOSURE_LINKED`. That check runs before any comparison keyed by real path. The plan's own keying, `main`'s, is unchanged.

**Held to a real build.** `two_projects_of_one_file_by_a_link_are_declined`: X `net10.0` references Deep and ZDep, where `ZDep/ZDep.csproj` links to `Deep/Deep.csproj` and `$(MSBuildProjectName)` chooses `net10.0` or `net8.0`. MSBuild builds Deep `net10.0` and ZDep `net8.0`, and the plan declines X.

**In the generator.** One project in four (after the first) has its file as a link to an earlier project's file, with builds of its own. A named closure must now also hold no file that two of the projects involved share. Links occur in the 80 graphs, and the test asserts that they do.

The generator also found a shape `main` has: `main`'s own recovery is keyed by the file, so it gives a link's build to the file's own project. Where that build is none of the project's own, its closure lookup fails, the closure comes back empty, and the sidecar refuses it. The property counts such a plan as unread, as the grid does.

**Ordinary linked folders are untouched.** `a_linked_folder_s_reference_is_left_to_the_sidecar_to_refuse` still passes, with the plan equal to the unguarded one. There, one project has one spelling in each restore that records it, and the plan's canonical spelling of the reference isn't a recorded spelling. The whole grid's tallies are unchanged.

### 2. `hold_to_msbuild` checks membership (P2)

`msbuild_closure` walks MSBuild's own choices, independently of the plan:
- it starts at the reference, at the build App takes of it;
- it follows each project's references (the transitive ones the SDK adds included) at each build of it chosen;
- it adds App's choice for each project reached, so App's unrelated references stay out.

A named plan must equal that map exactly: the same projects, each at its one build. A decline must be one where some project there has two builds.

**Mutation:** a plan that drops one project from its closure fails `every_project_of_a_named_closure_is_built_once`. The intersection-only comparison would have passed it.

### 3. An unreadable or targetless restore has its own reason (P3)

`CSHARP_CLOSURE_UNRECORDED`: "the restore of a project the C# reference's build reads does not record the build the closure takes of it". `CSHARP_CLOSURE_BUILT_TWICE` is kept for actual disagreements, and for a recorded project the closure leaves out.

### 4. The whole grid (P3)

Adding a step to `tools/ci/corpus-sweeps.sh` without naming it in `ci.yml` fails `corpus-sweeps.test.sh`, which CI runs, and I may not edit `ci.yml`. So the whole grid, producers of up to three builds, now runs in the ordinary suite. It replaces its own two-build subset, and nothing of the claim rests on an ignored test.

It takes about two minutes. The whole group took 170 s on this machine, running beside `tests/all`'s other groups. `corpus-sweeps.sh` is unchanged, so there's no CI change to make. If you'd rather keep it ignored and run it as a sweep, the step would be `"lsp producer-framework-grid"` in `steps`, a `run_step` arm running `ignored --test all producer_framework_msbuild_diff::`, and a `run: bash tools/ci/corpus-sweeps.sh producer-framework-grid` line in the `test-lsp-sweeps` job.

### Mutations, round 3

Each was restored.

| Mutation | Fails |
|---|---|
| No link check | the property ("P0's plan is named, though P0's file is another project's too"), and `two_projects_of_one_file_by_a_link_are_declined` |
| Closure drops one project | `every_project_of_a_named_closure_is_built_once` |

### Commands, round 3

- `cargo test -p borzoi --test all -- producer_framework_msbuild_diff::`: 7 passed, 0 ignored (170 s). The whole grid gave 454 / 60 / 20 / 374 / 56 and the SDK 8 run 31 / 12 / 12 / 7 / 1, both unchanged.
- The property failed twice on the way, both times through faults in the test, not the plan:
  - it counted a plan with an empty closure (which the sidecar refuses) as named;
  - it keyed its stand-in for the entry's recorded frameworks by spelling, where the product's map is keyed by file.

  Both are fixed and commented in the test.
- The two mutations above.
- The full gate on `79d1300`, all passing:
  - `cargo fmt --check`;
  - workspace clippy with all features;
  - `borzoi` docs with `-D warnings`;
  - `hostile::`;
  - `bash tools/ci/corpus-sweeps.test.sh`;
  - `cargo test -p borzoi`: lib 1223 passed, `tests/all` 794 passed (the whole grid now among them: 454 / 60 / 20 / 374 / 56);
  - `bash tools/ci/corpus-sweeps.sh lsp`.

  In the sweeps, `path-equal-buffers` first failed with ENOSPC: the container's disk was full, and the panics were `No space left on device` writes in the test's fixtures. I deleted `target/debug/incremental` (29 GB) and reran that step alone, and it passed (3 + 1). The other four steps passed in the first run.
- `origin/main` hadn't moved by the push.

## Round 4: the design review's rule

I started from `5729aaf` (the signed `79d1300`) and kept its credit lines. The change is amended in place to `4614e61`, still one commit, on `edcfcac`.

### What changed

**Deleted:**
- `CSHARP_CLOSURE_LINKED`;
- the `spellings` map;
- the comparison with the entry's `base_tfms` (rule 4 takes over);
- the `unwrap_or_default` in `csharp_build_by_alias`, which now declines with `CSHARP_CLOSURE_UNRECORDED`.

**Kept:** `csharp_build_by_alias` and `main`'s walk, `builds_are_plain`, the member comparison and `CSHARP_CLOSURE_UNRECORDED`. Main's TFM choice is split out as `csharp_tfm_by_alias` so that its declines come first, with their own reasons. Without that, SDK 8's browser entries declined for another reason than `main`'s, which the grid caught.

**New:**
- `GraphRefTargets::csharp` is a `Vec<CsharpRefTarget { path, spelt }>`, the graph's spelling taken before `canonicalise` (`semantic.rs:3980` before).
- `project_assets::restored_project` reads `project.restore.projectPath`.
- `csharp_builds` is the pure part of `plan_csharp_builds`, so a test can start at the graph without a `dotnet`.
- `csharp_build` applies your four rules to every project of the closure, the reference included. It declines unless the entry's restore file names the entry (`entry_recorded_frameworks` is now a `Result`).
- Two new reasons: `CSHARP_CLOSURE_NOT_REAL_PATH` and `CSHARP_CLOSURE_FOREIGN_RESTORE`. `CSHARP_CLOSURE_BUILT_TWICE` is reworded for rule 4.

The doc on `csharp_build` states the claim, and the three non-claims: #2232, edits since the last restore, and the SDK.

**SDK 8 writes `projectPath`.** In the SDK 8 run (8.0.425), all 12 named cells still pass the restore-file check, and the tally is unchanged at 31 / 12 / 12 / 7 / 1.

### The four wrong answers, reproduced through the plan, against MSBuild

Each test asserts MSBuild's reading, that the plan without the guards names the reference, and that the plan declines it.

| Test | MSBuild | Without the guards | With them |
|---|---|---|---|
| `a_reference_through_a_linked_folder_is_declined` (`ws/Mid` → `vault/Mid`; `ws/Directory.Build.props` defines `WS`) | `WS` is `true` through `ws/Mid`, empty through `vault/Mid` | `Ok(net10.0, {Mid})`, built by the real path | `NOT_REAL_PATH` |
| `a_reference_to_a_linked_project_file_is_declined` (`Link/Link.csproj` → `Real/Real.csproj`, Real restored too) | `AssemblyName` is `Link` through the link, `Real` by the real path | `Ok(net10.0, {Real})` | `NOT_REAL_PATH` |
| `a_project_behind_a_private_reference_is_declined` (App → A `net8.0` and Bee `net10.0`, each → Deep with `PrivateAssets="all"`) | App's build reads A and Bee only; A takes Deep `net8.0`, Bee `net10.0` | A `{A, Deep: net8.0}` and Bee `{Bee, Deep: net10.0}`, so both Deeps go to App | `BUILT_TWICE`, both |
| `a_project_whose_folder_mate_was_restored_last_is_declined` (`AB/A.csproj` `net8.0;banana`, `AB/B.csproj` `net8.0;net10.0`, B restored last) | the folder's restore file names B | A is named | A `FOREIGN_RESTORE`, B named `{B: net10.0}` |

`two_projects_of_one_file_by_a_link_are_declined` (round three's ZDep) now declines through rule 1 on the member. The linked-folder test from rounds 2 and 3 is replaced by the first row. It now asks through the link App references, `ws/Mid`.

### The check that it's whole

`every_project_asked_for_is_one_msbuild_builds_under_its_path_once` replaces round three's property, and starts at `graph_ref_targets`.

**The graphs.** It generates 200 graphs of two to six plain C# projects. Each project is one of four kinds:
- its own file in its own folder;
- a link to another's file, in its own folder;
- in a linked folder (`P{k}` → `P{j}`, spelt `P{k}/P{j}.csproj`);
- beside another in its folder (`P{j}/Q{k}.csproj`).

Edges go forward, one in four private, and App references a random set.

**The restore files** are written as the entry's restore writes them:
- every project the entry reaches is restored, in a random order, each writing its folder's one file;
- each records, at each of its builds, its direct references and what each of those shows through non-private references, at NuGet's nearest build (`get_nearest`);
- the entry's file records the same for App.

**The comparison.** For the entry, across all its references together, against a stand-in for MSBuild keyed by spelling:
- a named closure equals MSBuild's walk from the reference, from App's choice of it through each build's records, project for project and build for build;
- every project in it is read by App's build at the same build;
- no two plans build one project as two builds.

**Tally:**
- named: 122;
- declined: `NOT_REAL_PATH` 57, `UNRECORDED` 23, `BUILT_TWICE` 19, `FOREIGN_RESTORE` 15;
- kinds generated: 315 own, 49 file links, 33 folder links, 44 folder-mates;
- private references: 83.

The test asserts that each kind occurs, that private references occur, that there are named plans, and that each of those three check reasons declines something.

**Mutations,** each restored:

| Removed | The property fails on |
|---|---|
| rule 1 | a file link: P2's plan against MSBuild's |
| rule 2 | a folder-mate: P0's plan |
| the entry-records half of rule 4 | "P0's plan builds P1 as netstandard2.0, which the entry's build reads as another" |
| the member half of rule 4 | private references: P0's plan against MSBuild's |

**What "only once" is held to.** The property and the chain tests require one build of each project the helper builds, among the builds that read it there: App's, and those of the reference's closure. They don't require it across the entry's whole build. A declined second reference can still make MSBuild build a project of a named one twice, as in round 2's diamond apart (A named, B declined: Deep is built `net10.0` for App and A, `net8.0` for B). Rule 4 doesn't decline that, and I read it as within the claim: App compiles against the build App's own build reads, which is the one served.

### What it costs

As stated in the commit. Measured:
- The whole grid is unchanged: 454 / 60 / 20 / 374 / 56. All 60 named cells stay named, and the 20 are declined exactly as without the guards.
- The SDK 8 run is unchanged: 31 / 12 / 12 / 7 / 1.
- Hand-written fixtures needed `projectPath` and real temp-folder paths:
  - `csharp_ref_fixture_with_stub_dotnet` now canonicalises its root, and gives App's and Cs's restore files `projectPath`;
  - the read-set soundness test writes the entry's own restore;
  - `assets_with_project_refs` takes the project path and names a package folder;
  - `a_recorded_framework_is_built_only_for_an_entry_with_no_platform` now tests `csharp_tfm_by_alias`, main's choice, directly.

### `covering`

There is no `covering` in `oracle-harness`: not on `main`, not in this branch, and not on any branch on `origin`. The nearest name is `hostile/coverage.rs`, which checks manifest dimensions, not covering arrays. So the grid still takes two to three minutes in the ordinary suite (154 s for nine of this group's tests, run alone). Pairwise covering over the eight-build palette would be the way to bring it under a minute, but it needs the generator written first. I haven't done that, as you said not to let it hold up the rest.

### Size

About 360 lines are added outside the tests:
- `semantic.rs`: 274, of which the rule's doc comment and the three reason strings are about 90;
- `project_assets`: 86.

That's over the 200 you set for the restart, mostly in the four-rule loop and its docs.

### Commands, round 4

- `cargo test -p borzoi --lib`, after the change: five failures, all from fixtures without `projectPath` (or without a package folder, which `enumerate_one_for_tfm` needs), or from the old property. Each is fixed as above.
- `cargo test -p borzoi --test all -- producer_framework_msbuild_diff::`:
  - the first run failed the old linked-folder test, and SDK 8's 12 declined cells on the reason order;
  - after the reorder and the new tests: 9 passed (154 s), and SDK 8 passed separately (17 s).
- The four mutations above.
- The full gate on `4d08693` (on `c914fea`):
  - passed: `cargo fmt --check`; workspace clippy; `borzoi` docs with `-D warnings`; `hostile::`; the lib tests (1223); the `lsp` sweeps;
  - the grids unchanged: whole 454 / 60 / 20 / 374 / 56, SDK 8 31 / 12 / 12 / 7 / 1;
  - failed: `tests/all`, 796 passed and 1 failed. That was `host_launcher`, whose hand-written restore files had no `projectPath` and no restore for its C# project, so the plan declined (`FOREIGN_RESTORE`) and no sidecar started. I gave the fixture both, and `host_launcher::` passed.
- `origin/main` moved to `edcfcac` (#2247, `cst`). I amended and rebased with no conflict to `4614e61`, and reran fmt, workspace clippy and `cargo test -p borzoi`: all passed, lib 1223 and `tests/all` 797.
- The docs and the sweeps weren't rerun after the rebase or the fixture fix; neither touched what they read.

## Round 5: the fourth review's three findings, and a hunt before putting it up

I started from `fc4083b` (signed, on `edcfcac`) and kept its credit lines. The change is amended in place to `0349879`, still one commit, on `a127902`.

### 1. A compile asset withheld from the entry (P1)

`recorded_project_frameworks` now returns a `RecordedProject { tfm, compiles }` for each project. `compiles` holds where the `compile` asset is one output, that is, `enumerate`'s `assembly_name` is `Some`. It doesn't hold for a `_._` placeholder, for no asset, or for several stems. That last kind counts as unclear, and is declined.

Rule 4 now requires `compiles` both of the entry's record of each closure project and of every project each member's restore records.

`a_project_whose_compile_asset_the_entry_is_not_given_is_declined` (real build): App → B → C, with `PrivateAssets="compile"` on B's reference.
- App's restore records C with only `_._`.
- The plan without the guards names B with `{B, C}`.
- The plan declines it, `BUILT_TWICE`; the reason now says "built once and compiled against".

Mutation: without the `compiles` checks, the test fails, naming `{B, C}`.

### 2. The entry's own target (P2): a narrower rule than the one you gave

As you wrote it, each of the entry's builds must have its alias equal to its framework. I measured that, as `builds_are_plain` and as alias == framework alone, and both drop 34 of the grid's 60 named cells. All 34 come from single-build entries:
- `net10.0-browser`, recorded as `net10.0-browser1.0` and `net10.0-browser3.0`;
- `net8.0-browser`, recorded as `net8.0-browser1.0`;
- `app`, recorded as `net10.0-browser2.0`.

A single-build entry's restore file holds one target, so a lookup of its build finds that build's own target or nothing.

What I built is `project_assets::builds_read_their_own_targets`: the entry has one build, or every build's alias is its framework, a platform and its version included. Its reason is `CSHARP_ENTRY_TARGET_UNTOLD`. This keeps all 60 cells, and still declines the swap.

Going back to your wording is a one-line change: drop the `len() == 1` arm.

`an_entry_whose_alias_is_another_build_s_framework_is_declined` (real build, SDK 8): App `net8.0;netstandard2.1`, with the two builds' frameworks swapped.
- The plan without the guards names a build of P other than MSBuild's choice for App's `net8.0`.
- The plan declines it.

Mutation: without the check, the test fails, the plan naming `net8.0`.

### 3. `RestoreSources` (P2)

`dotnet_command` keeps `RestoreSources` beside `PATH`, `HOME` and `TMPDIR`. The devshell sets it to its local feed (`.../borzoi-nuget-deps/share/nuget/source`).

### The hunt

I had a fresh agent hunt in its own worktree, on `85b9686` (findings 1 to 3 fixed). It had the claim, the code, the differential's helpers and the five review records, and not my reasoning. It used real `dotnet build`s (`ReferencePath`, and compiling `let x = <type>`), the plan, and in four cases the LSP's own env with the sidecar running. Its table, unedited except for formatting:

| case | fixture | what MSBuild builds / references for the entry | what the plan returns | verdict |
|---|---|---|---|---|
| **W1** `SetTargetFramework` on the entry's own edge to a closure member | App→X, App→Deep `SetTargetFramework="TargetFramework=net8.0"`; X(net10)→Deep(net8;net10) | App compiles {Deep@net8.0, X@net10.0} | graph [X]; **named** {Deep@net10.0, X@net10.0}; the env has `DeepTen`, lacks `DeepEight` | **WRONG** |
| **W2** `SkipGetTargetFrameworkProperties` on the entry's own edge to a closure member | as W1 | App compiles {X} only | **named** {Deep@net10.0, X@net10.0} | **WRONG** |
| **W3** `SetConfiguration` on the entry's own edge to a closure member | App→X, App→Deep `SetConfiguration="Configuration=Release"` | `DeepRelease` compiles, `DeepDebug` doesn't | **named** {Deep@net10.0, X}; the env has `DeepDebug` | **WRONG** |
| **W4** a reference only App's restore makes, to a closure member | App→Deep under `'$(ExcludeRestorePackageImports)'=='true'` | App compiles {X} | **named** {Deep@net10.0, X} | **WRONG** (contrived condition) |
| `ExcludeAssets=compile`, entry→X | | {X} | graph []; declined `BUILT_TWICE` | sound |
| `IncludeAssets=runtime`, entry→X | | {X} | graph []; declined | sound |
| `ExcludeAssets=compile`, member | X→Deep | {X} | declined `BUILT_TWICE` | sound (declines) |
| `IncludeAssets=runtime`, member | X→Deep | {X} | declined `BUILT_TWICE` | sound (declines) |
| `ExcludeAssets=compile` on the entry's edge to a closure member | App→X, App→Deep | {Deep@net10, X} | named {Deep@net10, X} | sound |
| `ReferenceOutputAssembly=false`, entry→X | | nothing | graph []; declined | sound |
| ROA=false + `OutputItemType=Reference`, entry→X | | {X} | graph []; declined | sound (under-resolves) |
| ROA=false, member | X→Deep | {X} | named {X} | sound |
| ROA=false + `OutputItemType=Reference`, member | | {X} | named {X} | sound |
| ROA=false + `OutputItemType=Analyzer` on the entry's edge to a closure member | | {Deep@net10, X} (the SDK adds Deep back as transitive) | named {Deep@net10, X} | sound |
| `Private=false` | App→X and X→Deep | {Deep@net10, X} | named {Deep@net10, X} | sound |
| `SkipGetTargetFrameworkProperties`, entry→X | | {Deep, X} | graph [] (edge dropped) | sound in the real path |
| `SkipGetTargetFrameworkProperties`, member | X→Deep(net10) | {Deep@net10, X} | named {Deep@net10, X} | sound in effect |
| `DisableTransitiveProjectReferences` in the entry | App→X→Deep | {X} | graph [] (dropped) | sound in the real path, through the graph |
| `DisableTransitiveProjectReferences` in a member | X→Y→Deep | App: {Deep, X, Y} | named {Deep, X, Y} | sound (sidecar not run) |
| conditional reference by TFM, member | X(net8;net10)→Deep only under net8.0 | {X} | named {X} | sound |
| conditional reference by an ordinary property, entry | | {Deep, X} | named {Deep, X} | sound |
| conditional reference, restore only, member | | the build fails (NETSDK1004) | named {Other, X} | out of scope: no completed build |
| a shared `AssemblyName` | X and Y both `Common` | `Y/.../Common.dll` | X declined; Y named {Y} | sound |
| a shared `AssemblyName` inside a closure | Deep and Y `Common` | X.dll and `Y/.../Common.dll` | X declined `BUILT_TWICE`; Y named {Y} | sound |
| a member restored for fewer TFMs than it now declares | Deep restored as net8.0, then edited | X takes Deep net10.0 | named {Deep@net8.0, X} | out of scope: an edit since the last restore |
| the same, restore seeing fewer TFMs with no edit | Deep's TFMs depend on `ExcludeRestorePackageImports` | `PrepareProjectReferences` takes Deep net10.0, then the build fails NETSDK1005 | named {Deep@net8.0, X} | out of scope: the build fails |

The agent's own caveats:
- In the sound rows, the sidecar was run only for W1 to W4. The others compare the plan with App's real `ReferencePath`.
- It didn't probe the same pattern through an F# intermediate (App → Fs.fsproj → Deep with `Set*`, beside App → X → Deep).

**What I did about W1 to W4.** I declined all four. In each, the entry references a closure member itself, by an edge the graph walk doesn't keep as one of its C# references.
- The restore records that project as the entry's own direct reference, at NuGet's choice, so the SDK adds no transitive reference to it.
- The entry then compiles against what that edge gives, and rule 4 compared the closure with the restore, not with the edge.
- The plan without the guards names the same four, so `main` has them too.

The check: `project_assets::restored_project_references` reads the entry's `project.restore.frameworks.*.projectReferences`. A closure project the entry's restore lists as its own must be one of the C# targets the graph keeps (`kept`). If not, the reference is declined with `CSHARP_ENTRY_EDGE_UNFOLLOWED`, and a missing list declines too.

`planned_csharp_build` takes `kept`, the entry's other C# references the graph keeps. The chain tests pass App's references, each a plain edge.

**Held to real builds.** `a_closure_project_the_entry_references_by_an_unkept_edge_is_declined`: four rows, one per W, each checked against what a real `dotnet build` of App compiles against (`ReferencePath` under the fixture).

| Row | App's build compiles against |
|---|---|
| `SetTargetFramework` | `Deep/bin/Debug/net8.0/Deep.dll` |
| `SkipGetTargetFrameworkProperties` | no Deep |
| `SetConfiguration` | `Deep/bin/Release/net10.0/Deep.dll` |
| restore-only | no Deep |

In each row, the plan without the guards names `{Deep@net10.0, X@net10.0}`, and the plan declines it.

**In the generator.** One App edge in six is now one the graph doesn't keep. The stand-in MSBuild knows App's build of that project only as "another build, or none". The property asserts that such edges occur, and that `CSHARP_ENTRY_EDGE_UNFOLLOWED` declines something.

**Mutation:** without the check, the property fails ("P0's plan builds P3 as net8.0, which the entry's build reads as another, or not at all"), and so does the real-build test (`set-tfm`: the plan names `{Deep, X}`).

I didn't probe the F# intermediate case the agent left open (App → Fs → Deep with `Set*`). It's in what the claim covers, so it remains a place a fifth review could find something.

### Commands, round 5

- `cargo test -p borzoi --lib`, after the compile-asset change: the fixtures failed, having no `compile` asset; they now have `bin/placeholder/<Name>.dll`. After the direct-references check, the fixtures gained `restore.frameworks.*.projectReferences`, and `host_launcher`'s App lists its Lib.
- `producer_framework_msbuild_diff::`:
  - with your strict entry rule: the grid failed, 34 cells moved (26 named);
  - with the one-build rule: 13 passed (172 s);
  - whole grid 454 / 60 / 20 / 374 / 56, SDK 8 31 / 12 / 12 / 7 / 1, both unchanged.
- The three mutations above.
- The full gate on `bfa4ddc` (on `edcfcac`), all passing:
  - `cargo fmt --check`; workspace clippy; `borzoi` docs with `-D warnings`; `hostile::`;
  - `cargo test -p borzoi`: lib 1223, `tests/all` 800;
  - the `lsp` sweeps;
  - the grids unchanged.
- `origin/main` then moved twice, both `lsp` changes: #2258 (`d609041`), then #2261 (`a127902`). I rebased with no conflict each time, and reran fmt, workspace clippy and `cargo test -p borzoi`, all passing:
  - on `30ef497`: lib 1229, `tests/all` 800;
  - on `0349879`: lib 1231, `tests/all` 800.

  The docs, `hostile::` and the sweeps weren't rerun after the rebases.
- `origin/main` hadn't moved by the push.

### For the next review

This is the change's fifth round, after its one restart. If the review finds a real defect, by your rule it goes to the user.

## Round 5, continued: F# projects in between

You asked me to close the one open spot. The test is `a_closure_project_behind_an_fsharp_project_is_built_as_the_entry_reads_it`. It found nothing, so the code is unchanged; only the test and this table are new.

The fixture in every row: App is F# `net10.0` and references X (C#, `net10.0`). X references Deep (C#, `net8.0;net10.0`). Deep's namespace depends on its build: `DeepTenDebug`, `DeepEightDebug`, `DeepTenRelease` or `DeepEightRelease`.

Each row is checked three ways:
- what a real `dotnet build` of App compiles against (`ReferencePath`, under the fixture);
- the plan for every C# node of App's real graph (`project_graph_with_producer_tfms`), with the graph's C# nodes as `kept`, as the env plans them;
- App's env built with C# references on, so with the real sidecar run.

The test asserts that every project of every named plan is one App's build compiles against at the build named. It also asserts that the env holds Deep's namespace of that build, and no other's.

| row | F# projects in between | App compiles of Deep | graph's C# nodes | plans | env (Deep) |
|---|---|---|---|---|---|
| set-tfm | Fs (`net10.0`) → Deep `SetTargetFramework="TargetFramework=net8.0"` | `Deep/bin/Debug/net10.0` | X | X {X, Deep@net10.0} | `DeepTenDebug` |
| set-configuration | Fs → Deep `SetConfiguration="Configuration=Release"` | `net10.0`, Debug | X | X {X, Deep@net10.0} | `DeepTenDebug` |
| skip-tfm | Fs → Deep `SkipGetTargetFrameworkProperties="true"` | `net10.0`, Debug | X | X {X, Deep@net10.0} | `DeepTenDebug` |
| restore-only | Fs → Deep only where `ExcludeRestorePackageImports` | `net10.0`, Debug | X | X {X, Deep@net10.0} | `DeepTenDebug` |
| private-compile | Fs → Deep `PrivateAssets="compile"` | `net10.0`, Debug | X | X {X, Deep@net10.0} | `DeepTenDebug` |
| private-all | Fs → Deep `PrivateAssets="all"` | `net10.0`, Debug | X | X {X, Deep@net10.0} | `DeepTenDebug` |
| two-fsharp | Fa (`net8.0`) → Deep, Fb (`net10.0`) → Deep | `net10.0`, Debug | X, Deep | X {X, Deep@net10.0}; Deep {Deep@net10.0} | `DeepTenDebug` |
| two-fsharp-set-tfm | Fa → Deep `SetTargetFramework` `net8.0`, Fb → Deep | `net10.0`, Debug | X, Deep | as above | `DeepTenDebug` |
| disable-transitive | Fs with `DisableTransitiveProjectReferences`, Fs → Y (C#) → Deep | `net10.0`, Debug | X, Y | X {X, Deep@net10.0}; Y {Y, Deep@net10.0} | `DeepTenDebug` |

**What App's own view always is.** In every row, App compiles against the build of Deep that its own restore records: `net10.0`, through X. The SDK adds Deep to App's build as a transitive reference from App's own restore, whatever an F# project's own edge to Deep says. The graph keeps an F# project's plain edge to Deep as a C# node, and drops one with `Set*` metadata, as for the entry's own edge. The env holds only that build's namespace. So the check that closes W1 to W4 is needed only for the entry's own edges, and doesn't extend to an F# project's.

**What this doesn't cover:** an F# project in between with no App → X → Deep beside it, where App would see Deep only through the F# project. You asked for the rows beside App → X → Deep, and I kept to that.

Commands:
- the test, run alone: passed (148 s);
- workspace clippy: clean;
- the checks on `1c34e46` (on `a127902`, which hadn't moved): fmt, workspace clippy and `cargo test -p borzoi` all passed, with lib 1231 and `tests/all` 801 (the new test among them).

## Round 6: the fifth review's three points, the cross table, and a second hunt that found nine more wrong answers

I started from `3a73a0f` (signed) and kept its credit lines. The change is amended in place to `4535061`, on `863d1f4`. **It is not ready for the sixth review.** The hunt below found nine wrong answers on the entry's side, and I've stopped to ask for an independent design review, as CLAUDE.md requires (see the end of this section).

### The three points

1. **P1, the kept set.**
   - `GraphRefTargets` now carries `entry_csharp: EntryCsharpEdges`, a type of its own. It holds the entry node's own edges, as the graph keeps them, whose targets are C# nodes, apart from `csharp` (every C# node).
   - `csharp_builds` takes both, through `csharp_project_ref_edges` and `plan_csharp_builds`.
   - New test-support entry point `planned_csharp_builds(entry, tfm, workspace, base)`: it builds the graph as the env does (seeded by `env_ref_tfms`), then `graph_ref_targets`, then `csharp_builds`. The real-build tests use it, so no test can hand the planner a kept set the graph wouldn't make.
   - Mutation, taking the kept set from every C# node again: the generator fails on App's dropped edge to P2 with F6 → P2 kept, which is the review's shape.
2. **P2, the served build's references.** `restored_project_references(project, tfm)` reads `restore.frameworks[tfm]`, or the one build's where there is one, else `None`, which declines.
   - Mutation, the union of every build's: the cross table fails at `net8-only/csharp/two`, X declined.
3. **P3, tests that could pass if everything declined.** The F# test now pins the named plans per row, and takes the env's expected namespaces from `ReferencePath` alone. The other tests in the file can't pass on all-declines:
   - the grid requires `named > 0`, and each plain cell must equal the plan without the guards;
   - the chain tests pin named or declined per reference;
   - each wrong-answer test pins a specific `Err` reason, and `two_projects…` and the folder-mates test pin specific outcomes.

### The cross table you asked for (real builds)

`the_entry_s_own_edge_crossed_with_its_other_routes_and_builds` has 48 entries under one root, restored through one solution and built as projects through one traversal. Its three dimensions:
- App's own edge to Deep: plain; `SetTargetFramework`; `SkipGetTargetFrameworkProperties`; `SetConfiguration`; restore-only; or `net8.0`-only;
- how else App reaches Deep: alone; through C# X; through F# Fs; or both;
- App's builds: `net10.0`, or `net8.0;net10.0`.

Every plan the env makes is held to App's `net10.0` `ReferencePath`, and the set of plans and which are named are pinned. The results:
- **App's edge kept** (plain), **or absent from the served build** (`net8-only`): every plan is named, and matches `ReferencePath` (`Deep/bin/Debug/net10.0`).
- **App's edge dropped by the graph:** every plan whose closure holds Deep is declined `CSHARP_ENTRY_EDGE_UNFOLLOWED`. In one-build cells the plan without the guards would have been wrong (`Some(false)`). In `skip-tfm/csharp/two` it would have been right: with two builds, `SkipGetTargetFrameworkProperties` hands Deep App's own `net10.0`. That decline is sound but costs something.
- **What App compiles against of Deep:**
  - `set-tfm`: `net8.0`;
  - `set-configuration`: `bin/Release/net10.0`;
  - `skip-tfm`: nothing with one build, `net10.0` with two;
  - `restore-only`: nothing.

**Harness finding.** Built through the solution, App compiled against Deep's *Debug* build despite `SetConfiguration="Configuration=Release"`: a solution build assigns referenced projects' configurations itself. A per-project build gives Release. The tests build each entry as a project, as `dotnet build App.fsproj` does. The claim is against that build. Whether a solution build is in scope too is a question for you.

### Generator

`every_project_asked_for…` now generates:
- F# projects in between, `F{k}`, each referencing C# projects, one edge in three dropped by the graph;
- entries of one build or two;
- the entry node carrying exactly its kept edges.

It asserts that each of these occurs.

### The group's time

The grid restores all twelve of its entries at once (`restore_all`, one solution) and asks MSBuild's choices in one traversal (`msbuild_choices_all`). Its tallies are identical: whole grid 454 / 60 / 20 / 374 / 56, SDK 8 31 / 12 / 12 / 7 / 1. Both grids now take 75 s together, where the whole grid alone took about 170 s.

The cross table takes 87 s for 48 builds. The F# test is now the longest, at about 150 s, because it runs the real sidecar for each of its nine rows. The group as a whole took 238 s, while the hunt agent was building at the same time.

`a_closure_project_the_entry_references_by_an_unkept_edge_is_declined` is folded into the cross table (its four rows are `*/csharp/one`).

### The second hunt (entry's side only)

A fresh agent hunted on `5bdcdbd` (these fixes), with the claim, the code and all six review records. Every row was a real build: `ReferencePath` of App's `net10.0` build, against `plans_from_graph`. **Nine rows are wrong.** Each was rebuilt alone and gave the same result:

| case | fixture | App's `ReferencePath` | plan | verdict |
|---|---|---|---|---|
| props-tfm | App → Deep `Properties="TargetFramework=net8.0"` | Deep net8.0 | Deep {Deep@net10.0} | WRONG |
| props-config | App → Deep `Properties="Configuration=Release"` | no Deep (the outer build ran) | Deep {Deep@net10.0} | WRONG |
| props-config-x | App → X `Properties="Configuration=Release"` | X Release, Deep Debug | X {X, Deep} Debug | WRONG |
| referring-tfm | App sets `ReferringTargetFrameworkForProjectReferences` to .NETCoreApp 8.0 | Deep net8.0 | Deep {Deep@net10.0} | WRONG |
| nuget-target-moniker | App sets `NuGetTargetMoniker` to .NETCoreApp 8.0 | Deep net8.0 | Deep {Deep@net10.0} | WRONG |
| dup-additional-tfm | App → Deep plain, and → Deep `AdditionalProperties="TargetFramework=net8.0"` | Deep net8.0 (both built, RAR kept one) | Deep {Deep@net10.0} | WRONG |
| dup-additional-release | the same, with `Configuration=Release` | Deep Release | Deep {Deep@net10.0} | WRONG |
| dup-set-configuration | App → Deep plain, and → Deep `SetConfiguration` Release | Deep Release | Deep {Deep@net10.0} | WRONG |
| x-dup-set-configuration | App → X plain, and → X `SetConfiguration` Release | X Release | X {X, Deep} | WRONG |

The full table, with the rows it found sound, is in `hunt_2032b.rs`, as is the reproducing source; I kept a copy. The rows it found sound:
- `ExcludeAssets` and `IncludeAssets`;
- `ReferenceOutputAssembly`, with and without `OutputItemType`;
- `Private`, `Aliases` and `PrivateAssets`;
- `DisableTransitiveProjectReferences`, set always or only outside the restore;
- `BuildReference=false` set only outside the restore;
- `AdditionalProperties` alone.

It also notes rows that pass by `ReferencePath` but where MSBuild builds the project twice for App: duplicate edges carrying `SetTargetFramework`, and build-only `Set*` edges. They pass only because RAR's tie-break keeps the build the plan names. In one, App compiles against **both** builds (DeepV with a versioned Release).

The three mechanisms:
1. **`Properties` on the entry's edge.** `Properties` is missing from `borzoi_msbuild`'s `is_unmodelled_significant_reference_metadata` (`evaluator/item_pass.rs:1277`), so the walk keeps the edge as plain. The `MSBuild` task applies it to the referenced project, in place of `SetConfiguration;SetPlatform;SetTargetFramework`.
2. **Two entry edges to one project, one plain and one with metadata.** The graph keeps the plain one, so `kept` holds the project and rule 0 passes. MSBuild builds both, and RAR keeps one of them.
3. **Entry properties that steer MSBuild's choice of build, but not NuGet's**: `ReferringTargetFrameworkForProjectReferences` and `NuGetTargetMoniker`.

### Why I stopped, and what I'm asking

CLAUDE.md says to stop and ask for an independent design review when two rounds in a row have findings that chain to the previous round's fix, or when a structural redesign is about to be proposed. Both hold now:
- Round 5's W1 to W4 (entry edges the graph drops) led to `kept`.
- Review 5 found `kept` mixing in the F# route.
- This hunt found duplicate edges, which `kept` can't see, and two more P2P inputs on the entry's side.

Each fix has closed one MSBuild knob of the project-reference protocol, and the protocol has more.

**Small declines are available for 1 and 2. They aren't written.**
- For 1, add `Properties` to the evaluator's list. That is a change in `borzoi-msbuild`, which drops such an edge everywhere, the direction that loses answers rather than gives wrong ones.
- For 2, decline every C# reference of an entry whose own node is `references_incomplete` or `references_uncertain`. An edge with unmodelled metadata makes the node incomplete; I haven't verified that it does so here.

**3 has no small fix.** A deny-list of property names (`ForeignDefinitions::properties` holding either name) is the same shape the reviews have kept extending. The sound version is a positive domain:
- commit only where no document outside the SDK defines any property that the P2P targets read, as `borzoi_msbuild::fsc` does for the compiler's inputs;
- or ask MSBuild itself for the entry's `_MSBuildProjectReferenceExistent`, which the opt-in already permits, since it runs MSBuild targets.

Either is a redesign of how the plan learns what the entry references.

So I'm asking for an independent design review, by a reviewer that hasn't seen my reasoning, before anything more goes to codex. It should be given:
- the code at `4535061`;
- the six review records, which are under `refs/reviews/claude/plain-framework-producers-2032/{1..5}` and the restart's predecessor;
- this report;
- `hunt_2032b.rs`.

Until it reports, I'll write no more fixes.

### Commands, round 6

- The lib tests touched after each change. The generator, extended, passes, and the kept-set mutation fails it as described.
- `producer_framework_msbuild_diff::` (14 tests): passed, 238 s with the hunt running alongside.
  - The cross table failed twice on the way, both times through the test: a solution would not hold two projects named `App` in one folder, and the solution build's configuration assignment. It also failed once on my assertion that the unguarded plan is always wrong, which isn't so for two-build `skip-tfm`.
- The full gate on `b5a983e` (on `265d09c`):
  - passed: fmt; workspace clippy; `hostile::`; `cargo test -p borzoi` (lib 1231, `tests/all` 801); the `lsp` sweeps; the grids unchanged;
  - failed: `borzoi` docs. The public test-support `planned_csharp_build` and `planned_csharp_builds` linked to private items. They're plain code spans now, and the docs pass.
- Rebased with no conflict onto `863d1f4` (#2266, `generator`), as `4535061`. Reran fmt, workspace clippy, the docs and `cargo test -p borzoi` (lib 1231, `tests/all` 801): all passed.
- **Not rebased onto the latest main:** `origin/main` moved again to `c470c94` (#2271, `lsp`) while the checks ran. This push is a handover for the design review, not one for codex, so I'll rebase once the design is settled.
