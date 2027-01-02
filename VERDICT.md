# Design review of 1852

**Verdict.** The SDK's rule is right, and worth using, but don't land the commit as it stands. All the findings of rounds 2 to 4 are real, but only some can happen in an ordinary project. They keep coming because the change tries to list, name by name, everything that can disturb the SDK's conflict step. MSBuild is too open for that list ever to be complete: I found another gap in a few minutes. A positive condition can replace the list: *we have seen all the build files, and the project runs no build code of its own*. The claim can also shrink to the only clashes where it changes an answer. I expect most or all of the 25 projects to keep the gain, but that needs a recount.

"Checked" means that I ran it on real SDKs (8.0.428, and 10.0.401 where I say so). "Read" means that I only read the code. I didn't run borzoi itself.

## 1. The findings

| Finding | Real? | Could an ordinary project hit it? |
|---|---|---|
| **R2.1** wrong targeting pack | Yes, checked: with `TargetingPackVersion="8.0.0"` the build keeps the package's `System.Text.Json` 8.0.5; with the SDK's own 8.0.34 it keeps the framework's | **Yes.** The reproduction is contrived, but the cause isn't: we take the highest pack on disk. One developer's package cache had over 30 versions of the 8.0 pack |
| **R2.2** `FileVersion` metadata on a `Reference` | Plausible, not run | No. It needs a target placed before a private SDK target |
| **R2.3** copies with other documentation | Yes (read) | **Yes.** The report names a real package, `WoofWare.Myriad.Plugins` 2.3.2 |
| **R2.4** the test counts unsettled cases as settled | Yes (read) | Not a product defect |
| **R3.1** a target edits `ResolvedCompileFileDefinitions` | Yes (pinned in the branch's real-build test) | No. In the cache survey below, one package writes that item (`Microsoft.NET.ILLink.Tasks`), in its trimming step |
| **R3.2** aliases only in the assets file | Yes (read) | Hardly: F# has no extern aliases |
| **R3.3** pack restored as a package | Plausible, not run | Rarely, as it needs `UsePackageDownload=false`. It has the same cause as R2.1, so the fix is worth keeping |
| **R4.1** `ResolvePackageDependenciesForBuildDependsOn` | Yes, checked on 10.0.401, but **only if the property is set after `Sdk.targets`**. Set in `Directory.Build.targets` it does nothing, as the SDK overwrites it; package targets are imported early too (read) | No |
| **R4.2** restore on demand | Yes: the rules are evaluated before the restore (read), and an override does reverse the choice (checked) | The gap is ordinary: any project not yet restored, if the host turns this on. A wrong DLL also needs a package that changes the rule, and I found none for current frameworks |
| **R4.3** `hidden_content` ignored | Yes (read). The documentation of `ForeignDefinitions` tells callers to check it, and this caller doesn't | An import that we can't decide is ordinary. One that hides a conflict rule isn't |
| **R4.4** globals from the caller | Yes, checked on both SDKs | **Not in the shipped server.** Only tests and the test-only `corpus-diff` crate pass any (`crates/lsp/src/workspace.rs:1469` passes an empty map) |

**Cache survey (checked).** I searched the `build` files of about 1,240 cached packages: 2,771 files, 191 packages with targets.
- None defines `PackageConflictOverrides` or mentions `_HandlePackageFileConflicts`.
- Only `Microsoft.NETCore.App` 2.x and `NETStandard.Library.NETFramework` set `PackageConflictPreferredPackages`.
- About 20 add `Reference` items, which is ordinary and matters.

## 2. What they have in common

There are two kinds:

- **"We didn't look"** (R2.1, R3.3, R4.2, R4.3, R4.4). Information was missing, and the code took that for "nothing unusual". These can be closed for good.
- **"Somebody reached into the SDK's private steps"** (R2.2, R3.1, R4.1). These can't be closed by a list.

**The list is the wrong approach.** `sdk_inputs::changed` only looks at names that outside files *define*. This target defines none of them:

```xml
<Target Name="Mine" BeforeTargets="BeforeBuild"
        DependsOnTargets="_HandlePackageFileConflicts" />
```

With two packages that tie on assembly version, the build then gave the compiler the lower file version (checked on 10.0.401, also with `BeforeTargets="ResolveLockFileReferences"`). The change would call that clash settled (read). `the_lists_of_the_sdks_inputs_are_complete` can't catch it: it proves that the list covers the SDK's names, not the ways to disturb them.

The repository already has the closed form. `project_compiler` in `crates/lsp/src/sdk_language.rs` refuses on hidden content, on globals, on any `…DependsOn` property and on any outside build code.

**The guard seldom matters.** An unsettled clash falls back to the highest assembly version (`semantic.rs:5677`). So where assembly versions differ, settled and unsettled nearly always give the same DLL. All the rows of `reference_choice_msbuild_diff` about a project's own rules (`own-*` and `alias`) use packages with *different* assembly versions. Several are pinned as "not settled, and WRONG", with the DLL that the rule would have picked. So no real-build row shows the guard changing an answer.

**Ordinary ties are mild.** I compared 37 pairs of 8.0 package DLLs with the framework's DLL of the same assembly version. In 36, the public types and members have the same names. The exception is `System.Security.Cryptography.Xml`, with two more in the package. 35 pairs had the same XML documentation.

## 3. The smallest claim worth landing

> Two referenced DLLs, each from a restored package or from the targeting pack that the restore settled on, have the same file name, assembly name, key and assembly version. We use the one with the higher file version, or the pack's if those tie too. We do so only if we evaluated every build file after the restore, and the project's own files run no build code. Everything else is as on `main`, except that exact copies with the same documentation count as one.

**The positive condition, and its evidence:**
1. `project.assets.json` was on disk, so its generated imports were evaluated. Decline after a scratch restore.
2. `hidden_content` is `None`, and the caller passed no globals.
3. No file outside the SDK **and outside the restored package folders** has a target, a `UsingTask` or a target selection. `ForeignDefinitions` records the file for each.
4. No outside file, a package's included, adds a `Reference` item, apart from `NETStandard.Library`'s own. That's a third DLL that we may not know.
5. The pack is the one that the assets file names, or the only one installed (`is_the_builds`, as now).

**Goes:**
- The item, target, task, metadata and property lists in `sdk_inputs.rs`, and their completeness test.
- The claim for differing assembly versions, where `main` already gives nearly always the same answer.
- Clashes of three or more DLLs, and with them `may_be_left_over`. A group made only of copies stays.
- The older frameworks that are packages (`FrameworkPackage`).
- The test rows for a project's own rules. Replace them with one row per condition above, **using packages that tie on assembly version**.

**Stays:** `choose` for pairs, file versions, `may_replace`, `is_the_builds`, the alias flag from the assets file, `contents_with_docs`, the real-build comparison, and the random test cut down to pairs.

**What it gives up, of the 25:**

| Condition | Projects left |
|---|---|
| Recommended | Up to 25; **needs a recount** |
| No outside build code at all, packages included | 11 (the report's count) |
| Exact copies only, with no SDK rule | Probably 3 or fewer |

The first row is my inference. The report blames the drop from 25 to 11 on targets in everyday packages, which condition 3 leaves out. The single netstandard2.0 project may go, and so may any with three DLLs of one name. It also declines every project with a target of its own. The 673 are mostly one-package projects, so they won't show that cost; the six real ones don't change either way.

**One point needs a decision.** In one respect this is wider than now: a *package* that rewrites the SDK's rule no longer makes a clash unsettled. I think the owner's ruling on deliberately awful builds covers that, and the survey supports it, but it's the owner's call. If the answer is no, take the 11. I wouldn't land a longer list.

If a smaller first step is wanted, land exact copies on their own. That needs no knowledge of the build, and by the report it accounts for all 200 answers gained in `alias_resolve_through_diff`.

**A different design, not needed now:** compare what the two DLLs offer, and pick either if it's the same. That wouldn't depend on the build at all. But 24 of my 37 pairs differ in some detail of our projection (in `System.Text.Json`, for instance, whether a property has a setter), so it needs its own rule for which differences are harmless.

## 4. What the description should say it doesn't claim

- A package whose build files change how the SDK settles conflicts, edit its reference items, or run its conflict step early.
- A project that sets the SDK's conflict inputs itself without a target: `PackageConflictOverrides`, `PackageConflictPreferredPackages`, or a `…DependsOn` property after `Sdk.targets`.
- Properties from the command line, a response file or the environment.
- An assets file that is older than the project.
- Clashes that stay as on `main`, **which can be wrong (#1530)**: a project's output is involved, keys or file names differ, three or more DLLs share a name, an older framework is a package, or the framework replaces a package whatever its version.
- "As on `main`" doesn't mean "no answer". In a tie `main` keeps both DLLs, so it can still offer a type that the compiler never sees.
