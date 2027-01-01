# #2504: a library that builds somewhere else than we look

- **Branch:** `claude/outputs-in-another-folder`, one commit, `286c744e3`, on `origin/main` `4f38c3a8b`.
- **Status:** pushed, ready for Codex's first round. It had none before.
- **This replaces the two wider versions** that earlier commits of this report describe.

**"Part of", not "Fixes":** the issue is done when we don't read an old build of any project that sends its output elsewhere, and five settings that do so aren't covered. Whether it can be closed all the same is for you or the user to say.

## PR text

TITLE: Don't read a library's old build if it builds into another folder

Part of #2504.

If you give a library a `RuntimeIdentifier` or an `OutputPath` after you've built it once, its old DLL stays in `bin/Debug/net10.0`, and no later build replaces it. We went on reading that old DLL. So a project that uses the library was told that `Lib.value` is an `int`, long after it had become a string, and go-to-definition went to the wrong branch of an `#if`.

Now we don't read that DLL if the library says that it builds elsewhere. You get the message that a missing build already gives. We look for two signs:

- the library, or a file of its own that it imports, writes `OutputPath`, whatever the value or condition;
- its `RuntimeIdentifier` isn't empty.

We don't work out where the new build is, so such a library's names aren't explained at all. The issue says that this is enough for now.

**What stays as it is on main.** We can still read an old DLL if the library is moved in another way:

- by another setting, such as `OutDir`, `BaseOutputPath`, `ArtifactsPath`, `UseArtifactsOutput` or `AppendTargetFrameworkToOutputPath`;
- by something that depends on a condition on `Configuration` or `Platform`, where we assume `Debug` and `AnyCPU` and an ordinary build starts without them;
- by the environment, the command line or `Directory.Build.rsp`;
- by a target that copies, moves or deletes the DLL.

**What it costs.** A library that writes `OutputPath` only for `Release`, or to where it would build anyway, is left out needlessly once it's built.

## Which real projects it concerns

I searched the text of 46 F# projects with references, 42 of them in the F# compiler's repository and 4 in Myriad. They reference 28 F# projects.

| | |
|---|---|
| referenced projects that write `OutputPath` | 14 of 28 |
| referenced projects with a `RuntimeIdentifier` that isn't empty | 3 of 28, all build tools, and all among those 14 |
| projects that reference one of these | 34 of 46 |

- **All of them are in the F# compiler's repository.** 13 of the 14 write `OutputPath` only if `BUILDING_USING_DOTNET` is `true`, and the other always. That repository builds into `artifacts/bin` in any case, as its build SDK sees to that. So we find no DLL there, before and after this change.
- **I can't show that any real project is wrong today.** For that, a library must have been built in the usual folder first, and a repository's text doesn't say so.
- **The two signs avoid four needless cases there:** two projects write an empty `RuntimeIdentifier`, and two write one only for the `Proto` configuration.
- **No referenced project writes any of the five other settings.**

**This corrects what I told you before:** I had counted 11 projects with `OutputPath`, and none with a `RuntimeIdentifier` that holds. I had missed references whose path is written with a property.

## How we know

- **`outputs_elsewhere`:** 13 settings, each with two real builds of Lib (SDK 10.0.401). The first is ordinary. The second has the setting, and turns `Lib.value` into a string. In 7, the build goes elsewhere, and we must say that Lib isn't built. In 6, it replaces the first, and we must answer from it.
- **A unit test** of the rule itself, with a file that we can't read, and writes under conditions and in a target.
- **Undo checks:** three, one for each sign and one for a `RuntimeIdentifier` that we can't tell. Each is caught, the first two by the real builds as well.

## Known, and not fixed here

- Each of the five other settings moves a build and gives a wrong answer, as on `main`. The version before this one had a real build for each.
- So do three ways to hide a `RuntimeIdentifier` behind a condition that our `Debug` or `AnyCPU` decides, which I built too.
- **The DLL's name has the same weakness,** if `TargetName` depends on such a condition.

## Checks

**On this commit, built from its own source:** `cargo fmt --check`, workspace clippy, featureless clippy and strict docs of `borzoi`, the hostile library's tests, which check `boundaries.tsv`, and all 1,276 unit tests of `borzoi`. Then 38 of its integration tests: the 13 real settings, every comparison of references with a real build, and the web projects end to end. All passed.

**Merged with the final `claude/leave-out-other-builds-2278` (`868e54d03`),** which changes the same structures: no conflict, and clippy is clean. All 1,284 unit tests of `borzoi` pass, and so do the real builds of both changes. So either can land first.

**Left to CI:** the other integration tests of `borzoi`, the sweeps, and `project-corpus-gate.sh`, which needs the corpus. Other SDKs than 10.0.401 had no real builds.

**No fresh subagent saw this version,** to save quota.
