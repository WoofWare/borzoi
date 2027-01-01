# #2278, point 2, started again: an entry that asks for another build

- **Branch:** `claude/leave-out-other-builds-2278`, one commit, `ca800841a`, on `origin/main` `780c3559c`.
- **Status:** pushed, ready for Codex's first round.
- **This is a restart** of `claude/parked-reference-asks-for-a-build-2278`, which took three rounds. It follows the independent verdict. 347 lines are added, about 100 of them code and its documentation. The old change had 2,377.

## For the pull request's description

> This restarts `claude/parked-reference-asks-for-a-build-2278`, which took three review rounds, with a narrower claim.

**The user should know:** the issue's point 3 then ends as "not claimed". That's less than its "done when" asks for.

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
- metadata outside the ten, such as `ResolveableAssembly`.

All of these were wrong on `main` in real builds, and still are. The parked branch has the cases.

## How we know

- **In memory,** each of the ten names in 14 arrangements: alone, beside a plain reference before and after, in another spelling, through Mid, all at once, in Mid only, unused, and for one framework of two.
- **Real builds (SDK 10.0.401).** App has the name on its reference to Lib, and gets Lib plainly through Mid. Lib's ordinary DLL is on disk. Every DLL that we list must be the build's. What App really gets:

| Name | The build's Lib |
|---|---|
| `SetConfiguration`, `AdditionalProperties` (Release) | `bin/Release/net10.0` |
| `SetPlatform` (x64) | `bin/x64/Debug/net10.0` |
| `SetTargetFramework` (net8.0) | `bin/Debug/net8.0` |
| `BuildReference`, `Targets`, `Properties`, `UndefineProperties`, `GlobalPropertiesToRemove`, `SkipGetTargetFrameworkProperties` | none |

  Without the rule, all ten rows fail: we listed Lib's ordinary DLL. The `SetTargetFramework` row has the shape of `FSharp.Compiler.Service.Tests`, which I didn't build itself.
- **The graph's property test** has the new kind of edge too.
- **Undo checks:** seven. Six are caught, one of them only after I'd added a row for it. The seventh, normalising the path before comparing it, can't be seen on Unix, where the evaluator has done that already. On Windows it hasn't.

## Which real projects lose a reference

I searched the text of the F# compiler's repository and Myriad: 46 F# projects with references. **Two are affected,** the same two that the reviewer found. By reading, not building:

| Project | Loses | Was it wrong on `main`? |
|---|---|---|
| `FSharp.Compiler.Service.Tests` | `FSharp.Compiler.Service` (asks for netstandard2.0), `FSharp.Core` (netstandard2.1) | **Yes, both.** Both also build for a newer .NET, which is what a plain reference picks. |
| `FSharp.Core.UnitTests` | `FSharp.Core` | **No.** It asks for the framework that it would have got anyway. This loss is needless. |

That repository sends its output to `artifacts/bin`, where we don't look. So we have no DLL for these today, and nobody there has seen a wrong answer from this.

`FSharp.Compiler.Service` itself has three more such references, all with `ReferenceOutputAssembly="false"`. They cost nothing.

## Checks

**On this commit:** `cargo fmt --check`, workspace clippy, featureless clippy and strict docs of `borzoi`, the hostile library's tests, all 1,275 unit tests of `borzoi` and all 832 of its integration tests. All passed.

It merges cleanly with `main` at `b631b496e`, and with `claude/outputs-in-another-folder`.

**Left to CI:** the sweeps and `project-corpus-gate.sh`. Other SDKs than 10.0.401 had no real builds.

**No fresh subagent saw this.** The independent review asked for exactly this rule, and you asked us to save quota.
