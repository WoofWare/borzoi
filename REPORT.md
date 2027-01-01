# #1852 and #1530: two referenced DLLs with one simple name (second round)

**Two commits, one on top of the other, on `6688e4816`:**

1. `0680ba610` on `claude/first-reference-wins-1852`, the smaller claim that you asked for. It replaces `1185aa494`.
2. `15d0f91b9` on `claude/framework-wins-a-tie-1852`, which also settles ties.

**Rebased on 1 January** (they were `8bfcca146` and `20cd888b9`). The conflict was one place in `semantic.rs`: `main` now counts a DLL as unread if its AutoOpen attributes can't be read (#2516), so the flag beside our line is gone. Nothing in the product changed otherwise, and the second commit didn't change at all. The first also gained a row in the table of hostile inputs, for the random tests in `reference_choice/tests.rs`: it was missing, and CI would have failed on it.

## Please merge both or neither

**With the first alone, ordinary projects lose every library name.** Where a clash isn't settled, the references count as incomplete, and then no library name is answered, `List.map` included. Ties are common:

- `System.Text.Json` has assembly version 8.0.0.0 in every release of .NET 8, and so does the framework's copy. So a net8.0 project that references Giraffe loses everything.
- `WoofWare.Myriad.Plugins` comes with copies of five other packages' DLLs, and an older build of a sixth. So does every project that uses it, on net10.0 too.

`main` keeps both DLLs of a tie and carries on answering. **You ruled ties out, so I've kept them apart for you to decide.** The second commit does what the SDK's task does, and still predicts no order: the higher file version wins, then the framework's DLL. And of two copies of one file, it uses either, unless the framework may replace one of them.

## How common is an unsettled clash?

| Projects | Compared | With a clash | Unsettled, first commit | Unsettled, both |
|---|---|---|---|---|
| our own corpus | 6 | 2 | 0 | 0 |
| one package each: net10.0 with ASP.NET Core | 167 | 8 | 2 | 0 |
| net8.0 | 167 | 59 | 10 | 0 |
| net8.0 with ASP.NET Core | 167 | 65 | 12 | 0 |
| netstandard2.0 | 112 | 2 | 0 | 0 |

- **I couldn't reach the other authors' repositories:** this session may read none but ours. So I made projects for 84 popular packages from nuget.org, most of the study's among them: each at its newest version and at one from halfway through its history.
- **The 24 unsettled ones** reference Giraffe, Oxpecker, Saturn, Bolero, Fable.Remoting, FAKE, Marten, Npgsql.FSharp, Grpc.AspNetCore or WoofWare.Myriad.Plugins. All are ties.
- **Clashes with a project:** none in our corpus. The projects I made reference no projects, so I can't say whether that's common in real code.

**Are the settled ones right?** With both commits, I compared our whole reference list with the real build's for each of the 134 projects with a clash. 127 are the same. 5 differ, all from the older bug under "Worth an issue soon". 2 (Grpc.AspNetCore) have no real list, as the package refuses F# projects.

## What settles a clash (first commit)

Every DLL in it is a package's or the framework's; they agree in file name, assembly name and key; and one has a higher assembly version than each of the others. See `beats` in `crates/lsp/src/reference_choice.rs`.

- **The framework's list of packages it replaces** (`PackageOverrides.txt`) can make a lower version win. If it could cover a package, that package's DLL can't win against the framework's. Older frameworks have their lists in the SDK, which stop at version 4.4.0 of any package; a test holds that to each installed SDK.
- **Names** are compared without case, generously: `Straße`, `STRASSE` and `strasse` count as one. A test covers every character.
- **Every project takes part,** whatever the assets file says.
- **Nothing is settled if the project changes the SDK's rule:** its own `PackageConflictOverrides`, an alias on a reference, its own copy of the SDK's target, or its own list of the targets to run.

`sorted_as_msbuild_does`, `load_ranks`, `InBuild` and the list of 170 names are gone, and nothing depends on #2480.

**Codex's findings:** the code that the first four were about is gone. The stale restore and `Straße` have cases of their own in the tests. For the fifth, `same_name_unification_diff` now fails on any error but a name that isn't found, from `fsc` or FCS, and if `fsc` ends abnormally.

## How I know

- **`reference_choice_msbuild_diff`:** 46 real builds (48 with the second commit), none wrong. It pins which ones we answer. Where we call the references complete, it compares the whole list with the build's.
- **`same_name_unification_diff`:** we answer where one DLL has the name, and never where two different ones do.
- **`alias_resolve_through_diff`:** in the first commit, 366 lines moved, all in the four configurations with two DLLs of one name, and every answer there became no answer. The second brings back the two whose DLLs are copies.
- **The second commit's random test** runs a simulation of the SDK's task over every order of the DLLs, and checks that nothing but our choice, or a copy of it, reaches the compiler. It found a hole after I first pushed this commit: two packages with copies of one DLL, one of which the framework may replace. That's fixed, and 1.8 million cases pass.
- **Undoing it:** ten parts of the first commit, one at a time, and a test failed each time. The same for five parts of the second.

## What the subagent found

It had the first commit only. Nobody but me has tried to break the second.

**Fixed:** aliases; the SDK's target taken out of the build; several entries on one line of `PackageOverrides.txt`; `netcoreapp2.1`, where we had lost answers that `main` gives; and a comparison in the test that looked only at the DLLs it had marked.

**Worth an issue soon, and the same on `main`: a framework that comes with a package is invisible.** A net8.0 project with only `Serilog.AspNetCore` 6.0.1 gets all of ASP.NET Core from that package. We don't see it, hold 12 older DLLs that the build doesn't use, and say that the references are complete. 10 of my 167 plain net8.0 projects have such a package, Giraffe and Saturn among them. The assets file says so, in `frameworkReferences` on the package's entry; `enumerate_target` in `project_assets/enumerate.rs` reads only the project's own.

**Smaller, and also the same on `main`:**

- `net48`: we hold none of the framework's DLLs, keep package DLLs that the build drops, and say that it's complete.
- `<Reference>` with a `<HintPath>` isn't read, and we don't say so (in the first report too).
- A target of the project's that changes the references during the build isn't seen. That's outside what we claim for any item.

## Checks

| Check | First commit | Second |
|---|---|---|
| Format, workspace clippy, strict docs | Pass | Pass |
| All of `borzoi`'s tests | 1264 library and 824 integration tests pass, on `7ffdad020` | 1266 library and 824 integration tests pass, on `066dfe007` and before the fix for that hole |
| After the last changes and rebases: format, clippy for `borzoi`, the unit tests, `reference_choice_msbuild_diff` and `same_name_unification_diff` | Pass | Pass |
| Rebased, on `6688e4816`: format, workspace clippy, `borzoi`'s strict docs, and `borzoi`'s unit tests | Pass (1275 tests) | Pass (1277 tests) |
| The same: the comparisons with real builds, `fsc` and FCS (`reference_choice`, `same_name`, `alias`) | 8 pass | 8 pass |
| The table of hostile inputs, after the new row | Pass | Pass |
| A little earlier, on `ee4d0671a`: every integration test about references, assets and frameworks | 152 pass | 152 pass |
| `borzoi-assembly`: tests, featureless clippy and docs | not touched | Pass |

**Left to CI:** the other crates' suites, the sweeps and the whole-project gate. None of the gate's six projects has an unsettled clash, so I don't expect its manifest to move.

**Not checked:** macOS and Windows; several package folders; a framework that arrives through a project reference.

## #1028

Its report follows this one, on `claude/cloud-report/1028`.
