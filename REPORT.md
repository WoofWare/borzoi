# #2504: a library that builds somewhere else than we look

- **Branch:** `claude/outputs-in-another-folder`, one commit, `1ea2d08a6`, on `origin/main` `500201656`.
- **Status:** pushed, ready for Codex's fifth round. Both findings of the fourth are fixed, and the change to every hover is out again.

## Codex's third and fourth rounds

- **Back to main:** `literal_hover_body`, `quotes_are_fenced` and what `code_span` writes between its fences. There's no code block. A tab in a literal is shown as a tab.
- **The note about the DLL** is in a file of its own, `handlers/left_out_note.rs`. `path_text` writes every control character as an escape, and U+2028 and U+2029, and only then does a path go to `code_span`.
- **The sweep** is over the whole note, with a census of names (`left_out_note_paths`) without `NonUtf8`. It reads the note with `pulldown-cmark`, a real Markdown parser that the tests already use: one emphasised line, with exactly the two escaped paths and the property as code. It's a file of its own because `definition_availability.rs` has a pending row for another generator, which a census there would have marked as done.
- **The fence of three from round 2 is still needed.** With main's `code_span`, a path with one backtick gets a fence of two, and the hover's assertion trips on that. A reader sees no difference.

## An issue to file: hover over a string of several lines

> **Hover over a string of several lines panics in a debug build, or shows broken Markdown**
>
> The hover over a literal shows its source text through `code_span` (`literal_hover_body` in `handlers/hover.rs`), also if that has several lines.
>
> - **Two backticks in a row on a line of its own** set off the assertion in `make_hover`, so a debug server panics:
>
>   ```fsharp
>   let s = """one
>   ``two``
>   """
>   ```
>
>   `quotes_are_fenced` looks at each line, and the fence is only on the first and the last.
> - **A blank line in the string** ends the paragraph, and the code span with it. So in a release build too, the rest is read as Markdown: after a blank line, `# two` becomes a heading.
>
> A fenced code block for text of several lines would fix both, if `quotes_are_fenced` skips the lines of such a block. Control characters must not be escaped there: `@"a<tab>b"` isn't `@"a\tb"`.

I ran both: the first panics, and the second returns the text with the blank line inside one pair of backticks. What a client makes of that is CommonMark's rule; I didn't look at it in an editor.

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
- **Undo checks:** three on the rule, four on the message in the first round, four in the second, and four on the note as it is now, each caught.

## Known, and not fixed here

- Each of the five other settings moves a build and gives a wrong answer, as on `main`. The version before this one had a real build for each.
- So do three ways to hide a `RuntimeIdentifier` behind a condition that our `Debug` or `AnyCPU` decides, which I built too.
- **The DLL's name has the same weakness,** if `TargetName` depends on such a condition.

## Checks

**On this commit, built from its own source:** `cargo fmt --check`, workspace clippy, featureless clippy and strict docs of `borzoi`, the hostile library's tests, which check `boundaries.tsv`, all 1,296 unit tests of `borzoi` and all 855 of its integration tests. All passed.

**Left to CI:** the sweeps and `project-corpus-gate.sh`, which needs the corpus. Other SDKs than 10.0.401 had no real builds.

**No fresh subagent saw this version,** to save quota.
