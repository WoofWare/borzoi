# #2504: a library that builds somewhere else than we look

- **Branch:** `claude/outputs-in-another-folder`, one commit, `473193e2c`, on `origin/main` `af351f7b6`.
- **Status:** pushed, ready for Codex's fourth round. The third round's finding is fixed in `code_span` itself.

## Codex's third round

**A line break in a path.** `code_span` now writes every control character as its escape, and also U+2028 and U+2029, which Unicode has as line breaks. So a span is always one line, whoever calls it.

**Does any hover pass several lines on purpose? Yes, one:** the hover over a literal or a tuple (`literal_hover_body`) shows its source text, which can be a string of several lines. It now gets a fenced block, with the type below it. `quotes_are_fenced` skips the lines of such a block, and checks what follows it. Before this, such a string with an F# quoted name in it set off the same assertion. Text on one line looks as it did.

**The property** holds for every text of `hostile`'s source and file name alphabets, and for random ones over backtick, line break, carriage return, space and `a`: one line, passes `quotes_are_fenced`, and what CommonMark shows is the escaped text. It also made me fix two small things: Markdown strips a space at both ends, so those are padded now, and no text at all is shown as a space. The sweep has its row in `boundaries.tsv` and its manifest.

## Codex's second round

1. **Backticks in a path.** Both paths go through `hover::code_span`. That alone wasn't enough: for a path with one backtick it makes a fence of two, and the debug assertion takes two in a row for an F# quote that nothing fences. So `code_span` now uses at least three if there's a backtick inside. This helps every other hover too.
2. **The reason was looked up after the answer was made.** Now the builds that were left out travel with `shortfall`, from the cached references to the fold and the file's answer. With `set_name_table_cap(0)`, hover and find-references say the same as without it. The old way fails that test. This also closes the gap that I'd reported in the first round.
3. **The log** has a line of its own for these builds: the project, the property and the DLL. It's written once, and again if another build is found there. A test reads it from a child process's standard error.
4. **"May build into another folder",** for both properties, whether or not we can work the value out. So there's one text.

**The message now has three sentences:**

> _The analyzer didn't read `/w/Lib/bin/Debug/net10.0/Lib.dll`. It may be an old build, because the `OutputPath` of `/w/Lib/Lib.fsproj` may send the build to another folder. Building again doesn't help._

## Codex's first round

1. **A runtime pack that isn't there on a Mac.** The real builds use the machine's own runtime identifier everywhere, by `host_runtime_identifier`. I couldn't run them on a Mac.
2. **"Not built", where there is a build.** That case has a reason of its own. Nobody is told that there's no build, or to build, unless there's none.

**"Part of", not "Fixes":** the issue is done when we don't read an old build of any project that sends its output elsewhere, and five settings that do so aren't covered. Whether it can be closed all the same is for you or the user to say.

## PR text

TITLE: Don't read a library's old build if it builds into another folder

Part of #2504.

If you give a library a `RuntimeIdentifier` or an `OutputPath` after you've built it once, its old DLL stays in `bin/Debug/net10.0`, and no later build replaces it. We went on reading that old DLL. So a project that uses the library was told that `Lib.value` is an `int`, long after it had become a string, and go-to-definition went to the wrong branch of an `#if`.

Now we don't read that DLL if the library says that it builds elsewhere. Hover and find-references name the library, the DLL, and the reason, and don't advise building, as that wouldn't help. We look for two signs:

- the library, or a file of its own that it imports, writes `OutputPath`, whatever the value or condition;
- its `RuntimeIdentifier` isn't empty.

We don't work out where the new build is, so such a library's names aren't explained at all. The issue says that this is enough for now.

Hover over a string or a tuple of several lines now shows it in a code block. Names and paths in a hover are always on one line, with control characters written as escapes.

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
- **Unit tests of the message:** for each sign, with a DLL and without one, how the reference is graded; the whole text, with backticks in the path; and the line in the log.
- **Undo checks:** three on the rule, four on the message in the first round, four in the second and nine in this one, each caught.

## Known, and not fixed here

- Each of the five other settings moves a build and gives a wrong answer, as on `main`. The version before this one had a real build for each.
- So do three ways to hide a `RuntimeIdentifier` behind a condition that our `Debug` or `AnyCPU` decides, which I built too.
- **The DLL's name has the same weakness,** if `TargetName` depends on such a condition.

## Checks

**On this commit, built from its own source:** `cargo fmt --check`, workspace clippy, featureless clippy and strict docs of `borzoi`, the hostile library's tests, which check `boundaries.tsv`, all 1,297 unit tests of `borzoi` and all 856 of its integration tests. All passed.

**Left to CI:** the sweeps and `project-corpus-gate.sh`, which needs the corpus. Other SDKs than 10.0.401 had no real builds.

**No fresh subagent saw this version,** to save quota.
