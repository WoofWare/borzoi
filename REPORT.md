# #2278, point 2, started again: an entry that asks for another build

- **Branch:** `claude/leave-out-other-builds-2278`, one commit, `868e54d03`, on `origin/main` `0b2463e29`.
- **Status:** pushed, ready for Codex's eleventh round. The one finding of the tenth was about a test, and is fixed.
- **This is a restart** of `claude/parked-reference-asks-for-a-build-2278`, which took three rounds.

## Codex's tenth round

**A census counted relative paths that the graph never got.** Right: made absolute, that spelling is the ordinary path. It's handed over as a relative one now.

**Each census now asserts that what reaches the code isn't the ordinary path,** unless it's counted as plain. It compares the text, because Rust takes two paths for equal if only a `.` or a doubled `/` differs. That found a second kind with the same fault, `rooted`: the test's projects sat right under the root, where a rooted path is the ordinary one. They're one folder deeper now. The assertion is in all four censuses, the one with real builds included.

Only tests changed.

## Codex's ninth round

**The property over whole graphs now writes each path in its own way.** Every edge and every project asked for draws a spelling, one in four of them from the hostile library. So they meet shared projects, cycles and `OutputOnly` edges. In 1,000 graphs:

- the graph must be the one without the edges that the law about `ProjectName` removes;
- and, without going by that law, no project that the entry asks for may have a node, however it's spelt.

All 17 kinds of spelling reach the graph, both as an edge and as a project asked for. They're in a census of their own, `graph_spellings`. Only tests changed.

## Codex's eighth round

**One project file with two names** (`Alt.fsproj` is a link to `Lib.fsproj`, App asks for `Alt`, and Mid references `Lib`). **Not claimed, and no code for it.** The code says so at `OtherBuilds`, and so do the commit message and the PR text.

**I checked the symbolic link with real builds,** and it's no better than the hard link:

| The project | The build has | We list |
|---|---|---|
| sets its own `AssemblyName` | the Release `Lib.dll` | the Debug `Lib.dll`: **wrong** |
| doesn't | the Release `Alt.dll` and the Debug `Lib.dll` | the Debug `Lib.dll`: right, and we say that the list is incomplete |

So both kinds are in the sentence. This changed only comments.

## Codex's seventh round

**Two questions about one path could get two answers:** if it's a C# project, asked of the path as written, and what its name is, asked of the normalised one. Now one value answers both, `ProjectName` in `project_graph.rs`: a plain name, with its kind read off that name, or "anybody's". Everything in `OtherBuilds` is made from it, and the path goes nowhere else. "Anybody's" counts as C# too.

**The law, as a test:** every spelling of a path in the hostile library gives the project's own name or "anybody's", for an F# and for a C# project. All 17 kinds of spelling are in its census, `project_spellings`, and none needs an exception. Codex's example is among the spellings that I added.

**I kept the C# rule in this change,** and didn't move it to #2279. The hole that it closes is real in a build, the fix is small, and without the rule somebody would have to find that hole again there.

## Codex's sixth round

**The test that compares two names with the file system didn't say which kinds of hostile names got there.** It has a census of its own now, `names_of_one_file`, pinned in a manifest. All 21 kinds of file name reach it, and none is excluded. A name that the file system refuses is reported through the harness with the reason: here one with a NUL, `.` and `..`, and one that's too long. If a whole kind goes missing, the test fails, and I checked that it does. Only tests changed.

## Codex's fifth round

Neither finding was a wrong answer.

1. **The full edge grid failed.** It puts every cell into one entry. A cell that asks for a C# project now takes the C# projects of all the other cells away. Those cells have an entry of their own now (`Asking`), in the same fixture. **The ignored sweep passes:** 1,208 cells, each held to a real build, none of them wrong. I should have run it myself before the last push, and had only listed the sweeps as left to CI.
2. **Needless work.** A small type, `OtherBuilds`, now holds the plain names in a set, and knows if one of the projects has an odd name or is a C# one. If nothing is asked for, which is nearly always, it returns at once.

The other ignored test about graphs, `restore_graph`, checks NuGet's restore graph, which this doesn't touch. It needs the project corpus, which comes from repositories that this session can't read.

## Codex's third and fourth rounds

**Both found spellings of one path that we took for two.** Now we go by the file's name alone, as you described it (`plain_file_name` in `paths.rs` and `OtherBuilds` in `project_graph.rs`). A name of ASCII letters, digits, `.`, `_` and `-` is compared in lower case, once the path is normalised. Any other name may be anybody's, and matches every name. There's no folding left. I added one thing: a name that ends in a dot isn't plain either, because Windows drops the dot.

**The law, as a test:** for every two names out of the hostile library, its twins and ordinary ones, if the file system here says that they're one file, they match. On Linux that alone says little, since two names are then hardly ever one file. So the same test also holds any two names to it that differ only in ASCII case, or of which one isn't plain.

## Looking from the other end

You asked which reference doesn't go through the key at all. I followed everything that can put a project's DLL in front of the user:

| | Result |
|---|---|
| **A C# project's own C# references** | **A real hole, now closed.** The sidecar finds those, and not the graph. With `Targets="Clean"` on App's reference to a C# Lib, and Lib behind a C# Mid, the build has no Lib and we listed it. Now, if the entry asks for a C# project, every C# project is left out. |
| An F# project behind a C# one | We don't follow it at all. |
| A reference that the build uses nothing of | The exemption is right: built for real, App gets Mid's ordinary Lib, and so do we. I had never checked this together with a Mid. |
| The assets file's project entries | We take only the framework from them, never a DLL. |
| An entry whose list we don't trust | It has no edges at all. |
| Metadata under a condition that our own `Debug` or `AnyCPU` decides | The same as on `main`. It's now on the "not claimed" list, where it was missing. |

## Cost

**None.** Of the 46 F# projects with references, two ask for another build. Neither reaches a second project of the same name, none asks for a C# project, and every project's file name there is plain, so none has a space.

## Codex's first two rounds

**Both found something in the order of the edges,** so there's no edge for this any more. The projects to leave out are a set beside the list of references (`NodeResult::Resolved::other_builds`), filled from every framework. `EdgeKind::OtherBuild`, its merge and the change in `contributions` are gone, and the list of references is `main`'s, untouched.

**Does anything need such an edge in the list? No.** The note that says why references are incomplete comes from the reference that asks, which `main` already marks as doubtful. The warning about cycles reads `main`'s list, and still sees a project that's asked for in another build. A test holds that.

**Before you use the text below:** its last sentence says that this took eleven rounds. That's right only if the eleventh finds nothing.

## PR text

TITLE: Leave out a project that the entry asks for in another build

Part of #2278.

In the F# compiler's repository, `FSharp.Compiler.Service.Tests` asks for the `netstandard2.0` build of the compiler, with `SetTargetFramework` on its reference. It also gets the compiler plainly, through `FSharp.Test.Utilities`. We dropped the first reference and followed the second. In a project of that shape, we describe the library's build for the newest .NET, and say nothing of the other, which is the one that the project is really compiled against. So a name that only one of them has is explained wrongly, or not found.

(In that repository itself, nobody sees this: it builds into `artifacts/bin`, where we don't look yet. We built a small project of the same shape to check.)

Now, if the project that you're working on asks for another build of a library, we leave that library out, however it's reached, and say that its references are incomplete. We go by the name of the library's project file, so any other project that may have the same name is left out too. And if it's a C# library, we leave out every C# project, because any of them may bring it in. Ten names on a reference count as asking, the same ten as before: `SetTargetFramework`, `SetConfiguration`, `Properties` and so on. In real builds, with the library also reached through another project, each of them gave the project another build of it, or none at all.

**What stays as it is on main.** We can still read the wrong build, and call it certain, if:

- a property, target or item steers how references are built, such as `NuGetTargetMoniker`;
- we couldn't read a reference, and it's a second one to the same library;
- two references to one library differ in `ExcludeAssets` or the other asset lists;
- a reference has other metadata that matters, such as `ResolveableAssembly`;
- one project file has two names, through a hard link or a symbolic link to the file itself. Two names are taken for two projects, and we don't claim anything for such a file;
- the metadata is under a condition that holds in an ordinary build and not in ours, because we evaluate with a `Configuration` and a `Platform`.

**What it costs.** `FSharp.Core.UnitTests` loses `FSharp.Core` needlessly, because it asks for the build that it would have got anyway. Of the 46 F# projects with references that I searched, it's the only one.

This restarts `claude/parked-reference-asks-for-a-build-2278` with a narrower claim, after an independent design review. That one took three review rounds, and this one took eleven.

## What was wrong

App can ask for another build of Lib than the ordinary one, such as `SetTargetFramework="TargetFramework=net8.0"` on its reference. We dropped that reference. But if App also got Lib through Mid, or by a second plain reference, we followed that one, and read a build of Lib that App isn't compiled against.

## What we do now

If one of the entry's references has any of the ten names that `main` already knows, we leave that project out however it's reached, and say that the list is incomplete.

- **Mid asking changes nothing.** MSBuild still builds Lib for App in the ordinary way.
- **A reference that the build uses nothing of** doesn't count, as on `main` (`ReferenceOutputAssembly="false"`).
- **Several target frameworks:** if we don't know which one is built, it's enough that one of them asks.

## What it doesn't claim

This is written beside the rule, on `other_builds` in `project_deferral.rs`. I didn't put it in `crates/msbuild/AGENTS.md`: that file is part of Claude's own instructions, which I don't change at another session's request.

- properties, targets and items that steer how references are built, such as `NuGetTargetMoniker`;
- a reference that we couldn't read, which may be a second one to the same project;
- two references to one project that differ in `ExcludeAssets` or the other asset lists;
- metadata outside the ten, such as `ResolveableAssembly`;
- one project file with two names, through a hard link or a symbolic link to the file itself;
- metadata under a condition that our own `Configuration` or `Platform` decides.

All but the last were wrong on `main` in real builds, and still are. The last I know from reading the code. The parked branch has the cases.

## How we know

- **In memory,** each of the ten names in 17 arrangements: alone, beside a plain reference before and after, in another spelling, through Mid, through Mid in another folder, all at once, in Mid only, unused, and for one framework of two.
- **Real builds (SDK 10.0.401).** App has the name on its reference to Lib, and gets Lib plainly through Mid. Lib's ordinary DLL is on disk. Every DLL that we list must be the build's. What App really gets:

| Name | The build's Lib |
|---|---|
| `SetConfiguration`, `AdditionalProperties` (Release) | `bin/Release/net10.0` |
| `SetPlatform` (x64) | `bin/x64/Debug/net10.0` |
| `SetTargetFramework` (net8.0) | `bin/Debug/net8.0` |
| `BuildReference`, `Targets`, `Properties`, `UndefineProperties`, `GlobalPropertiesToRemove`, `SkipGetTargetFrameworkProperties` | none |

  Without the rule, all ten rows fail: we listed Lib's ordinary DLL. The `SetTargetFramework` row has the shape of `FSharp.Compiler.Service.Tests`, which I didn't build itself.
- **Several frameworks:** 150 entries with one, two or three frameworks, where all, one or none of them ask, with the references in the project or in a file that it imports. The set of projects in the graph must be exactly right.
- **A property of the graph:** what the entry asks for is left out as if nothing referenced it, and what any other project asks for changes nothing.
- **Two paths to one Lib:** 16 more real builds. App asks for Lib's Release build by one path, and Mid finds Lib by another: through a linked folder, through each pair of twins in the hostile library as the folder's name, and as `Libẞ.fsproj` and `Libss.fsproj`. In all 16 the build has only the Release Lib. With whole paths compared, we listed the ordinary one in at least seven, on Linux.
- **Kinds of project:** five more real builds, with Lib and Mid in F# and C#, and with an unused reference.
- **Undo checks:** six on the rule in earlier rounds, and twelve on the final code, each caught.

## Which real projects lose a reference

I searched the text of the F# compiler's repository and Myriad: 46 F# projects with references. **Two are affected,** the same two that the reviewer found. By reading, not building:

| Project | Loses | Was it wrong on `main`? |
|---|---|---|
| `FSharp.Compiler.Service.Tests` | `FSharp.Compiler.Service` (asks for netstandard2.0), `FSharp.Core` (netstandard2.1) | **Yes, both.** Both also build for a newer .NET, which is what a plain reference picks. |
| `FSharp.Core.UnitTests` | `FSharp.Core` | **No.** It asks for the framework that it would have got anyway. This loss is needless. |

That repository sends its output to `artifacts/bin`, where we don't look. So we have no DLL for these today, and nobody there has seen a wrong answer from this.

`FSharp.Compiler.Service` itself has three more such references, all with `ReferenceOutputAssembly="false"`. They cost nothing.

## Checks

**On this commit:** `cargo fmt --check`, workspace clippy, featureless clippy and strict docs of `borzoi`, the hostile library's tests, which check `boundaries.tsv`, all 1,283 unit tests of `borzoi`, and 37 of its integration tests, which are its comparisons of references with real builds.

**On `c43ba3ca8`,** with the same product code but for comments, on an older `main`: the ignored `edge_grid_matches_msbuild` (1,208 cells).

**On `ca800841a`,** the restart's first version: all 832 integration tests of `borzoi`.

All passed. It merges cleanly with `main` and with `claude/outputs-in-another-folder`.

**Left to CI:** the other sweeps and `project-corpus-gate.sh`, which needs the corpus. Other SDKs than 10.0.401 had no real builds.

**No fresh subagent saw this.** The independent review asked for exactly this rule, and you asked us to save quota.
