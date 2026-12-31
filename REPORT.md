# `hint-path`: a project with a `<Reference>` is one whose references we don't know

**Commit:** `7c536f450` on `claude/reference-items-with-hint-paths`, on top of `ee4d0671a`. It replaces what Codex saw in round 2.

## Why it's much narrower now

You set the rule: one more real way to a wrong list, and we stop at "a project with any `<Reference>` is incomplete" and accept only NUnit's. I'd fixed the four findings of round 2 as you asked, and a second fresh reviewer then found one more before Codex could:

- A `<ProjectReference … OutputItemType="Content" />` puts that project's DLL among the files that a build looks through *before* it reads a `HintPath`. If the names match, the compiler gets that DLL and we'd have named the hinted one.

It also found wrong names with a hinted C# DLL. The likeliest: if a library lets the project see its internals and has its own internal `HashCode` or `Index`, as many `netstandard2.0` ones do, F# binds to those. So I dropped the rule for plain items altogether. The commit went from about 3,000 lines to 1,200.

## What it claims

If we don't mark a project's references incomplete, the DLLs that we read are the ones that a build gives the compiler. We mark them incomplete if:

- **the project has a `<Reference>` item,** except for two packages' own: `NETStandard.Library`'s, whose DLLs we have already, and NUnit's runner, which adds its adapter's DLL;
- **something outside the SDK has a say in what a build makes the references from:** one of 36 properties, such as `AssemblySearchPaths`, or one of 18 item types, such as `ReferencePath`. That includes a `Remove` or `Update` of somebody else's `Reference`.

It asks only for the items' names and for which files write them (`ParsedProject::foreign_definitions`), so there's no metadata, no comparing of types and no extra reading of DLLs.

## Round 2's findings

| Finding | Now |
|---|---|
| 1. The order | A hinted DLL gets no answer. NUnit's adapter isn't F#, and everything in it is in its own namespace |
| 2. The closure of the 36 properties | Only matters with NUnit's runner on. It's a known gap, in `AGENTS.md`. The list of 111 is gone |
| 3. A `NETStandard.Library` DLL removed by its path | Incomplete |
| 4. References parsed twice | Nothing is parsed for this |

## What you asked me to report

- **104 projects that I can reach. One has a `<Reference>` with a hint that we answer for:** `WoofWare.Expect.Test`, through NUnit's runner. It has all 212 DLLs, as in its build. In the F# compiler's repository, three test and benchmark projects have a `HintPath` of their own, and get no answer.
- **Nobody loses an answer.** I could restore 50 of the projects. The same 19 are complete as on `main`.

## Known gaps

- `-r:` in `OtherFlags`.
- With NUnit's runner on: the properties that the 36 are computed from, such as `AssemblySearchPath_UseHintPathFromItem`.
- A task output that writes a property whose name is worked out during the build. `Nerdbank.GitVersioning` does this for its own names.
- A project that isn't restored (#1029).

## How it's known

`reference_items_msbuild_diff` takes 15 seconds.

- 14 small projects are built as far as the compiler's arguments: with no item, with each kind of item, and with NUnit's package with and without its runner. Where we're sure, the DLLs must be equal. Where we shouldn't be, there must be a doubt.
- The 36 properties and 18 item types are worked out from the installed SDKs' own targets, and each must be doubted, in every way that a project can write it.

NUnit's package in that test is a copy that has its real build file, since the real one isn't available offline. The real one is `WoofWare.Expect.Test`, checked by hand.

I undid each of 18 parts by itself, and a test fails for each. Two needed a better test first.

## Checks

`main` moved while these ran, so they're from four commits. Our own changes are the same, line for line, in all but the oldest, `a94077c7f`.

| Check | Commit | Result |
|---|---|---|
| fmt, clippy, featureless clippy, strict docs (`borzoi` and `borzoi-msbuild`, the latter also featureless) | `8b6fdf808` (one commit of `main` behind) | pass |
| All tests of `borzoi` | `8b6fdf808` | 1268 + 831 pass, 0 fail |
| `borzoi-msbuild` integration tests | `0d6fd627e` (three behind) | 467 pass |
| This change's own test | `7c536f450` | pass |
| Project gate, all steps | `7c536f450` | pass, no manifest moved |
| Sweeps `msbuild` and `lsp`; all tests of `borzoi-corpus-diff` and `borzoi-oracle-harness` | `a94077c7f` | pass |

Between `8b6fdf808` and `7c536f450`, `main` changed only `crates/sema`. After `a94077c7f` I changed one thing of my own: a task's output whose name is escaped, as in `AssemblySearch%50aths`, is now recognised. It has a test.

**Not checked:** macOS and Windows.
