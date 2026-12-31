# #2465, second half: library names in web and worker projects

- **Branch:** `claude/item-definition-defaults-2465`, one commit, `d11e297c4`, **on top of `claude/web-sdk-compile-remove-2465`** (`6c3ab8cd5`). Its end-to-end test needs both, so please merge that one first.
- **Status:** pushed, ready for Codex's second round. Its one remark is in: `dotnet new` gets `--no-restore`, so each template is restored once, after the test has edited it.

## Done: a web project answers as a console project does

`web_project_answers` puts one source file in a console, a web and a worker project, restores each with each of the six SDKs in the devshell, and asks the server about every place in the file. **All 18 projects answer, and the web and worker answers are the console's, place for place.**

A second test does `dotnet new web`, `webapi` and `mvc` for F# with SDK 10.0.401, restores them, and gets an answer for ASP.NET Core's `WebApplication` in each. `mvc` is less one package that the devshell doesn't have. The `giraffe` template can't be had offline, so I didn't try it.

## What we do now

- **A default that an `ItemDefinitionGroup` gives to `ProjectReference` counts only if the project has a reference.**
- **`GlobalPropertiesToRemove` counts only if it names a global property that we evaluate with, or one that MSBuild sets itself for a reference** (`TargetFramework`, `Configuration`, `Platform`, `RuntimeIdentifier`, `SelfContained`).

**Why that's safe:** MSBuild builds a reference with the referring project's global properties, less the names in this list. Taking away a name that isn't there changes nothing, whatever the referenced project reads. I used this rather than "nothing in the referenced project reads it", because it needs no knowledge of that project.

`WebPublishProfileFile` is a global only when it's given on the command line, which we never see for any property.

## How we know

- **`web_and_worker_project_refs_match_msbuild`:** App → Lib → Deep with the web and the worker SDK. Our references are a real build's, and we call them complete.
- **Unit tests** for the rule: globals, MSBuild's own names, earlier defaults, computed values.
- **Mutations:** four, each caught.

## What the subagent found

60 real builds: web to worker to web, Razor, stacked defaults, comments and CDATA, late references. Nothing wrong came from this rule. It found two older gaps, which a console project has too:

1. **A reference that only a target adds** is missing, and we don't say so. The branch for #2278 covers this.
2. **A library that sets `RuntimeIdentifier`** builds into `bin/Debug/net10.0/linux-x64/`, and we don't find it there. I've since asked the server itself; see below.

**It noted two needless declines that a real repository could have:** a `GlobalPropertiesToRemove` default that names `TargetFramework;RuntimeIdentifier`, and a `PrivateAssets=all` default.

A project that targets several frameworks wasn't tested with real builds here.

## What the server says about a library that sets `RuntimeIdentifier`

I built App and Lib for real, and asked for hover and go-to-definition.

- **If Lib was never built in the ordinary folder, the user is told.** Every name from a library answers "No definition available", says that a referenced project has no output in `bin/<configuration>/<target framework>/`, and names a `RuntimeIdentifier` folder as a possible reason. Building doesn't help, and the message says that too.
- **If an older build is still in the ordinary folder, the answer can be silently wrong, and stays so after a rebuild.** I built Lib plain, then added `RuntimeIdentifier` and a `DefineConstants` that makes `Lib.value` a string, and built again. The build has a string. We say `val value: int`, and go to the wrong branch of the `#if`, without a word.
- `OutputPath` in Lib does the same, in both halves. So this is about output folders, not `RuntimeIdentifier`. With `AppendRuntimeIdentifierToOutputPath=false` all is well.

**How likely the second is:** the old build is left out as soon as one of Lib's source files changes, and the user is told then. So it takes a change that only the project file makes, such as a define. I'd expect a new source file or package to go unseen too, but haven't tried. I ran this on the branch for #2278. Nothing there or here touches where a build is looked for, so I expect the same of `main`. For comparison, an ordinary project is wrong in the same way between such a change and the next build, but the build puts it right.

**The simple way out** would be to decline a library whose project sets one of these properties, since we know that we don't look where it builds.

## Checks

**On this commit:** `cargo fmt --check`, clippy on all of `borzoi-msbuild`, and its tests for web SDKs, `Remove`s and generic items. All passed.

**On `05de51c80`,** which differs only in the census of SDK files that belongs to `web-remove`: workspace clippy, `borzoi-msbuild`'s featureless clippy, all unit tests of `borzoi-msbuild` (1,687) and `borzoi` (1,263), and 36 integration tests of `borzoi`: every reference comparison and the end-to-end web tests. All passed. **`borzoi-msbuild`'s full integration suite was still running when I pushed.** If it finds something, I'll push the fix and say so here.

**`generic_item_verdicts.txt` moves by 20 lines**, all from "not exact" to "exact, 0 rows": projects with a default for references and no reference. The test holds each to MSBuild. #2278 moves five lines of the same file, so whichever is merged second has to regenerate it.

**Left to CI:** the rest of `borzoi`'s integration tests, the corpus sweeps, `project-corpus-gate.sh` and strict docs.
