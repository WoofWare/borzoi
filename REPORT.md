# #2278, point 2, started again: an entry that asks for another build

- **Branch:** `claude/leave-out-other-builds-2278`, one commit, `8c7509be3`, on `origin/main` `70531a8b5`.
- **Status:** pushed, ready for Codex's fourth round. The finding of the third is fixed.
- **This is a restart** of `claude/parked-reference-asks-for-a-build-2278`, which took three rounds.

## Codex's third round

**We now go by the name of the project file alone,** as you suggested (`file_name_key` in `paths.rs`). Every spelling of a path matches, links to folders included. Another project of the same file name is left out too.

**One change to your rule.** Taking out the non-ASCII characters works for the folder, but not if the accent is in the file's own name: composed `Líb.fsproj` becomes `Lb.fsproj`, and decomposed it becomes `Lib.fsproj`. So all names that aren't plain ASCII, once case is folded, count as one name.

**The cost is none.** Of the 46 F# projects with references, two ask for another build, and neither reaches a second project with such a name. None of the files there has a name outside ASCII.

**The real builds have 15 more rows.** App finds Lib by one path and asks for its Release build, and Mid finds it by another: through a link `Alt`, and through each pair of twins in the hostile library, as the name of Lib's folder. In all 15 the build has only the Release Lib. With whole paths compared, we listed Lib's ordinary DLL in at least seven of them, so this was wrong on Linux too, and not only on a Mac. `boundaries.tsv` now says that this file draws hostile names.

## Codex's first two rounds

**Both found something in the order of the edges,** so there's no edge for this any more. The projects to leave out are a set beside the list of references (`NodeResult::Resolved::other_builds`), filled from every framework. `EdgeKind::OtherBuild`, its merge and the change in `contributions` are gone, and the list of references is `main`'s, untouched.

**Does anything need such an edge in the list? No.** The note that says why references are incomplete comes from the reference that asks, which `main` already marks as doubtful. The warning about cycles reads `main`'s list, and still sees a project that's asked for in another build. A test holds that.

**I added one case to what isn't claimed:** a library that's reached through a C# project. We leave what a C# project references to the sidecar, so it can still bring in the library's ordinary build. I know this from reading the code, and haven't tried it.

**Before you use the text below:** its last sentence says that this took four rounds. That's right only if the fourth finds nothing.

## PR text

TITLE: Leave out a project that the entry asks for in another build

Part of #2278.

In the F# compiler's repository, `FSharp.Compiler.Service.Tests` asks for the `netstandard2.0` build of the compiler, with `SetTargetFramework` on its reference. It also gets the compiler plainly, through `FSharp.Test.Utilities`. We dropped the first reference and followed the second. In a project of that shape, we describe the library's build for the newest .NET, and say nothing of the other, which is the one that the project is really compiled against. So a name that only one of them has is explained wrongly, or not found.

(In that repository itself, nobody sees this: it builds into `artifacts/bin`, where we don't look yet. We built a small project of the same shape to check.)

Now, if the project that you're working on asks for another build of a library, we leave that library out, however it's reached, and say that its references are incomplete. We go by the name of the library's project file, so another project of the same name is left out too. Ten names on a reference count as asking, the same ten as before: `SetTargetFramework`, `SetConfiguration`, `Properties` and so on. In real builds, with the library also reached through another project, each of them gave the project another build of it, or none at all.

**What stays as it is on main.** We can still read the wrong build, and call it certain, if:

- a property, target or item steers how references are built, such as `NuGetTargetMoniker`;
- we couldn't read a reference, and it's a second one to the same library;
- two references to one library differ in `ExcludeAssets` or the other asset lists;
- a reference has other metadata that matters, such as `ResolveableAssembly`;
- a reference leads to a symbolic link to the project file itself, under another name;
- the library is reached through a C# project.

**What it costs.** `FSharp.Core.UnitTests` loses `FSharp.Core` needlessly, because it asks for the build that it would have got anyway. Of the 46 F# projects with references that I searched, it's the only one.

This restarts `claude/parked-reference-asks-for-a-build-2278` with a narrower claim, after an independent design review. That one took three review rounds, and this one took four.

## What was wrong

App can ask for another build of Lib than the ordinary one, such as `SetTargetFramework="TargetFramework=net8.0"` on its reference. We dropped that reference. But if App also got Lib through Mid, or by a second plain reference, we followed that one, and read a build of Lib that App isn't compiled against.

## What we do now

If one of the entry's references has any of the ten names that `main` already knows, we leave that project out however it's reached, and say that the list is incomplete.

- **Mid asking changes nothing.** MSBuild still builds Lib for App in the ordinary way.
- **A reference that the build uses nothing of** doesn't count, as on `main` (`ReferenceOutputAssembly="false"`).
- **Several target frameworks:** if we don't know which one is built, it's enough that one of them asks.

## What it doesn't claim

This is written beside the rule, on `other_builds` in `project_deferral.rs`. I didn't put it in `crates/msbuild/AGENTS.md`: that file is part of Claude's own instructions, which I don't change at another session's request.

- properties, targets and items that steer how references are built, such as `NuGetTargetMoniker`;
- a reference that we couldn't read, which may be a second one to the same project;
- two references to one project that differ in `ExcludeAssets` or the other asset lists;
- metadata outside the ten, such as `ResolveableAssembly`;
- a symbolic link to the project file itself, under another name;
- a project reached through a C# one.

All but the last two were wrong on `main` in real builds, and still are. Those two I know from reading the code. The parked branch has the cases.

## How we know

- **In memory,** each of the ten names in 15 arrangements: alone, beside a plain reference before and after, in another spelling, through Mid, through Mid in another folder, all at once, in Mid only, unused, and for one framework of two.
- **Real builds (SDK 10.0.401).** App has the name on its reference to Lib, and gets Lib plainly through Mid. Lib's ordinary DLL is on disk. Every DLL that we list must be the build's. What App really gets:

| Name | The build's Lib |
|---|---|
| `SetConfiguration`, `AdditionalProperties` (Release) | `bin/Release/net10.0` |
| `SetPlatform` (x64) | `bin/x64/Debug/net10.0` |
| `SetTargetFramework` (net8.0) | `bin/Debug/net8.0` |
| `BuildReference`, `Targets`, `Properties`, `UndefineProperties`, `GlobalPropertiesToRemove`, `SkipGetTargetFrameworkProperties` | none |

  Without the rule, all ten rows fail: we listed Lib's ordinary DLL. The `SetTargetFramework` row has the shape of `FSharp.Compiler.Service.Tests`, which I didn't build itself.
- **Several frameworks:** 150 entries with one, two or three frameworks, where all, one or none of them ask, with the references in the project or in a file that it imports. The set of projects in the graph must be exactly right.
- **A property of the graph:** what the entry asks for is left out as if nothing referenced it, and what any other project asks for changes nothing.
- **Undo checks:** six on the rule and four on the name's key, each caught.

## Which real projects lose a reference

I searched the text of the F# compiler's repository and Myriad: 46 F# projects with references. **Two are affected,** the same two that the reviewer found. By reading, not building:

| Project | Loses | Was it wrong on `main`? |
|---|---|---|
| `FSharp.Compiler.Service.Tests` | `FSharp.Compiler.Service` (asks for netstandard2.0), `FSharp.Core` (netstandard2.1) | **Yes, both.** Both also build for a newer .NET, which is what a plain reference picks. |
| `FSharp.Core.UnitTests` | `FSharp.Core` | **No.** It asks for the framework that it would have got anyway. This loss is needless. |

That repository sends its output to `artifacts/bin`, where we don't look. So we have no DLL for these today, and nobody there has seen a wrong answer from this.

`FSharp.Compiler.Service` itself has three more such references, all with `ReferenceOutputAssembly="false"`. They cost nothing.

## Checks

**On this commit:** `cargo fmt --check`, workspace clippy, the hostile library's tests, which check `boundaries.tsv`, and 36 integration tests of `borzoi`, which are its comparisons of references with real builds. All passed.

**On `0c727ad24`,** which differs by two lines of that test, for the linter: featureless clippy and strict docs of `borzoi`, and all 1,278 of its unit tests.

**On `ca800841a`,** the restart's first version: all 832 integration tests of `borzoi`.

**Left to CI:** the sweeps and `project-corpus-gate.sh`. Other SDKs than 10.0.401 had no real builds.

**No fresh subagent saw this.** The independent review asked for exactly this rule, and you asked us to save quota.
