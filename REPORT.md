# #1852: two referenced DLLs with one name (third round)

**Commit:** `af52e2420` on `claude/first-reference-wins-1852`, on `cf2f47fc1`. It replaces both commits of the last round, and is your claim:

> If two referenced DLLs share a name and the SDK's own rules settle which one the compiler gets, use that one alone. That's the higher assembly version, then the higher file version, then the framework's. Of two copies of one file, either will do. If those rules don't settle it, everything is as on main, and the references don't count as incomplete because of it.

## The count that you asked for

**28 projects get other DLLs than on `main`. In 27, each of the 118 DLLs that changed is now what the build passes to `fsc`.** The 28th is Grpc.AspNetCore 2.85.0, which refuses F# projects, so it has no build.

| Projects | With a clash | Other DLLs than `main` | Of those, all as `fsc` gets them | Whole list as `fsc`'s: `main` → now |
|---|---|---|---|---|
| our own corpus | 2 of 6 | 0 | | 6 → 6 |
| one package each: net10.0 with ASP.NET Core | 8 of 167 | 2 | 2 | 162 → 163 |
| net8.0 | 70 of 167 | 11 | 11 | 141 → 148 |
| net8.0 with ASP.NET Core | 74 of 167 | 14 | 13, and one has no build | 145 → 157 |
| netstandard2.0 | 30 of 165 | 1 | 1 | 121 → 122 |
| **all** | 184 of 672 | 28 | 27 | 575 → 596 |

- **Why 672 and not 619:** last time I left out 53 projects whose package doesn't support their framework. They're in the count of clashes here, but have no build.
- **How I compared:** I had MSBuild run each project's build up to `fsc` without running it, and took the `-r:` arguments. 608 projects have such a list. The other 64 don't restore, or refuse F#.
- **What changed:** in each of the 28, `main` held two or more DLLs of one name, and we now hold one. No project has two of a name left.
- **Nothing got worse:** no project whose list was right on `main` is wrong now, and no project's references changed between complete and incomplete.
- **The 28** reference Giraffe, Oxpecker, Saturn, Bolero, Fable.Remoting, FAKE, Marten, Npgsql.FSharp, SQLProvider, Orleans, Grpc.AspNetCore or WoofWare.Myriad.Plugins.
- **12 lists still differ from `fsc`'s**, and did on `main`. 9 get ASP.NET Core from a package, which we can't see (below). The other 3 are System.Reactive 4.2.0, where we lack one DLL.

## What settles a clash

- **Who takes part:** DLLs of packages and of the framework, with the same file name, assembly name and key. `settled` in `crates/lsp/src/reference_choice.rs` has the rule, taken from the SDK's task.
- **"The framework's" means a targeting pack's.** In older frameworks, which are packages themselves (`NETStandard.Library` 2.0), the SDK doesn't prefer the framework in a tie. So we leave that tie as on `main`.
- **A targeting pack's versions come from its own list** (`FrameworkList.xml`), as the SDK reads them there and not from the DLL.
- **What doesn't count as settled,** and so is as on `main`: a project's output is one of the DLLs; a file version can't be read where it would decide; the framework's list of packages that it replaces could decide otherwise; a loser that ties with such a package, as the SDK can then leave it in; or the project changes the SDK's rule (its own `PackageConflictOverrides`, an alias, its own copy of the SDK's target or its list of targets).
- **`sorted_as_msbuild_does` and `load_ranks`** are gone, and nothing depends on #2480.

## Wrong on `main`, and still wrong

`reference_choice_msbuild_diff` pins these as "not settled, and WRONG (#1530)". None of them gives a wrong DLL in the 608 projects that have a build. They could go into one issue:

- The framework replaces a package whose DLL has a higher version (`System.Memory` 4.9.9, in a made-up package): we use the package's, and the build uses the framework's.
- Two packages' DLLs tie in everything, or a package's ties with `NETStandard.Library`'s: we use both, and the compiler reads one.
- Keys or file names differ.
- A package's DLL beside a project's output of the same version: we use both.
- The project changes the SDK's rule.

**Worth its own issue, as last time: a framework that comes with a package is invisible.** With only Giraffe or Serilog.AspNetCore 6.0.1, a net8.0 project gets all of ASP.NET Core; we lack its 138 DLLs, and say that the references are complete. The assets file says so, in `frameworkReferences` on the package's entry, and `enumerate_target` in `project_assets/enumerate.rs` doesn't read that.

## How I know

- **`reference_choice_msbuild_diff`:** 50 real builds. Outside the clashes that aren't settled, we hold exactly what the compiler reads and what the build gives it. In those that aren't, we hold exactly the highest versions, as on `main`. It pins which are settled.
- **A random test** runs the SDK task's algorithm, written out from its decompiled code, over every order of the DLLs and everything that we don't know of the build. Nothing but our choice, or a copy of it, may reach the compiler. 400,000 cases pass.
- **`alias_resolve_through_diff`:** 122 lines moved, all where two of the DLLs are copies of one file. 200 answers went from none to agreeing with F#, and 4 to something that the test doesn't grade. None got worse.
- **The other tests that I'd changed for "incomplete" are back to `main`'s.** That includes `same_name_unification_diff`, so its check that no other `fsc` error slips by isn't in this commit. It's in `0680ba610`, if you want it on its own.
- **Undo checks:** 22 parts, one at a time, and a test failed each time. Two weren't noticed at first, and have cases of their own now.

## What a subagent found

It called the SDK's real task on 420,000 random sets of DLLs, built 15 projects with real packages, and made projects of its own. **No project with real packages got a wrong DLL,** but it found three made-up ones where we took a clash for settled and it wasn't. In the first two we'd have used only the wrong DLL, where `main` also keeps the right one. All are fixed, and we now do the right thing in each, or the same as `main`:

- **netstandard2.0:** a package's DLL ties with `NETStandard.Library`'s. We took the framework's, and the build takes the package's.
- **`Accessibility.dll`** in the WindowsDesktop pack says file version 4.0.0.0 of itself, and the pack's list says 10.0. It's the only such DLL in the 66 packs that it compared.
- **netcoreapp2.1:** two packages tie, the framework replaces one, and a third beats both. The SDK then leaves in the one that it didn't replace.

A fourth, a project that sets `PackageConflictPreferredPackages` itself, went away with the first. **Nobody but me has tried to break these fixes.**

## Checks

| Check | Result |
|---|---|
| Format, workspace clippy, `borzoi`'s strict docs | Pass, on this commit |
| `borzoi`'s unit tests | 1302 pass, on this commit |
| The comparisons with real builds, `fsc` and FCS (`reference_choice`, `same_name`, `alias`) | Pass, on this commit |
| The table of hostile inputs | Pass, on this commit |
| `reference_set`, `assembly_cache` and `xml_doc_inheritdoc` integration tests | Pass, just before the last rebase |
| `borzoi-assembly`: featureless clippy, strict docs, and the tests of the code that changed | Pass, just before the last rebase |

**Left to CI:** the rest of `borzoi`'s integration tests, the other crates' suites, the sweeps and the whole-project gate. None of the gate's six projects gets other DLLs, so I don't expect its manifest to move.

**Not checked:** macOS and Windows; several package folders.

## #1028

Codex's three findings are fixed. Its report follows this one.
