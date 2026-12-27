# Reading C# project references by asking MSBuild which builds it chose

Issue: WoofWare/borzoi#2279. Version 3. Version 2 (`adb7d61`) was read, and corrected in seven places, listed in section 0. Version 1 (`24acc7e`) was read independently and run: it gave two confident wrong answers from the query, and a comparison that could not fail.

The first pull request is already written, on `claude/csharp-compiler-arguments-2279`: section 5's claim for one C# project (see "The pull requests").

Everything marked **measured** was run in the devshell, with SDK 10.0.401 or SDK 8.0.425. The scripts are on `claude/cloud-report/2279`: `probe/compare3.py` and the rest.

## 0. What version 2 got wrong

1. **The claim named `dotnet build -c Debug`.** It is plain `dotnet build`: no `-c`, so `Configuration` is a property the project sets, not a global one. A plain build and a `-c Debug` build differ wherever a file reads `Configuration` before the SDK's default is written (measured: a `Directory.Build.props` that adds `DEBUG_ONLY` under `'$(Configuration)' == 'Debug'` gives `;DEBUG_ONLY;TRACE;DEBUG` under `-p:Configuration=Debug`, and `TRACE;DEBUG` in a plain build, though both end with `Configuration` = `Debug`). A `-c` also makes `Configuration` global, so it reaches every referenced project's start.
2. **The target list missed `BuildDependsOn` and `CoreBuildDependsOn`.** A project that adds a target to either list runs it in a build and not in the query. Section 2 has the measurement, and the answer.
3. **The restore check compared the entry's spec alone.** A member restored on its own since is missed. Section 3 has the measurement, and the answer.
4. **Leaking properties were matched by `foreign_definitions`,** which records what a document *defines*. A document that *reads* `BuildProjectReferences` is what matters. Section 7.
5. **The pre-build command runs on every query.** Section 8 caps it.
6. **The comparison has blind spots** that step 2 must cover with rows. Section 1.
7. **Version 2's 18 errors were three kinds, called one.** Section 2's table separates them, and the grid is reshaped so its cells build.

## 0a. What version 1 got wrong, and what stands

- **Its comparison could not fail.** `compare.py` read the binary logs through `probe.dll BINLOG`. After I gave the probe a `query` mode, that call crashed, and both sides came back empty and "agreed". The cross table's 48 cells and the four F#-in-between rows were made after that change, and were worth nothing.
  - The rows made before it (#2277's fixture on both SDKs, the hunt's nine, W1–W4, the six plain grid entries) did print non-empty lists.
  - Even those came from a comparison that couldn't fail on an empty side.
  - Every table here is rerun with `compare2.py` (section 1).
- **Its query was not the build's** (section 2): a project's own targets that run before reference resolution in a build didn't run in it.
- **Its rule had no restore check** (section 3), and its claim about the helper's properties and SDK was false (section 5).

## 1. The comparison, and that it can fail

`compare3.py ENTRY` runs the query and `dotnet build` (restore first, as a user runs it), both with `-m:1`, `-nodeReuse:false` and `DOTNET_CLI_USE_MSBUILD_SERVER=0`. It reads both through the same logger (`StartLogger`, `ProjectStartedEventArgs`), and compares, for the projects the entry's own build starts:
- (project, exact global properties) pairs, counting only starts for `GetTargetPath` or `Build`;
- not the restore's own starts (`MSBuildIsRestoring`);
- not starts for `GetTargetFrameworks*`, `GetNativeManifest` and `GetCopyToOutputDirectoryItems`, which can carry other properties.

The properties each run adds itself are removed by **value**: `BuildProjectReferences=false`, `DisablePackageAssetsCache=true`, `NuGetInteractive=false`.

Its verdict is one of four:
- `agree`;
- `differ`, with both lists;
- `no reference`: both steps ran, both sides are empty, and MSBuild's own evaluation of each build the entry serves (`-getItem:ProjectReference`, per framework) lists no `ProjectReference`. There is nothing to answer.
- `error`, never `agree`, when a step fails, the logger writes nothing, or a side is empty where that evaluation lists a reference.

`compare2.py` decided "the entry has a reference" from the entry's own text, so a reference written in an imported file was invisible to it; `compare3.py` asks MSBuild (row below). It also skips the compiler command lines the logger now writes, which `compare2.py` read as project starts and crashed on.

**Its blind spots, which step 2 must cover with rows of their own:**
- **The resolved items.** It compares starts only. A reference that is started but not compiled against (`ReferenceOutputAssembly="false"`), or removed after resolution, agrees. Step 2 compares `_ResolvedProjectReferencePaths` and `ReferencePath` too (section 4).
- **A reference listed twice.** Pairs are sets, so two `ProjectReference`s to one project, with the same or different metadata, are one pair. A row with each.
- **A real `BuildProjectReferences=false`.** The run's own properties are taken out by value, so a child that really carries `BuildProjectReferences=false` (`AdditionalProperties`) is hidden. Section 7's text rule declines it; a row checks that it does.
- **A stale restore.** The script restores before the build, which repairs the restore the query read. The row must run section 3's check, and the query, before any restore, and expect the decline.
- **A reference from an imported file.** Covered by `compare3.py`'s evaluation (row below), and kept as a row in step 2.

**Shown to fail (measured, rerun through `compare3.py`, `shown-to-fail3.txt`):**

| entry | verdict | why |
|---|---|---|
| plain App → Lib | `agree` | both sides start Lib with `{}` |
| App with a target `BeforeTargets="BeforeBuild"` that sets `SetConfiguration` on its reference (section 2), run through version 1's query | `differ` | query `{}`; build `{Configuration: Release}` |
| the same App, through this version's query (section 2) | `agree` | both `{Configuration: Release}` |
| App whose `Directory.Build.targets` adds a steering target to `BuildDependsOn` (section 2), through this version's query with `_CheckForBuildWithNoBuild` | `differ` | query `{}`; build `{Configuration: Release}`: the case section 2 declines |
| App whose source doesn't compile | `error` | build failed |
| the logger missing | `error` | both steps failed, and neither logger wrote anything |
| a `ProjectReference` written in a file the entry imports | `agree` (Lib, `{}`, on both sides) | read from MSBuild's evaluation, not the entry's text |
| the four references whose condition is false in the build (`ExcludeRestorePackageImports`, `net8.0` only), each with one build and two | `no reference` ×4 | both sides empty; the evaluation lists none |

## 2. The query: the build's own order, up to reference resolution

**Version 1's query, `-t:ResolveProjectReferences`, runs too little.** In a build, `BeforeBuild`, `BuildOnlySettings`, `PrepareForBuild`, `PreBuildEvent` and `BeforeResolveReferences` all run before reference resolution; in that query none did.

**Measured:** an F# App with `<Target Name="Steer" BeforeTargets="BeforeBuild">` that updates its `ProjectReference` with `SetConfiguration="Configuration=Release"`:

| query | Lib started with |
|---|---|
| `-t:ResolveProjectReferences` | `{}` (wrong) |
| `-t:BeforeBuild;ResolveProjectReferences` | `Configuration=Release` (right) |
| `-t:BuildOnlySettings;PrepareForBuild;PreBuildEvent;ResolveProjectReferences` | `{}` (wrong) |
| **`-t:BeforeBuild;BuildOnlySettings;PrepareForBuild;PreBuildEvent;ResolveReferences`** | `Configuration=Release` (right), and `_ResolvedProjectReferencePaths` and `ReferencePath` both name `Lib/bin/Release/net10.0/Lib.dll` |

So the query runs the build's own targets in the build's own order (`Build` → `BeforeBuild`, then `CoreBuild`'s `_CheckForBuildWithNoBuild;BuildOnlySettings;PrepareForBuild;PreBuildEvent;ResolveReferences`), with `BuildProjectReferences=false` so that no reference is built. (`_CheckForBuildWithNoBuild` is the one target the SDK puts ahead of the common list, on SDK 8 and 10: it fails a build with `NoBuild=true`. Version 2's list left it out; it changes no reference.)

**Where the list comes from, and when it is wrong (measured).** `Build` runs `$(BuildDependsOn)` (`BeforeBuild;CoreBuild;AfterBuild`), and `CoreBuild` runs `$(CoreBuildDependsOn)`. A project may add its own target to either. An F# App whose `Directory.Build.targets` sets `<BuildDependsOn>Steer;$(BuildDependsOn)</BuildDependsOn>`, with `Steer` setting `SetConfiguration="Configuration=Release"` on its reference:

| run | Lib started with |
|---|---|
| the query (the list above) | `{}` (wrong) |
| `-t:Build`, with the query's properties and `SkipCompilerExecution` | `Configuration=Release`, then MSB3030 (a copy of the output that was never compiled), exit 1 |
| real `dotnet build` | `Configuration=Release` |

Running `Build` itself doesn't stop after the compiler step: `CoreBuild` goes on to `PrepareForRun`, which copies into `bin` (where it failed), and `IncrementalClean`, which deletes files from the output it doesn't list. So the query doesn't run `Build`. Passing the lists as `-p:` would drop the project's own additions, and is one more leaking property.

So: **decline where any document outside the SDK writes `BuildDependsOn` or `CoreBuildDependsOn`**, matched by text as in section 7. Inside the SDK the lists are written only where measured: the common targets, and `Microsoft.NET.Sdk.targets`, which adds `_CheckForBuildWithNoBuild` before and `GenerateBuildDependencyFile;GenerateBuildRuntimeConfigurationFiles` after (SDK 8.0.425 and 10.0.401; the F# targets write neither). What it costs: no package in the devshell's cache (69 packages) names either list. The corpus isn't measured (as below).

A target hooked with `BeforeTargets`/`AfterTargets` onto any target the query runs runs in the query too. One hooked onto `Build` or `CoreBuild` runs after their dependencies (MSBuild's documented order: a target's `DependsOnTargets` run before the targets that list it in `BeforeTargets`), so after the compiler step, where it can't change what was compiled against. Not measured; step 2 has a row with a `BeforeTargets="CoreBuild"` steering target. Anything hooked before or after those runs as it would in a build: the user's targets, `PreBuildEvent`'s command among them. That is the user's build code, run under the option (section 8).

**The tables, through this query** (`rerun2.jsonl` with `compare2.py`, then `compare3.jsonl` and `grid2.jsonl` with `compare3.py`). Version 2 counted 18 "errors" here. They are three kinds:
- **6 declines**: the query itself fails (MSB4057), so there is no answer, which is what a decline is.
- **4 with no reference**: the reference's condition is false in the build, both sides are empty, and MSBuild's evaluation lists none. `compare3.py` calls them that.
- **8 cells whose real build fails**, among them every one with a browser platform or an alias, which is #2032 itself. Reshaped so they build (below), they all **agree**.

Now: **81 entries: 71 agree, 6 declines, 4 with no reference, no differences, no errors**, and one new row (a reference from an imported file) agrees:

| set | agree | not graded | why |
|---|---|---|---|
| #2277's fixture (SDK 10, and SDK 8 by `global.json`) | 2 | 0 | |
| the hunt's nine and W1–W4 | 11 | 2 declines | `Properties="Configuration=Release"` and `SkipGetTargetFrameworkProperties` on a multi-framework project: the query fails (MSB4057, no `GetTargetPath` in an outer build); a decline |
| the cross table (48) and F#-in-between rows (4) | 44 | 4 declines, 4 with no reference | 4 declines: `SkipGetTargetFrameworkProperties` with one App build, where the query fails; 4 with no reference: `ExcludeRestorePackageImports` and `net8.0`-only conditions, one App build and two (`compare3.py`: `no reference` ×4) |
| the producer grid, reshaped (12 entries) | **12** | 0 | (below) |
| the steering target (section 2), and its plain control | 2 | 0 | |

**The grid, reshaped** (`probe/grid2.py`). Version 2's eight failing cells failed in the real build, for two reasons, both the SDK's:
- **NETSDK1140** (App3, App3p, App5, App5p): the consumers' browser platform versions, 3.0 and 2.0, are invalid; the SDK accepts only 1.0 for `browser`. They are 1.0 now, as is the producer palette's versioned browser build.
- **NETSDK1005** (App0, App1, App2, App4): every failing producer has several frameworks with one spelt `NET8.0`. The referring build asks it for `TargetFramework=net8.0`, and the assets lookup is case-sensitive, so the build fails. Those producers (13 of them) are left out; `NET8.0` alone, where no `TargetFramework` is passed, stays.

Each entry references every producer its restore accepts, as before: 58 producers, each entry 37–54 of them in the full rows, of which 34–48 are started with a `TargetFramework` (or more) of their own. All 12 agree, among them the browser consumer, the versioned browser consumer, `net8.0-browser`, and the alias consumer (`app`, an alias for `net10.0-browser` with platform 1.0).

Every table of the parked change that version 1 claimed is here, through a comparison shown to fail.

**For reference, version 1's query through `compare2.py`** (`rerun.jsonl`): 61 agree, 18 errors, no differences.
- 6 errors are query failures: `Properties` on a multi-framework project, and `SkipGetTargetFrameworkProperties`.
- 4 are entries whose one reference doesn't apply to the served build, so both sides are empty.
- 8 are grid entries whose real build fails: NETSDK1005 in producers, and NETSDK1140 for two invalid consumers.

**Point 2's other answer, declining where a project's own files or packages define targets.** I measured what that costs on this repository's eight tool projects. The corpus isn't materialised in this session, and building it means cloning repositories outside its scope, so the corpus is left for you to run (`probe/targets_census.py`).

| project | targets from packages | targets in its own files |
|---|---|---|
| `csharp-sidecar` (C#) | 19 (`Microsoft.CodeAnalysis.Analyzers`, `Microsoft.Extensions.Options`, `…Logging.Abstractions`) | 0 |
| `csharp-sidecar.tests` (C#) | 21 (the above, `Microsoft.NET.Test.Sdk`, `Microsoft.CodeCoverage`) | 0 |
| `inheritdoc-oracle` (C#) | 12 (`Microsoft.CodeAnalysis.Analyzers`) | 0 |
| `msbuild-condition-oracle` (F#) | 1 (`Microsoft.Build.Locator`) | 0 |
| `fcs-dump`, `fcs-dump-legacy`, `nuget-oracle`, `workload-oracle` (F#) | 0 | 0 |

Declining on package targets would decline every C# project here; declining on own-file targets, none. The query that runs the build's own order makes either decline unnecessary for targets hooked before reference resolution. What remains is a target that changes references **after** it (section 4).

## 3. A restore that is out of date: decline

**Measured:** App → M → L, restored; then M's reference to L removed.
- The query still lists L, reading the restore.
- `dotnet build`, which restores first, doesn't compile against L. In this run it succeeded; the reader saw it fail.

**The check, measured.** NuGet's own no-op test compares the dependency spec it would write now with the one it wrote. So:
1. generate the spec now: `dotnet msbuild <entry> -t:GenerateRestoreGraphFile -p:RestoreGraphOutputPath=<borzoi's cache>`, which writes only there;
2. compare its `projects` section with the one in `obj/<entry>.nuget.dgspec.json`, which the last restore wrote.

The `restore` roots differ always, so they're left out.
- A fresh restore: equal.
- After removing M → L: not equal (the recorded one lists L, the new one doesn't).

**Decline wherever they differ.**

**That is not enough: each member's own record must be checked too (measured).** App → M → L, all restored from App. Then M was given a second reference (to X), restored on its own, and the reference taken out again:
- App's record against App's spec now: **equal**. App's restore never saw the change.
- M's own record (`M/obj/M.csproj.nuget.dgspec.json`) against M's spec now: **not equal**.
- M's `obj/project.assets.json` still names X, and its `obj/project.nuget.cache` still says `"success": true`.

So the check is, for the entry and for **every** project the query starts:
1. its spec now (`GenerateRestoreGraphFile` on that project) against its own recorded `obj/<name>.nuget.dgspec.json`, `projects` sections compared; and
2. its last restore succeeded: `obj/project.nuget.cache`'s `success` is `true`.

Either fails: decline. The first is needed though the second holds: the measurement above. Whether the first alone catches a failed restore is not measured; the second is cheap, and step 2 has a row with a restore that fails.

Today's F# side only checks that an assets file exists (`fsproj_diagnostics`'s `RestoreStale`). I found no check of this kind on main, nor on the #1250 branches' review heads. The same check could serve F# references later.

## 4. What is built is not what is compiled against

`ReferenceOutputAssembly="false"` still starts the project, and a target can remove a reference after resolution. So three things are read, and the reference declines unless all three agree:
- the starts;
- the resolved items (`_ResolvedProjectReferencePaths` and `ReferencePath`, from the query's `ResolveReferences`; measured above: both name Lib's Release build);
- our own graph's list.

**Which starts count:** a start whose targets are `GetTargetPath`, from the entry's own build. Starts for `GetTargetFrameworks`, `GetTargetFrameworksWithPlatformForSingleTargetFramework` and the like are probes, and carry other properties: `TargetFramework` for each build being probed.

**Still open:** a target that changes `ReferencePath` after `ResolveReferences` and before the compiler. Section 5's way of reading the C# compiler's arguments answers it for the C# members. For the entry, the same can be done with F#'s compiler arguments (`FscCommandLineArgs`, which `borzoi_oracle_harness::msbuild_oracle::fsc_args` already reads): the `/r:` list is what the compiler gets. Not yet measured.

## 5. The helper: no `MSBuildWorkspace`

**Measured, both of the reader's points:**
1. **`MSBuildWorkspace` adds properties of its own.** A C# project's `Directory.Build.props` defines `DESIGN_TIME` when `DesignTimeBuild` is true, and `NO_PROJECT_REFERENCES` when `BuildProjectReferences` is false. Opened with `MSBuildWorkspace.Create` and **no** properties, the project had both. The real build's `/define:` had neither. So "exactly those properties" was false, and a define that depends on them gives wrong types.
2. **It evaluates in a build host of its own.** With SDK 8.0.425 registered in the parent process (`RegisterMSBuildPath`), the project was still evaluated by SDK 10.0.401: the define the props file builds from `$(NETCoreSdkVersion)` was `SDK_10_0_401`.

**The way out, partly measured.** Ask MSBuild for the C# compiler's own arguments, and give those to Roslyn's compiler (`CSharpCommandLineParser`, `CSharpCompilation`), with no `MSBuildWorkspace`:
- `dotnet msbuild <member> -t:<the build's order up to CoreCompile> -p:SkipCompilerExecution=true -p:ProvideCommandLineArgs=true -p:BuildProjectReferences=false`, with the member's exact globals, read from `CscCommandLineArgs`;
- run out of process by the entry's launcher, so the entry's SDK evaluates it, as in a real build (section 6).

What was measured:
- `-t:Build` fails at copying the output that was never compiled (MSB3030).
- `-t:CoreCompile` alone succeeds, but gives 29 arguments without references, against 198 after reference resolution. So it must be the build's order up to `CoreCompile`, as in section 2.
- **The query's own properties leak in.** `BuildProjectReferences=false` reached the project's `DefineConstants`: `/define:NO_PROJECT_REFERENCES;…`. That's section 7's point, measured.
- **It writes into the member's `obj`, and only there (measured in step 1, pinned as a test):** `.NETCoreApp,Version=v10.0.AssemblyAttributes.cs`, `<name>.AssemblyInfo.cs`, `<name>.AssemblyInfoInputs.cache`, `<name>.GeneratedMSBuildEditorConfig.editorconfig` and `<name>.csproj.CoreCompileInputs.cache`, and `<name>.sourcelink.json` inside a git repository. They are what a build writes before the compiler, and some are compiler inputs (`AssemblyInfo.cs`, the editorconfig). Version 2's run of `-t:Build` also wrote `bin` and `deps.json`; the query doesn't run those targets. Redirecting `IntermediateOutputPath` would be another leaking property, so the files are written as a build writes them, and the option's text says so.
- **An already-built project gives no arguments** (`CoreCompile` is skipped as up to date). `-p:NonExistentFile=__NonExistentSubDir__/__NonExistentFile__`, as Visual Studio's design-time builds use, makes it run, and wrote nothing more (measured). It is another of the query's own properties (section 7).
- **Generators:** the arguments name the analyzers (`/analyzer:`), and step 1 runs their generators with the options of `/analyzerconfig:`. Without them a `[JsonSerializable]` context doesn't compile (CS0534, measured).

## 6. Which SDK

- **Measured:** the out-of-process query, started by the install's own `dotnet` in the entry's directory, ran SDK 8.0.425 under a `global.json` pinning it, and 10.0.401 without one. In-process `MSBuildLocator.RegisterDefaults()` ignored that `global.json` (#1853).
- **A real build evaluates every project with the entry's SDK**, whatever `global.json` sits by a member. The reader saw `MSBuildWorkspace`'s build host moved by a `global.json` in the C# project's folder.

So every MSBuild run here is out of process, started in the **entry's** directory, and reports the SDK it ran: the logger records `MSBuildBinPath` from the first project's evaluation, or `BuildStarted`'s message. **Decline if that is not the SDK borzoi resolved for the entry.**

## 7. The query's own properties reach every child

`BuildProjectReferences=false`, `DisablePackageAssetsCache=true`, and in section 5 `SkipCompilerExecution`, `ProvideCommandLineArgs` and `NonExistentFile`, are global properties, so every project's evaluation sees them. Measured in section 5: one reached `DefineConstants`. Taking them out of the reported set by name also hides a real `AdditionalProperties="BuildProjectReferences=false"`, which a real child does carry.

So: **decline where any document outside the SDK** (the project's own files, its packages, `Directory.Build.*`) **names one of these properties anywhere in its text, or where any `<ProjectReference>`'s metadata does.**

Matched **by text**, case-insensitively, over each document's whole text: a property reaches a project as much through a read (`$(BuildProjectReferences)` in a condition, a `DefineConstants`) as through a write. `ParsedProject::foreign_definitions` records what a document *defines*, so it can't be used: the props file of section 5, which reads `BuildProjectReferences` and defines `NO_PROJECT_REFERENCES`, defines neither of the query's properties. The documents are those MSBuild imported, from the query's own log (every import it reports), for the entry and each member.

The names: `BuildProjectReferences`, `DisablePackageAssetsCache`, and for the members `SkipCompilerExecution`, `ProvideCommandLineArgs` and `NonExistentFile`. A text match over-declines (a comment naming one), which costs a reference, never an answer.

**The rule gets a test of its own**, in step 2: a document that reads one by `$(…)`, one that names it in a condition, one in a package's targets, one in an imported file, a `ProjectReference` with `AdditionalProperties="BuildProjectReferences=false"`, and the control with none, each declining or not as it should, against the real build's defines (section 5's measurement is the case where the leak changes the answer).

## 8. The F# project's own targets, and the option

The query runs the entry's targets up to `ResolveReferences`: `BeforeBuild`, `PrepareForBuild`, `PreBuildEvent` (the user's pre-build command), and everything hooked onto them. It also runs each C# member's targets up to `CoreCompile`, their pre-build commands among them. All of it is under the one option, `enableCSharpProjectReferences`, whose text must say that it runs the F# project's build targets, its pre-build command among them, and the C# projects'. The user has agreed to that.

**The pre-build command runs on every query**, so how often a query runs is part of the option's cost, and is capped:
- a query runs only when its answer is asked for and missing or stale (section 10), never on a timer or on every edit;
- a query that fails is not run again until one of the files it named changes (its log names them, as for an answer); a failure is an answer, "decline", with the same freshness;
- at most one query at a time per entry, and a second request waits for the first's answer;
- at most a fixed number of queries per entry per hour (say 6); past it the reference is unread, and the decline says why.

So a command that fails, or a project that keeps changing, runs the command a bounded number of times.

## 9. What it writes

**Measured**, the entry's query (section 2's targets, with `-p:DisablePackageAssetsCache=true`):
- one file, `obj/Debug/<tfm>/<name>.fsproj.AssemblyReference.cache` (`ResolveAssemblyReference`'s state);
- the entry's empty `bin/Debug/<tfm>`, `obj/Debug/<tfm>`, `…/ref` and `…/refint` directories (`PrepareForBuild`).

With version 1's query, the members' queries wrote `A.assets.cache` and `L.assets.cache` (the reader's finding); `DisablePackageAssetsCache=true` writes none. Section 5's run writes more, listed there.

**Whatever is still written is stated in the option's text**, or redirected where the redirect doesn't leak (section 7).

## 10. Freshness

The honest promise: *as MSBuild answered when last asked; asked again when a project, an import, `global.json`, a response file or a restore file that it named has changed.*
- The files come from the query's own log: every import MSBuild reports, and every project started.
- Their stamps are checked **when an answer is used**, not only on watch events.
- An answer is thrown away if one of those stamps changed while the query ran (each stamp read before and after).

What it can't promise:
- files above the workspace that it doesn't name;
- files that don't exist yet but would be imported if they did (`Exists(…)` conditions);
- the environment.

That's said beside the claim. "Never on a `.cs` edit" is dropped: a `.cs` file can be an import's condition's subject, or a generator's input.

## 11. Limits

- Every MSBuild run has a timeout, and on it the whole process tree is killed (`borzoi_spawn`'s bounded commands kill the tree; check that they do for `dotnet msbuild`'s nodes, under `-m:1` and `-nodeReuse:false`).
- A cap on queries at once.
- `-m:1`.
- `DOTNET_CLI_USE_MSBUILD_SERVER=0`.
- Properties passed with `-p:` are escaped (`;` as `%3B`, `%` as `%25`).
- A `<ProjectReference>` with `Targets=` metadata is declined: it asks for other targets than `GetTargetPath`/`Build`.

## 12. Time (measured, version 1's query, 50 projects)

- The entry's query: 2.6 s cold.
- 39 members in one batched run: 2.0 s.

Section 2's query and section 5's member runs do more, and steps 3 and 4 must measure them, cold and warm, on a real repository.

## The claim

For an F# project that borzoi analyses, every C# project the helper compiles is one that a plain `dotnet build` of that project (no `-c`, no `-p:`) would compile against, with the same global properties and the same compiler arguments, as MSBuild answered when last asked; or the reference is unread.

**Outside it:**
- building through a solution (measured: it assigns referenced projects' configurations itself);
- targets that act differently when references aren't built;
- changes the freshness rule can't see (section 10);
- an entry whose own build fails.

## What gets deleted

- **`plan_csharp_builds`, `CsharpPlan`, `CsharpBuild` and the C# use of the recovered frameworks**, in a pull request of its own, now that #2283 has merged: nothing offers them. Its claim is a deletion's: nothing reads them.
- **Later, with step 4:** the sidecar's `MakeWorkspace` and `MSBuildWorkspace`, and the protocol's per-closure framework map (`project_tfms`, `MissingProjectTfm`).
- **Kept:** `resolve_transitive_project_tfms`, `transitive_project_tfms`, `pick_producer_tfm`, `env_ref_tfms` and `entry_ref_tfms`, which the F# graph walk uses.

## The pull requests, in order, each with one claim

1. **Compiler arguments for one C# project** (written: `claude/csharp-compiler-arguments-2279`).
   - *Claim:* for one C# project with given global properties, the compiler's own arguments give the real build's defines, references and public types, or we decline.
   - The sidecar's `compileArguments` compiles from the arguments with Roslyn's parser, no MSBuild loaded, running the generators they name, a reference to an unbuilt project read from our own DLL.
   - Rows, each against a real `dotnet build`: a define from the project's own props, and a generator-written JSON context (SDK 10 and 8); an unbuilt C# reference; an already-built project (the compiler step forced with `NonExistentFile`); each framework of a two-framework project; what asking writes under `obj/` (five files, and `<name>.sourcelink.json` inside a git repository), pinned; the declines.
   - No `MSBuildWorkspace` tests. Nothing in the server calls it.
2. **The deletion** above.
3. **The entry's query alone (test-support), with `compare3.py`'s comparison as a test that is shown to fail.**
   - *Claim:* its (project, globals) pairs and resolved items are the real build's, or it declines.
   - Rows: section 2's steering targets (`BeforeTargets="BeforeBuild"`, which agrees; `BuildDependsOn`, which declines; `BeforeTargets="CoreBuild"`); section 3's stale restore, for the entry and for a member alone, each checked before any restore, and a restore that fails; section 4's `ReferenceOutputAssembly="false"` and a target removing a reference; section 7's text rule and its rows; section 1's blind spots (resolved items, a reference listed twice, a real `BuildProjectReferences=false`, a reference from an imported file); every table of the parked change, the grid reshaped (section 2). No product change.
4. **The members.** Step 3's (member, globals) pairs, each given to step 1, with section 7's text rule over the member's imports.
   - *Claim:* each member's preprocessor symbols, references and types are the real build's, over #2277's test (one and several frameworks, a `Directory.Build.props` on `TargetFramework`).
5. **The switch:** the option offered again, its text per section 8, the query's cap per section 8.
6. **Freshness** (section 10).
7. **Limits** (section 11).
