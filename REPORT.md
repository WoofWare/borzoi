# `175-maps`: which projects compile a file, and which reach a project

**Commit:** `131d45904` on `claude/project-maps-175`, on top of `main` (`870379e66`). It's the same change as `00a2c527b`, rebased without a conflict; only that one is in the checks below. It doesn't rest on `hint-path` or #2480.

## What it does

`ProjectMaps` evaluates every F# project under the client's folders, for every framework it targets, and answers two questions:

- who compiles this file?
- who reaches this project through project references?

Each answer has the projects that certainly do, and the ones that we can't be sure of, with the reason. A project that's in neither is ruled out.

**No answer of the server changes:** nothing uses the maps yet. Workspace diagnostics shares the search for project files, and walks the same folders as before.

The design, with the owner's decisions in place of the questions, is `docs/cross-project-references-plan.md`.

## What it doesn't cover

- projects outside the folders;
- files, references and frameworks that a target adds during the build;
- builds with other properties than the server's: another configuration, or what a reference passes on in `AdditionalProperties`.

## How it's known

`project_maps_msbuild_diff` writes 12 folders of 6 projects that compile shared files and reference each other, each time in one of a table of ways, and asks MSBuild about each project and framework. Every certain answer must be MSBuild's. It takes about 45 seconds. An ignored run does the same for 120 folders.

I undid each of 21 parts by itself, and a test fails for each, after two changes: one check turned out to be needless and is gone, and one case needed a file of its own before the test could see it.

## What the fresh reviewer found

It tried about 190 small cases against MSBuild, and broke the claim:

- **Frameworks (two ways).** I worked out the frameworks from the properties at the end of the evaluation. The SDK decides earlier. With a `TargetFramework` in `Directory.Build.targets`, we ruled out a project that does compile the file. We now read the property in which the SDK keeps its decision, and are unsure if the list itself is in doubt.
- **Links.** MSBuild looks for what a project names from where the link is, and we looked from where the project really is.
- **Smaller:** a folder opened twice, a file that isn't there yet below a link, a panic if a project file turns into a link during the search, and a search whose time grew with the square of the number of projects.

All are fixed, and the generated test now has late frameworks, lists in doubt and links. I left `AdditionalProperties` out, and the documentation says so.

What it tried without a break: about 7,600 certain answers on the real corpus, and seven kinds of edit on a long-lived server against a fresh one. It also compared the old and the new search for project files on 400 random folders.

## On real repositories

| | Projects | First time | Again | Unsure of their files |
|---|---|---|---|---|
| The corpus | 24 | 0.8 s | 2 ms | 0 |
| The F# compiler | 74 | about 3 s | 0.2 s | 26 |

The corpus has three projects that are unsure if their SDK's package (`Microsoft.Build.NoTargets`) hasn't been downloaded.

**A cost to know of:** only the framework that the server shows a project as is cached. The others are evaluated each time. The reviewer measured 300 projects of two frameworks with a debug build on a busy machine: 164 s the first time, and 67 s again. I haven't measured that with a release build.

## Checks

These ran on `1b75378b0`, before the last rebase, unless it says otherwise:

| Check | Result |
|---|---|
| fmt, clippy for `borzoi`, the wide run over 120 folders | pass |
| Sweeps `lsp` (5) | pass |
| Project gate, all steps | pass, no manifest moved |
| clippy and strict docs for the whole workspace | pass on `d9eff62a5` |
| All tests of `borzoi`, `borzoi-corpus-diff` and `borzoi-oracle-harness` | pass on `d9eff62a5`: 1277 + 830 for `borzoi`, 0 fail |

`d9eff62a5` is the same commit with a smaller version of this change's own test. Nothing else differs.

**On `131d45904`:** clippy for `borzoi` and the maps' own tests pass by themselves. Everything else passes with step 1 on top: all tests of `borzoi`, the sweeps `msbuild` and `lsp`, and the whole gate.

**The rebase before that took in three commits of `main`, and had one conflict,** in `boundaries.tsv`: both sides had changed neighbouring rows. On `00a2c527b` itself, all of these pass: fmt, clippy and strict docs for the whole workspace, and all tests of `borzoi` (1277 + 832), `borzoi-corpus-diff` (105 + 48) and `borzoi-oracle-harness`, which checks that table. Only the sweeps, the gate and the wide run weren't repeated after the rebase. (An earlier version of this report said that there was no conflict. That was wrong.)

**Not checked:** macOS and Windows.
