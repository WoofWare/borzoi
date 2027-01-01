# #1028: projects whose lexer or parser is generated into `$(IntermediateOutputPath)`

**Commit:** `9df5f032f` on `claude/intermediate-output-path-1028`, on `cf2f47fc1`. It replaces `6eeb30a9c`.

**Where it stands (1 January):** finished and waiting for its second Codex round. `9df5f032f` has all three findings of the first round fixed, and its tests pass. I've changed nothing since, and won't until the quota resets on 6 January.

## Codex's three findings, all fixed

1. **A path made inside a condition** (`'obj\$(Configuration.ToLowerInvariant())\' == 'obj/debug/'`) is uncertain again, as on `main`. I turned the rule round as you said: two forms of a condition are recognised on its parsed tree, a plain `$(Name)` against `''` and `HasTrailingSlash('$(Name)')`, joined by `and`, `or` and `!`. Nothing else in a condition may use such a value, wherever it comes from.
2. **Spellings that differ only in case:** if `Lexer.fs` and `lexer.fs` are both there, we ask the file system whether they're one file. If neither is there, we can't ask, and name it. If only one is, they're two files. I tested it on Linux with two links to one file, and not on a Mac.
3. **The slow condition:** it's now parsed a fixed number of times. 500 uses take 19 ms and 2000 take 57 ms.

The narrower rule cost nothing that the tests cover: no line of the manifest moved, and four were added.

**In short:** a project with `<Compile Include="$(IntermediateOutputPath)Lexer.fs" />` was always refused. Now it's analysed, unless a build would make that file again first; then we say so and ask for a build. **Who gains:** projects on FsLexYacc 13 or later, which puts its files in that folder by default, and older ones that set the folder themselves.

## For the pull request's text

> **Who gains:** FsLexYacc puts its output into the intermediate folder only from version 13 on, or if a project says so. Those projects were refused, and are now analysed.
>
> **What shows more often:** #993. `main` already trusts the text of a literal such as `a\`, though MSBuild may write `a/`, by the folder that the build starts in. Some projects that were refused outright now get further, and so give such a text. For example, with this in `Directory.Build.targets`:
>
> ```xml
> <P1 Condition="'$(IntermediateOutputPath)' != ''">a\</P1>
> ```
>
> we say that `P1` is `a\`, and MSBuild says `a\` or `a/`. `main` gave no answer, as it couldn't decide the condition. Without the condition, `main` says `a\` too. We found no list of Compile items that this makes wrong.

## The two things to settle

**1. The value.** We know which folder it is, but not how MSBuild spells it: `obj\Debug/net10.0/` or `obj/Debug/net10.0/`, by where the build starts. So a Compile item's plain path may use it, and nothing else may. A condition, a symbol, a wildcard, an `Exclude`, a `Remove` or a function still gets no answer, as on `main`. The one exception is the two questions in a condition that are described above. The SDK and FsLexYacc 13 both need them.

This covers `UseArtifactsOutput`, `ArtifactsPath`, `AppendTargetFrameworkToOutputPath`, a project's own `IntermediateOutputPath` or `BaseIntermediateOutputPath`, a runtime identifier, a platform, and several target frameworks.

**2. A file that isn't there, or is older than its grammar.** We refuse the project, name the file and its grammar, and say to build. The server notices the build with no watch event. We read when the build makes the file from the project's own `CallFsLex` or `CallFsYacc` target, as the package's rule has changed: up to 12.1.0 it looks at the `.fs` only, and from 12.1.1 at the `.fsi` too. If the target is missing or written otherwise, we say nothing of the file and read it as it is.

## What it doesn't cover

- **Grammars we can't list:** `<FsLex Include="*.fsl" />`, an `Update`, a transform, or a name with an escape in it. We then read the generated file as it is, even if it's old.
- **Links:** nothing is said of a grammar or generated file that is one.
- **FsLexYacc before version 8:** its targets don't say to run before the compiler, so we don't expect them to.
- **A target that changes the folder or the items during the build.**
- **A referenced library whose grammar is newer than its DLL.** We still use the DLL, as `main` does.

## How I know

- **`generated_source_path_diff`** (new, about a minute and a half) has five tests:
  - 60 projects over 20 layouts, each evaluated by MSBuild from two start folders. We answer 46 and decline 14, and every list is right. The property texts that are wrong are pinned as #993.
  - 128 projects that cross both versions of the package's rule, four output folders, and the age of each file, plus 27 odd ones. MSBuild runs the targets, and we must name the files that it makes.
  - Symbols made from a path, projects where the folder isn't known, and spellings that differ in case.
- **The real package:** I restored and built projects with FsLexYacc 11.3.0, 12.1.2 and 13.0.0, each in four states (restored, built, a grammar touched, an `.fsi` deleted). In all 12 we named exactly the files that the next build made. I did this by hand; it isn't a test, as tests have no network.
- **A server test** takes one server through missing, built, edited and rebuilt, in the plain and artifacts layouts.
- **Undo checks:** 31 parts of the last version and 11 of the new code, one at a time, and a test failed each time.

**How many real projects gain?** I can't say: this session may read no repository but ours, and I didn't measure it on our corpus. Of the first reviewer's 351 made-up projects, 129 that `main` refused now get an answer. (I counted that before the last fixes, which only answer less.)

## What the subagents found

**The first one broke my first design,** which decided the text itself. It gave new wrong Compile lists where a condition compared the path's text. I threw it away; what's here is the narrower idea that you agreed to.

**The second had this design only,** and compared about 3,000 projects with MSBuild. It found no wrong Compile list, and nothing lost that `main` had right. It did find these, now fixed:

- `$(DefineConstants);$(IntermediateOutputPath)` put the path's text in the symbols that we claim.
- We asked for a build where the project had no FsLexYacc target or had replaced it, or where the environment held the folder's name in two spellings.
- A few escaped names (`made%5c`) made us name the wrong file.

I then reran about 2,650 of its projects. Nothing was newly wrong but the texts under #993, above. That was before Codex's findings. **Nobody but me has tried to break those fixes,** nor the rule for 12.1.1 and later, which I found while making them.

## Checks

| Check | Result |
|---|---|
| Check | Result |
|---|---|
| Format, workspace clippy, and strict docs for `borzoi` and `borzoi-msbuild` | Pass, on this commit |
| `borzoi`'s unit tests (1292) and the server tests (11) | Pass, on this commit |
| The new tests, with those on properties, paths and conditions (228 unit, 70 integration) | Pass, on this commit |
| The table of hostile inputs | Pass, on this commit |
| All of `borzoi-msbuild`'s tests (1692 unit, 472 integration), and its featureless clippy and docs | Pass, just before the last rebase, which changed nothing in that crate |
| All of `borzoi`'s integration tests (824) | Passed on the last version, before Codex's findings |

**Left to CI:** the other crates' suites, the sweeps (`corpus-sweeps.sh msbuild lsp`) and the whole-project gate. I don't know of a manifest that moves, but I haven't run them.

**Not checked:** macOS and Windows, and any SDK but 10.0.401.

## Follow-ups

- **#993** is now the main thing between us and trusting these paths as text.
- **`FsLex Update` and wildcards:** real projects may use them to set `OtherFlags`. Only the "please build" message is lost, but then an old lexer is read as if it were current.
- **An item whose name is lowered** (`$(Configuration.ToLowerInvariant()).fs`) is still declined. In the few that I tried, MSBuild gave the same name from both starts, so this could probably be answered.
- **A referenced library with a newer grammar,** above.

#1886 is still parked, and I haven't touched #1851.
