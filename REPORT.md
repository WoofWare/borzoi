# #2465, second half: library names in web and worker projects

- **Branch:** `claude/item-definition-defaults-2465`, one commit, `ecdf19e9c`, **on top of `claude/web-sdk-compile-remove-2465`** (`1abeb092b`). Its end-to-end test needs both, so please merge that one first.
- **Status:** pushed, ready for review.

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
2. **A library that sets `RuntimeIdentifier`** builds into `bin/Debug/net10.0/linux-x64/`, and we don't find it there. The probe looks only at App's own flags, so I don't know if the server tells the user. Worth an issue.

**It noted two needless declines that a real repository could have:** a `GlobalPropertiesToRemove` default that names `TargetFramework;RuntimeIdentifier`, and a `PrivateAssets=all` default.

A project that targets several frameworks wasn't tested with real builds here.

## Checks

**On this commit, built from its own source:** `cargo fmt --check`, workspace clippy, `borzoi-msbuild`'s featureless clippy, all unit tests of `borzoi-msbuild` (1,687) and `borzoi` (1,263), and 29 integration tests that concern Compile items, web projects and references. All passed. The end-to-end web tests are among them.

**On an earlier version** (before the last rebase and two fixes to tests): every test of both crates, and strict docs. One failure belonged to this half. A unit test took `$(Names)` for a value that can't be harmless, but nothing set `Names`, so it was empty and harmless. It has a value now.

**`generic_item_verdicts.txt` moves by 20 lines**, all from "not exact" to "exact, 0 rows": projects with a default for references and no reference. The test holds each to MSBuild. #2278 moves five lines of the same file, so whichever is merged second will have to regenerate it.

**Left to CI:** the corpus sweeps, `project-corpus-gate.sh`, and the full integration suites and strict docs on the rebased commit. The sweeps started on the earlier version, but the time limit stopped them before one had finished. Codex not run.
