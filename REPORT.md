# #2465, second half: library names in web and worker projects

- **Branch:** `claude/item-definition-defaults-2465`, one commit, `590078eda`, **on top of `claude/web-sdk-compile-remove-2465`** (`35edb277e`, as it stands in #2503). Its end-to-end test needs both, so please merge that one first.
- **Status:** pushed, both findings of Codex's third round are answered. **One part is left for the user; see below.**

## Done: a web project answers as a console project does

`web_project_answers` puts one source file in a console, a web and a worker project, restores each with each of the six SDKs in the devshell, and asks the server about every place in the file. **All 18 projects answer, and the web and worker answers are the console's, place for place.**

A second test does `dotnet new web`, `webapi` and `mvc` for F# with SDK 10.0.401, restores them, and gets an answer for ASP.NET Core's `WebApplication` in each. `mvc` is less one package that the devshell doesn't have. The `giraffe` template can't be had offline, so I didn't try it.

## What we do now

- **A default that an `ItemDefinitionGroup` gives to `ProjectReference` counts only if the project has a reference.**
- **We accept one default: the web and worker SDKs' own.** Every part of `GlobalPropertiesToRemove` must be empty, `WebPublishProfileFile`, or `%(GlobalPropertiesToRemove)`, which stands for an earlier default that we've looked at already. And:
  - `WebPublishProfileFile` must be unset. That's stricter than "not a global": the SDK sets it only when a publish profile is in use. So the evaluator no longer needs to know which properties are globals, and that part of the change is gone.
  - `_GlobalPropertiesToRemoveFromProjectReferences`, which MSBuild puts straight behind the list, must be unset, and nothing outside the SDK may write it, in a target or out of one.
- **Every other default counts, as on `main`.** That includes your two examples, `TargetFramework;RuntimeIdentifier` and `PrivateAssets=all`.

**Not covered, and said so beside the rule:** a task output whose property name is worked out during the build (`<Output PropertyName="$(Name)" …/>`). It could write the property behind the list. Packages such as Nerdbank.GitVersioning write their properties that way, so doubting it would cost every project that uses one its references.

**Left for the user:** I was also asked to say this in `crates/msbuild/AGENTS.md`, under what's out of domain. That file is part of the instructions that every Claude session and reviewer here follows, and I only have the ruling second-hand, so I didn't change it. There's no such sentence yet for the compiler's settings either. What I'd propose:

> - **A property whose name is only worked out during the build**, such as `<Output PropertyName="$(Name)" …/>`. We take it not to be one of those that we look for (the compiler's settings, what reaches a reference), as packages such as Nerdbank.GitVersioning write their properties that way.

**What the SDKs say themselves:** a new test, `the_sdks_take_no_other_global_property_from_references`, reads every props and targets file in all six. The default above is the only one that names global properties. The property behind it is written once, in a target, and only as `;OutputPath`. It starts with a separator, so it can't join onto the last name.

## How we know

- **`web_and_worker_project_refs_match_msbuild`:** App → Lib → Deep with the web and the worker SDK. Our references are a real build's, and we call them complete.
- **Unit tests** for the rule: other names, joined names, escapes, computed values, the property set in the project, in a target, by a task's output or from outside.
- **Undo checks:** five, each caught.

## What the subagent found

60 real builds: web to worker to web, Razor, stacked defaults, comments and CDATA, late references. Nothing wrong came from this rule. It found two older gaps, which a console project has too:

1. **A reference that only a target adds** is missing, and we don't say so. The branch for #2278 covers this.
2. **A library that sets `RuntimeIdentifier`** builds into `bin/Debug/net10.0/linux-x64/`, and we don't find it there. I've since asked the server itself; see below.

**It noted two needless declines** that a real repository could have, a `GlobalPropertiesToRemove` default that names `TargetFramework;RuntimeIdentifier` and a `PrivateAssets=all` default. They stay declines, as you asked.

A project that targets several frameworks wasn't tested with real builds here.

## What the server says about a library that sets `RuntimeIdentifier`

I built App and Lib for real, and asked for hover and go-to-definition.

- **If Lib was never built in the ordinary folder, the user is told.** Every name from a library answers "No definition available", says that a referenced project has no output in `bin/<configuration>/<target framework>/`, and names a `RuntimeIdentifier` folder as a possible reason. Building doesn't help, and the message says that too.
- **If an older build is still in the ordinary folder, the answer can be silently wrong, and stays so after a rebuild.** I built Lib plain, then added `RuntimeIdentifier` and a `DefineConstants` that makes `Lib.value` a string, and built again. The build has a string. We say `val value: int`, and go to the wrong branch of the `#if`, without a word.
- `OutputPath` in Lib does the same, in both halves. So this is about output folders, not `RuntimeIdentifier`. With `AppendRuntimeIdentifierToOutputPath=false` all is well.

**How likely the second is:** the old build is left out as soon as one of Lib's source files changes, and the user is told then. So it takes a change that only the project file makes, such as a define. I'd expect a new source file or package to go unseen too, but haven't tried. I ran this on the branch for #2278. Nothing there or here touches where a build is looked for, so I expect the same of `main`. For comparison, an ordinary project is wrong in the same way between such a change and the next build, but the build puts it right.

**The simple way out** would be to decline a library whose project sets one of these properties, since we know that we don't look where it builds.

## Checks

**On this commit:** `cargo fmt --check`, `borzoi-msbuild`'s strict docs, and the tests of the hostile library, which check `boundaries.tsv` (`web_project_answers.rs` has its row now). All passed.

**On `667ca5882`,** which differs only by a comment and that row: workspace clippy, `borzoi-msbuild`'s featureless clippy, all its 1,687 unit tests, its census and generic-item tests, and in `borzoi` the end-to-end web tests and the real builds of web and worker projects. All passed. The full suites of both crates were still running when I pushed. If they find something, I'll push the fix and say so here.

**`generic_item_verdicts.txt` moves by 20 lines**, all from "not exact" to "exact, 0 rows": projects with a default for references and no reference. The test holds each to MSBuild. #2278 moves five lines of the same file, so whichever is merged second has to regenerate it.

**Left to CI:** the rest of `borzoi`'s tests, the corpus sweeps, `project-corpus-gate.sh` and strict docs.
