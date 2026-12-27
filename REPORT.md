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
