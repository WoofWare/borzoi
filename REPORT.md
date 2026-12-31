# `hint-path`: `<Reference>` items, reworked

**Commit:** `285ff2707` on `claude/reference-items-with-hint-paths`, on top of `066dfe007`. It replaces the version that Codex reviewed.

## The bug

We ignored every `<Reference>`, and were certain that the references were complete. In a real project with a hinted `Shadow.dll` that hides some of FSharp.Core's names, we named the wrong thing for `Console`, `List.map`, `id` and `Seq.length`. A plain `net472` project was wrong too: we said that it was complete with one DLL. It's marked incomplete now.

## What it claims

It answers for one plain shape, and marks the references incomplete for anything else. The shape, as you set it out:

- an item with a plain name and a `HintPath` to a DLL of that assembly, and no other metadata but `Private`, `Visible`, `Pack` and `SpecificVersion=false`;
- or a plain name alone, of an assembly that's there anyway;
- in a project where nothing outside the SDK defines a property that the SDK reads to find references, sets defaults for an item type that it makes them from, or changes such a type in a target.

If we don't mark them incomplete, our DLLs are the compiler's, and in its order if one of them is hinted.

**Each question is who defined something, and not what its value came to.** `ParsedProject::foreign_definitions` answers that, as you thought. I added the item types that a target changes to it, and held that to MSBuild's own parse in `definitions_diff`.

**The two lists come from the SDK.** 18 item types and 36 properties. A test reads both from the installed SDKs' own targets, and fails if a name is missing. The properties are every one in the SDK's call of `ResolveAssemblyReference`, and not only `AssemblySearchPaths`.

## Codex's six findings

| Finding | Now |
|---|---|
| 1. The order | A build sorts by file name, ignoring case. We follow that if a project has a hinted DLL. #2480 does it for the rest |
| 2. The framework's own DLL by its path, with a hint | No answer |
| 3. A target that removes or updates the item | No answer |
| 4. `%3B` in the search paths | No answer if anything outside the SDK defines them |
| 5. Defaults for `ResolvedCompileFileDefinitions` | No answer, for each of the 18 types |
| 6. Windows components | No answer |

All six are test cases, built by the real SDK.

Three things differ from what you asked:

- **`TargetPlatformIdentifier` needn't be empty.** A build sets it to `Windows` for every .NET Standard project. So I ask who defined it, like the rest, and don't answer for a framework that names a platform (`net8.0-windows`).
- **`NETStandard.Library`'s own items are allowed.** They name its DLLs by path, and every .NET Standard project has them. They count only without a hint.
- **`GenerateBindingRedirectsOutputType` is allowed.** It only has a build suggest redirects, and xUnit's packages set it.

## What it doesn't claim

- `-r:` in `OtherFlags`.
- A task output that writes a property whose name is worked out during the build. We take it that it isn't one of the 36. `Nerdbank.GitVersioning` does this in every project that uses it, for its own names. The compiler's settings are trusted the same way.
- A project that isn't restored (#1029).

## What you asked for

- **Of the 36 ordinary projects, 32 still get an answer.** The four that don't are the ones whose name is a path. I added four more, and they're all answered: one with projects before and after it by name, and one with the redirects property, for each framework.
- **`WoofWare.Expect.Test` still does,** with all 212 DLLs that its build has.
- **Nobody else loses anything.** Of 146 packages with build files that I had, none trips the rule. No restored project in the corpora, Myriad or the F# compiler's repository changed from complete to incomplete.

## How it's known

| Test | Projects | Answered | Wrong |
|---|---|---|---|
| Ordinary shapes; each must be answered | 36 | 36 | 0 |
| The grid: every pair of values | 168 | 11 | 0 |
| Every two steps from a plain item (ignored; I ran it) | 557 | 41 | 0 |
| Odd projects, Codex's six among them | about 35 | not counted | 0 |

`a_name_that_a_hinted_dll_hides_is_the_dlls` also builds programs that compile only if the compiler binds the `id` that we do, with a hinted DLL before and after a project's.

I undid each part of the rework by itself, 23 of them. Six survived at first. For five the test was too weak, and I strengthened it. The sixth was a check that did nothing, and it's gone.

I didn't ask for a second fresh reviewer. The first one's nine findings are all cases in these tests.

## Checks

All passed:

- `cargo fmt --check`; clippy on the workspace, and featureless for `borzoi-msbuild`; strict rustdoc, both ways;
- full tests of `borzoi-msbuild`, `borzoi`, `borzoi-corpus-diff` and `borzoi-oracle-harness`;
- the `msbuild` and `lsp` sweeps, and the whole-project gate. No manifest moved.

These ran on `7ffdad020`. Two commits landed after that (#2479, #2484). I rebased over them, and reran the format check, clippy, the reference tests and the harness's tests, but not the rest.

**Not checked:** macOS and Windows, and a real `net472` build.

## Follow-ups

- Filed already: #2480, #2481 and #2482. #2480 is next, on top of this.
- **New:** auto-opened modules that we lose, on `claude/cloud-report/2480-auto-opens`. Its smallest case is two libraries that share a namespace, so it's worth reading soon.
