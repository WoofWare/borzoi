# #1852 and #1530: two referenced DLLs with one simple name

**Commit:** `1185aa494`, on `claude/first-reference-wins-1852`, one commit on `7ffdad020`.

We now read the DLL that F# reads. If a project references two libraries that both build `Shared.dll`, at 1.0 and 2.0, F# reads the one whose path sorts first. We used to keep the 2.0 one.

## To your question about #2480: it's the first of the two

**This fix chooses the DLL, and works out the order to do it. Please don't merge it before #2480 lands.** It was already built and tested when your message came. I've done nothing more on the order since.

- It doesn't change the order of our list, so #2480's bug is still there. It only leaves out the DLLs that the compiler doesn't read, and that choice doesn't depend on our list's order (a test tries every order).
- My findings agree with #2480's. What I'd add for that session: DLLs with one file name are sorted by path, as the project files spell it, with links not followed; the framework's DLLs are known by folder or by a fixed list of names; and MSBuild drops some DLLs before it sorts (see below).
- After #2480, `sorted_as_msbuild_does` and `load_ranks` in `reference_choice.rs` probably repeat its work, and one of the two should go. The rules for what MSBuild drops are still needed.
- If you want something to merge now, the two tests would do, with today's wrong answers pinned. I haven't split them out: say so if you want that.

## Which note was right

Both, about different programs.

**`fsc` takes the first DLL of a name that it loads.** Versions, tokens and reference-assembly marks make no difference. But "first" isn't quite list order. It loads these ahead of everything else: DLLs in a folder whose path contains `Microsoft.NETCore.App.Ref`, DLLs in the core library's own folder, and DLLs whose file name is on a fixed list of 170. (`TcImports.BuildFrameworkTcImports`, `TcConfig.IsSystemAssembly`. The names on the list are present in each installed `fsc`, 8.0.1xx to 11.0.100.)

**MSBuild settles most clashes before `fsc` starts:**

1. Of package and framework DLLs with one *file name*, the SDK keeps the highest assembly version, then the highest file version, then the framework's. A framework's `PackageOverrides.txt` comes before all of that. This is where "the highest version" came from.
2. Of DLLs with one full identity, `ResolveAssemblyReference` keeps the last. Packages come after projects, in the order of their ids.
3. It sorts the rest by file name and then by path, ignoring case.

## Which cases can reach the server

| Case | Reaches `fsc` as a clash? |
|---|---|
| Two packages, or a package and the framework (the old `System.Runtime` 4.x one included) | No, unless their tokens or file names differ, or they tie |
| Two projects at different versions | Yes. The order in the project file makes no difference |
| Two projects with equal identities | No. MSBuild keeps one |
| A project beside a package or a framework DLL | Yes, unless their identities are equal |
| A reference assembly beside its implementation | Only as one of the above: the mark itself decides nothing |

## What it claims

- `crates/lsp/src/reference_choice.rs` predicts both programs. Where it decides, the env holds exactly the DLLs that the build's compiler reads.
- Where it can't tell, it uses none of the DLLs in the clash, and the project's references count as incomplete.

It declines for:

- two projects with equal identities (we don't know the order that MSBuild meets them in);
- a direct project whose package id an indirect one also has, if the project file lists the direct one first;
- a clash with a C# project, a file version that isn't plain numbers, and an order that turns on a letter outside ASCII;
- a package of version 4.4.0 or less that beats a `netstandard2.0` DLL (the SDK's list of replaced packages isn't read);
- an order that depends on whether the workspace was opened through a link.

## How I know

- **Real builds, `reference_choice_msbuild_diff` (new).** Each DLL declares a type that no other does, and the build's errors say which ones `fsc` read. 29 named projects, the old `System.Runtime`, and 12 random ones, all right. `deep_`: 150 more random projects, none wrong. We declined 39 of them, but they are built to clash, so that says nothing about real projects.
- **F# alone, `same_name_unification_diff` (#1530).** 20 lists of references, each given to FCS, to `fsc` and to us. `KNOWN_WRONG` is gone, and we answer every name that FCS resolves.
- **`alias_resolve_through_diff`:** 275 cells moved, all where two DLLs share a name. 269 went from no answer to F#'s answer. In the other 6 F# reports nothing to compare with, and we now answer as we do with one DLL. I moved the `rootless-higher` DLL to the front of its list, so that the #514 pins still test #514.
- **Undoing it:** each of 11 parts was undone alone, and a test failed each time.

## What the subagent found

About 420 real builds. It found nothing that we now get wrong and `main` got right. It found five projects where `main` was right and we declined, from two causes, both now fixed and tested:

- two projects with the default package id, one of them indirect;
- projects reached through a link.

## Checks

I rebased over #2477 and #2474 at the end. After that I ran only the format check, clippy for `borzoi` and 35 quick tests, all of which pass. Everything below ran before the rebase, on `39acbb98b`.

The final code also differs from what the server's full suite ran on in a few lines, none of which change behaviour: a loop rewritten for the lint, a doc link, a borrow in a test, and the test model described below.

| Check | Result |
|---|---|
| `cargo fmt --check`, workspace clippy, featureless clippy and docs for `borzoi-assembly`, strict docs for the crates I touched | Pass |
| `borzoi`: library tests | 1264 of 1265 passed. The other, `an_env_served_later_is_the_one_a_fresh_server_gives`, had a model that counted a file listed twice as two DLLs. I corrected it, and its whole module then passed. I didn't repeat the full library run |
| `borzoi`: integration tests | 824 passed |
| `borzoi-assembly`, `borzoi-corpus-diff`, `borzoi-oracle-harness` | Pass |
| `project-corpus-gate.sh`, every step | Pass, and its manifest didn't move: no answer lost or changed in those projects |
| `corpus-sweeps.sh lsp` | Pass |

Changed expectations, besides the alias grid: one `<inheritdoc>` test and one generator had expected no answer beside two DLLs of one name. We now hold only the first, so they expect the answer, and it matches Roslyn's.


## Not covered, and worth an issue

All of these were the same before this change.

1. **`PackageConflictOverrides` in the project file is ignored,** so we can hold the wrong DLL and say that the references are complete. Contrived.
2. **`<Reference Include="X"><HintPath>…` isn't read, and we still say that the references are complete.** This one isn't contrived, and it doesn't need a clash.
3. If the DLL that would win isn't built, is out of date, or is a C# project's, we hold the loser. The env already says that it's incomplete then, so names in assemblies should decline anyway. I didn't test that.
4. The build leaves out an indirect project whose package id is taken. We leave it out only if its DLL's name clashes.
5. The subagent saw DLLs missing from envs that said they were complete, with Giraffe 6.0.0 (its `Microsoft.AspNetCore.App`) and System.Reactive 4.4.1. I haven't checked either.

An indirect project that's missing from the assets file is taken as left out of the build. If somebody adds one and hasn't restored yet, that can be wrong until they do.

## Not checked

- macOS and Windows: every build ran on Linux, with SDK 10.0.401. One rule might differ there: the SDK tells `shared.dll` from `Shared.dll` in step 1.
- `Microsoft.WindowsDesktop.App`, and the C# sidecar switched on.

## #1886

I'd started it when your message came. The comparator is written on `claude/overloads-by-signature-1886`, marked as work in progress. It doesn't compile everywhere yet, and I ran no corpus.
