# #2504: a library that builds somewhere else than we look

- **Branch:** `claude/outputs-in-another-folder`, one commit, `8c45b473e`, on `origin/main` `822ce0086`, which has #2278 in it.
- **Status:** pushed, ready for Codex's second round. Both findings of the first are fixed.

## Codex's first round

1. **A runtime pack that isn't there on a Mac.** The real builds use the machine's own runtime identifier everywhere now, by `host_runtime_identifier`. I couldn't run them on a Mac.
2. **"Not built", where there is a build.** That case has a reason of its own now. Hover and find-references add this:

> _The analyzer didn't read the build of a referenced project that it found, `/w/Lib/bin/Debug/net10.0/Lib.dll`. The project, `/w/Lib/Lib.fsproj`, writes an `OutputPath` of its own. So that DLL may be an old one, and the analyzer doesn't look for the current one in any other folder. This name may come from that project. Building it again doesn't change this._

For the other sign it says: "has a `RuntimeIdentifier`, which gives its build a folder of its own". If we can't work out the `RuntimeIdentifier`, it says that the project *may* have one. The server's log names the project and the reason in the same way. Nobody is told that there's no build, or to build, unless there's none.

**What the user sees comes from the same record as the references themselves** (`EnvInputs`). If the project changes what it says, they're resolved again, so the sentence can't be out of date. One exception: if a reference couldn't be read for a passing reason, nothing is kept, and then only the log has the names.

**"Part of", not "Fixes":** the issue is done when we don't read an old build of any project that sends its output elsewhere, and five settings that do so aren't covered. Whether it can be closed all the same is for you or the user to say.

## PR text

TITLE: Don't read a library's old build if it builds into another folder

Part of #2504.

If you give a library a `RuntimeIdentifier` or an `OutputPath` after you've built it once, its old DLL stays in `bin/Debug/net10.0`, and no later build replaces it. We went on reading that old DLL. So a project that uses the library was told that `Lib.value` is an `int`, long after it had become a string, and go-to-definition went to the wrong branch of an `#if`.

Now we don't read that DLL if the library says that it builds elsewhere. Hover and find-references name the library, the DLL, and the reason, and don't advise building, as that wouldn't help. We look for two signs:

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

- **`outputs_elsewhere`:** 13 settings, each with two real builds of Lib (SDK 10.0.401). The first is ordinary. The second has the setting, and turns `Lib.value` into a string. In 7, the build goes elsewhere. Then hover and find-references must name Lib, the sign and the old DLL, and not say that there's no build. With the DLL deleted, they must say just that. In 6, the second build replaces the first, and we must answer from it.
- **A unit test** of the rule itself, with a file that we can't read, and writes under conditions and in a target.
- **Two unit tests of the message:** for each sign, with a DLL and without one, what the log gets and how the reference is graded; and what the explanation says for each sign.
- **Undo checks:** seven, each caught: three on the rule, and four on the message (graded as not built, told even if there's no build, and no names in hover or in find-references).

## Known, and not fixed here

- Each of the five other settings moves a build and gives a wrong answer, as on `main`. The version before this one had a real build for each.
- So do three ways to hide a `RuntimeIdentifier` behind a condition that our `Debug` or `AnyCPU` decides, which I built too.
- **The DLL's name has the same weakness,** if `TargetName` depends on such a condition.

## Checks

**On this commit, built from its own source:** `cargo fmt --check`, workspace clippy, featureless clippy and strict docs of `borzoi`, the hostile library's tests, which check `boundaries.tsv`, all 1,294 unit tests of `borzoi` and all 855 of its integration tests. All passed.

**Left to CI:** the sweeps and `project-corpus-gate.sh`, which needs the corpus. Other SDKs than 10.0.401 had no real builds.

**No fresh subagent saw this version,** to save quota.
