# #2465, first half: the web SDK's `<Compile Remove="wwwroot\**" />`

- **Branch:** `claude/web-sdk-compile-remove-2465`, one commit, `1abeb092b`, on `origin/main` `7ffdad020`.
- **Status:** pushed, ready for review.
- The second half (library names) is `claude/item-definition-defaults-2465`, report `web-references`. It sits on top of this branch, because its end-to-end test needs both.

## The brief had the order wrong

The brief says that the web SDK's `Remove` runs on the list of files in the project. **It runs before it.** In all six SDKs it's in the SDK's props, ahead of the project's own items. So a source file under `wwwroot` that the project lists is compiled, by MSBuild and now by us. The `Remove` can only take a file that `Directory.Build.props` or a package's props added.

## What we do now

- A `Remove` of `Compile`, `CompileBefore` or `CompileAfter` takes away what MSBuild takes, or we say that we aren't sure.
- **If there are no such items yet, it does nothing**, whatever it names and whatever condition it's under. That's the ordinary web project.
- Otherwise we match plain paths, `dir\**`, `@(Compile)`, and lists that we know exactly. The web SDK's other `Remove` names `@(_WebToolingArtifacts)`, a list filled by wildcards. We don't expand it, but we know that everything in it is under `Properties/`, and that's enough unless one of the files is there too.

## How we know

- **`fsproj_web_sdk_compile_diff`:** 25 projects on each of the six SDKs, evaluated by that SDK's own MSBuild: Web, Razor, Blazor and plain projects, with source files in `wwwroot`, files added early, and `Remove`s of their own. On every SDK 22 are exact, 3 unsure, none wrong. On `main` it was 2 exact and 23 unsure.
- **The same file checks** that `wwwroot\**` and `@(_WebToolingArtifacts)` are the only `Remove`s of Compile items in any of the SDKs outside a target.
- **`compile_remove_diff`:** 16 spellings of an item against 34 of a `Remove`, for two item types, on four SDKs (the oracle can't load SDK 11). Per SDK: 620 exact, 150 of them with the item gone, 436 unsure, 32 rejected by MSBuild, none wrong.
- **Mutations:** nine, each caught. One survived at first (the Turkish `i`), and has a unit test now.

## What the subagent found

It tried about 390 projects and found one wrong answer, now fixed: an item spelt `sub/` stayed after `Remove="sub/**"`.

**Needless "unsure" cases it noted,** none in a web project that only lists its files:
- names or a project folder outside ASCII;
- `*.cs` and other wildcards on file names, if a listed file is in the folder;
- `@(Content)`, `@(None)` and transforms.

## Checks

**On this commit, built from its own source:** `cargo fmt --check`, workspace clippy, `borzoi-msbuild`'s featureless clippy, all unit tests of `borzoi-msbuild` and `borzoi`, and the integration tests that concern Compile items, web projects and references. All passed: 1,685 and 1,263 unit tests, and 26 integration tests, all but one of them in `borzoi-msbuild`.

**On an earlier version, together with the second half** (before the last rebase): every test of `borzoi-msbuild` and `borzoi`. Two failures belonged to this half, and both are fixed here. `items_uncertain_linking_project_does_not_donate_defines` and `symbols_for_linked_ignores_items_uncertain_linking_project` wanted an uncertain list, and got one from a `Remove` that we can now carry out. They use a condition now that we really can't decide.

**A mistake that I corrected:** this branch and the second half shared a build folder, and one run of this branch tested the other's code. I threw that run away. The one above rebuilt both crates from this branch.

**Left to CI:** the corpus sweeps (no manifest moves here), `project-corpus-gate.sh`, strict docs on the rebased commit, and the full integration suites on it. Codex not run.

## Not checked

- A build under a Turkish culture. We decline where it would matter.
- `EnableDefaultCompileItems=true` is still always unsure (`OutputPath`). That's separate and was so before.
