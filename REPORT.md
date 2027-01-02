# #1852, restarted: the SDK settles ties (second round)

**Commit:** `ef9fd6fc6` on `claude/the-sdk-settles-ties-1852`, on `42082c836`. It replaces `949d695f9`. It restarts `claude/parked-first-reference-wins-1852`, after four rounds, with the claim of the design review:

> Two referenced DLLs, each from a restored package or from the targeting pack that the restore settled on, have the same file name, assembly name, key and assembly version. We use the one with the higher file version, or the pack's if those tie too. We do so only if we evaluated every build file after the restore, and the project's own files run no build code. Everything else is as on `main`, except that exact copies with the same documentation count as one.

With your answer on top: if just some of the copies have an XML file beside them, we use one that has.

## Codex's four findings in the first round

All four are a project that sets one of the SDK's inputs without a target. **The tie rule now doesn't apply if a file outside the SDK and the package folders sets a property, item or item definition with `PackageConflict`, `TargetingPack` or `ReferencePath` in its name, or has an item definition for `Reference`.** It ignores case. `steers_the_sdk` in `reference_choice.rs` has the three words.

- **Four rows with real builds,** one for each word and one for the item definition: `own-override`, `own-pack-root`, `own-reference-path` and `own-aliases`. In each, the compiler reads the very DLL that the tie rule would have dropped.
- **The count again, over the 27: all 27 are left,** each with the same DLLs as before.

**One thing I didn't do: I left `crates/lsp/AGENTS.md` alone.** `crates/lsp/CLAUDE.md` loads it, so it instructs every session and reviewer here, and this text would rule findings out in the owner's name. I only have that ruling second hand, so the owner should add it, or tell me to. The boundary itself is written down in the documentation of `OutsideBuild`. A draft for `AGENTS.md`:

> Where two references tie on assembly version, `reference_choice` uses the DLL that the SDK's conflict step keeps. It relies on having seen every build file (`ParsedProject::hidden_content`, no properties from the caller, and a restore that ran before), and on the project's own files running no build code and setting none of the names in `steers_the_sdk` (`ParsedProject::foreign_definitions`). A project that steers the SDK's conflict step or the compiler's reference list in another way isn't claimed, and neither is a package that does. A review finding of that kind is known and out of scope.

## The count that you wanted first

**With condition 3, 24 of the 25 projects are left.** The one that goes is SQLProvider 1.1.80 on netstandard2.0, where the framework is a package. The XML rule brings back the three on `WoofWare.Myriad.Plugins` 2.3.2.

| Of the 184 projects with a clash | `main` | Now |
|---|---|---|
| Get other DLLs than on `main` | | 27 |
| Of those, with a build, and every changed DLL is what `fsc` gets | | 26 (113 DLLs) |
| Whole list as `fsc`'s, of 182 that have a build | 156 | 176 |
| Still have two DLLs of one name | 28 | 1 |

- **No list that was right is wrong now,** and no project's references changed between complete and incomplete.
- The project without a build is Grpc.AspNetCore 2.85.0, which refuses F# projects.
- **What this can't show:** these are one-package projects, so none has a target of its own. A real project that has one gets nothing from the tie rule. I didn't count how many do.
- I didn't repeat the count over all 673, as you asked. The others have no clash, so this code doesn't change them.

## The conditions

| Condition | Where | What fails without it |
|---|---|---|
| The assets file was there, so the restore's own build files were evaluated | `restored_before` in `semantic.rs` | a real restore of ours, with two packages that tie |
| No hidden content, and no properties from the caller | `outside_build` in `workspace.rs` | `hidden-import`, and a given property |
| No target, task or choice of targets outside the SDK and the package folders | `OutsideBuild::leaves_the_sdks_rule` | `own-target`, which is the reviewer's case: it runs the SDK's step early. `package-target` checks that a package's is fine |
| No `Reference` item outside the SDK, but for `NETStandard.Library`'s | the same | `package-reference` |
| None of the names that steer the SDK, outside the SDK and the package folders | the same, and `steers_the_sdk` | the four rows above |
| The pack is the one that the assets file names, or the only one | `is_the_builds` in `framework.rs`, as before | a unit test |

Each row's two packages tie on assembly version, and the real build picks the DLL that our rule wouldn't wherever that can happen. In `own-target`, `hidden-import` and `alias` it does.

**One thing that I found about hidden content:** if the project names its one framework itself, our evaluation already can't trust that name, and the project gets no references at all. So the condition only matters for a project with `TargetFrameworks`, and that's what the row has.

**Gone:** the lists of names and their test, the claim for differing assembly versions, clashes of three or more, the older frameworks that are packages, and the rows for a project's own rules.

**A simplification of mine:** a DLL with an alias is now just one that the tie rule doesn't know. F# has no extern aliases, so a copy of a file still counts as a copy.

## For the pull request's description

This restarts `claude/parked-first-reference-wins-1852`, which had four rounds of review. The branch now has had one.

It doesn't claim these:

- A package whose build files change how the SDK settles clashes, edit its references, or run its step early. The reviewer found none among about 1,240 packages.
- A project that steers the SDK's conflict step or the compiler's list of references without a target, in a way that the three words don't cover, such as a `…DependsOn` property set after `Sdk.targets`.
- Properties from the command line, a response file or the environment.
- An assets file that is older than the project.
- Every other clash, which stays as on `main` **and can be wrong (#1530)**: a project's output is one of the DLLs, their keys or file names differ, there are three or more, an older framework is a package, or the framework replaces the package whatever its version. In a tie `main` keeps both DLLs, so we can still offer a type that the compiler never sees.

## How I know

- **`reference_choice_msbuild_diff`:** 61 real builds. Outside the clashes that aren't settled, we hold exactly what the compiler reads and what the build gives it. In those that aren't, we hold exactly the highest versions, as on `main`. It pins which are settled, and which wrong.
- **A random test** holds every tie that we break to the SDK task's own comparison, whatever we don't know of the build. 400,000 cases pass; the suite runs 3,000.
- **`alias_resolve_through_diff`:** 122 lines moved, all where two of the DLLs are copies of one file. 200 answers went from none to agreeing with F#, and 4 to something that the test doesn't grade. None got worse. They're the same lines as in the last round.
- **Undo checks:** I undid 26 parts, 6 of them new, one at a time, and a test fails for each. One wasn't noticed at first, a DLL of a pack that we aren't sure of, so its test is stricter now.
- **A mistake of mine on the way:** the first commit that I pushed here, `88766aa90`, took one DLL for two if the assets file names it twice, as a package's and as the framework's. Two existing tests caught that. It's fixed, with its own test, and the checks below are on the newest commit.

## Checks

| Check | Result |
|---|---|
| Format, workspace clippy, featureless clippy for `borzoi-assembly`, strict docs for both crates | Pass |
| The comparisons with real builds, `fsc`, FCS and Roslyn (`reference_choice`, `same_name`, `alias`, `reference_set`, `xml_doc_inheritdoc_diff`) | 81 pass |
| The unit tests of the code that changed | 504 pass |
| The table of hostile inputs | 89 pass |
| The count over the 184 projects | As above, on `949d695f9`; on this code I repeated only the 27 |

**Left to CI:** the rest of `borzoi`'s integration tests, the other crates' suites, the sweeps and the whole-project gate. In the last round none of the gate's six projects got other DLLs, so I don't expect its manifest to move.

**Not checked:** macOS and Windows; several package folders in a real build (a unit test has two). Nobody but me has looked at this version.

## Worth issues of their own

- **A framework that comes with a package is invisible.** With only Giraffe or Serilog.AspNetCore 6.0.1, a net8.0 project gets all of ASP.NET Core. We lack its 138 DLLs, and say that the references are complete. The assets file says so, in `frameworkReferences` on the package's entry, and `enumerate_target` in `project_assets/enumerate.rs` doesn't read that.
- **The wrong clashes that stay.** `reference_choice_msbuild_diff` pins each as "not settled, and WRONG (#1530)".

## #1028

Unchanged.
