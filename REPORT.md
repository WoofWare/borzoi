# #2279: the plan, version 3

The plan is on `claude/csharp-references-plan-2279`, now `01b26ef` (one commit on `origin/main` `350c866`; version 2 was `adb7d61`). Step 1 is written: `claude/csharp-compiler-arguments-2279`, reported on `claude/cloud-report/2279-args`.

## Your seven corrections

1. **The claim says plain `dotnet build`.** Measured why it matters: a `Directory.Build.props` that adds `DEBUG_ONLY` under `'$(Configuration)' == 'Debug'` gives it under `-p:Configuration=Debug` and not in a plain build, though both end with `Configuration` = `Debug`. Step 1's test asserts the plain build's answer.
2. **`BuildDependsOn` / `CoreBuildDependsOn` (plan section 2).** Measured, with an App whose `Directory.Build.targets` puts a steering target first in `BuildDependsOn`:
   - the query: Lib with `{}`; the real build: `Configuration=Release`; `compare3.py` says `differ`;
   - `-t:Build` with the query's properties: `Configuration=Release`, then MSB3030 and exit 1. It doesn't stop after the compiler step: `CoreBuild` goes on to `PrepareForRun` (copies into `bin`, where it failed) and `IncrementalClean` (deletes outputs). So the query can't be `Build`;
   - so the plan declines where a document outside the SDK writes either list (matched by text). The SDK writes them only in the common targets and `Microsoft.NET.Sdk.targets` (SDK 8 and 10; the F# targets don't). It adds `_CheckForBuildWithNoBuild` before, which the query now runs too, and two file generators after. No package of the devshell's 69 names either list.
3. **Stale restore, per member (section 3).** Measured: App → M → L restored; M then restored alone with an extra reference, and the reference removed. App's record still equals App's spec; M's own record differs from M's; M's assets still name the removed project, and its `project.nuget.cache` still says `success: true`. So the rule is both checks, for every project the query starts.
4. **Leaking properties by text (section 7).** Matched case-insensitively over each imported document's whole text and over `ProjectReference` metadata, for `BuildProjectReferences`, `DisablePackageAssetsCache`, `SkipCompilerExecution`, `ProvideCommandLineArgs` and `NonExistentFile`; `foreign_definitions` is named as unusable for it. The rule's test is listed in step 3's rows: reads by `$(…)`, in a condition, in a package, in an import, `AdditionalProperties="BuildProjectReferences=false"`, and a control.
5. **The pre-build command (section 8).** A query runs only when its answer is missing or stale; a failure is an answer with the same freshness, so it isn't retried until a file it named changes; one query at a time per entry; at most a fixed number per entry per hour, then unread with the reason.
6. **The comparison's blind spots (section 1)**, each a row in step 3: resolved items; a reference listed twice (pairs are sets); a real `BuildProjectReferences=false`; a stale restore, checked before any restore (the script's restore repairs it); a reference from an imported file. That last one is fixed in `compare3.py`, which asks MSBuild's evaluation (`-getItem:ProjectReference`, per framework) whether there is a reference: the row **agrees**.
7. **The 18 errors (section 2's table).** Now 81 entries: **71 agree, 6 declines, 4 with no reference, no differences, no errors**.
   - The 6 are query failures (MSB4057): declines.
   - The 4 are references whose condition is false in the build; `compare3.py` gives them a `no reference` verdict.
   - The 8 grid cells failed in the real build for two reasons, both the SDK's: **NETSDK1140**, browser platform versions 2.0 and 3.0, where the SDK accepts only 1.0 (now 1.0); and **NETSDK1005**, every failing producer had several frameworks with one spelt `NET8.0`, which the referring build asks for as `net8.0`, and the assets lookup is case-sensitive (those 13 producers are left out; `NET8.0` alone stays). Reshaped (`probe/grid2.py`), **all 12 entries agree**: 37–54 producers each in the full rows, 34–48 of them started with globals of their own, browser, versioned browser, `net8.0-browser` and alias consumers among them.

## Faults in my own scripts found on the way

- `compare2.py` crashed on the compiler command-line records the logger now writes (they have no `parent`), giving blank lines; both scripts now skip them. The first reshaped-grid run was all blank because of it, and was discarded (`grid2-crashed` isn't kept).
- `compare3.py`'s first evaluation read went through the helper that keeps only the last 2000 characters of output, so the JSON of an entry with 50 references didn't parse; it reads the evaluation untruncated now.
- The shown-to-fail rows were rerun through `compare3.py` (`results/shown-to-fail3.txt`): plain agrees, the steering target differs under version 1's query and agrees under this one, the `BuildDependsOn` case differs, a broken App and a missing logger are errors.

## Still open

- The corpus census (package and own-file targets, now also `BuildDependsOn` writers) needs repositories outside this session's scope: `probe/targets_census.py`.
- Whether the dgspec comparison alone catches a failed restore: not measured; the plan requires the success flag as well.
- That a target hooked `BeforeTargets="CoreBuild"` runs after the compiler step is MSBuild's documented order, not measured; step 3 has the row.

## Also in this branch

- `probe/compare3.py` (the comparison now), `probe/grid2.py` (the reshaped grid); `compare2.py` kept, with the record fix.
- `results/grid-reshaped.jsonl`, `results/compare3-rows.jsonl` (the no-reference and imported rows), `results/shown-to-fail3.txt`.

---

Version 2's report follows.

# #2279: the plan, version 2

- **Branch:** `claude/csharp-references-plan-2279`, one commit, `adb7d61`, on `fb13839`. It changes `docs/csharp-references-from-msbuild-plan.md` only.
- **Status:** a plan, no code, for an independent read.

## Your point 1: which of version 1's agreements came from a working comparison

`compare.py` called `probe.dll BINLOG`. That was right while the probe did nothing but replay; I gave it a `query` mode later, and from then on the call crashed and both sides were empty.

- **Made before that change, and printed with non-empty lists:**
  - #2277's fixture, on SDK 10 and on SDK 8 by `global.json`, plus the SDK 8 two-edge and one-edge variants;
  - the hunt's nine, and W1–W4 (13);
  - the six plain-only grid entries.
- **Made after it, so worthless:** the cross table's 48 cells and the four F#-in-between rows. I printed "agree 51" and never the lists.
- `members.py` called `probe.dll replay`, so it was correct, but I haven't rerun it under the new comparison.

All of it is rerun through `compare2.py`:
- **Version 1's query** (`results/rerun-v1-query.jsonl`): 61 agree, 18 errors, no differences.
- **Version 2's query**, the build's own order (`results/rerun-build-order-query.jsonl`): 63 agree, 18 errors, no differences.

The plan's section 2 breaks the errors down.

`compare2.py` **is shown to fail:**
- `differ` on the steering target, through version 1's query;
- `error` on a failed build, and with the logger missing;
- by construction, `error` on an empty side where the entry has a reference.

## Each of your points, in the plan

1. **The comparison:** section 1, and above.
2. **The project's own targets:** section 2.
   - The steering target reproduces.
   - A query in the build's own order up to `ResolveReferences` gets it right, with no decline needed for targets hooked before reference resolution.
   - The cost of declining on targets, over this repository's eight tool projects: packages define targets in 4 (all three C# projects); the projects' own files, in none. The corpus isn't materialised here, and building it means cloning repositories outside this session's scope, so it's for you to run (`probe/targets_census.py`).
3. **A stale restore:** section 3. NuGet's own no-op test, comparing the dependency spec's `projects` section now and at the last restore, catches it (measured both ways). Main has no such check; I found none on the #1250 review heads either.
4. **Roslyn's own properties:** section 5. `DESIGN_TIME` and `NO_PROJECT_REFERENCES` were defined under `MSBuildWorkspace` with no properties; the real build had neither.
   - The compiler-arguments route was partly tried: it gives the real build's defines, except one leaked from the query's own property.
   - It writes into `obj`, and must run the build's order up to `CoreCompile`.
5. **The SDK:** section 6. Measured: `MSBuildWorkspace` evaluated with 10.0.401 with 8.0.425 registered in the parent. Every MSBuild run is out of process from the entry's directory, and reports its SDK; borzoi declines on any other.
6. **Built against compiled:** section 4. The plan reads the resolved items too, and says which starts count. A target changing references after resolution is still open, unmeasured.
7. **The query's own properties:** section 7. One reached `DefineConstants` (measured, in section 5). The plan declines where a document outside the SDK, or reference metadata, names any of them.
8. **`DisablePackageAssetsCache=true`:** adopted. What the entry's query still writes is in section 9 (measured): the reference-resolution state file, and empty `obj`/`bin` directories.
9. **Freshness:** section 10, the promise as you worded it.
10. **Limits:** section 11.

**The pull requests** follow your order: a test of 4 and 5, with `plan_csharp_builds` deleted early; then the entry's query with your rows; then the members; then the switch, freshness and limits, as three.

## Still open, named in the plan

- Whether section 5's `obj` writes can be redirected without another property leaking.
- A target changing `ReferencePath` after resolution, and reading `FscCommandLineArgs` for the entry.
- Time for section 2's and section 5's runs on a real repository.
- Node reuse leaving nothing behind.
- The corpus census.

## Also in this branch

- `probe/compare2.py`, `rerun*.sh`, `targets_census.py`, and the probe's `Program.cs` (both modes).
- `wsprobe/`, the `MSBuildWorkspace` experiment.
- `results/`, both reruns as JSON lines.
