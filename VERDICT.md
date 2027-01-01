**Verdict: narrow it.** Nothing was built or run. Line counts are estimates. My temporary refs are deleted.

**One cause, in two forms**
- The branch claims that nothing outside the SDK affects the compiler's references. That set is open, and the code covers it by listing names (29 items, 38 properties, 31 targets), so each round finds another.
- The exceptions are recognised by path and name, not by which file wrote the item.

**Narrower claim**
"If the evaluated project has a `Reference` item, we call its references incomplete, unless every such item was written by the restored `NETStandard.Library`'s own build file and names a DLL already on our list. We claim nothing about any other input."

**Goes (about 1,300 of 1,782 added lines)**
- All three registers and the SDK audit.
- The `HARMLESS` list: nothing flags those two packages any more.
- The `Content`/`None` candidate reader and the build-time/altered-item tables, with their oracle changes.
- The NUnit exception.

**Stays (about 200 production lines, 200–250 test lines)**
- The `ReferenceItems` plumbing and the "incomplete" edge.
- A new field on `EvaluatedItem` for the file holding the `Include`. Main has no such field, but it replays each item group knowing its file.
- The set comparison with the package's DLLs, which catches an evaluated `Remove`. For .NET Standard 2.1, compare file names.
- An undecidable list stays incomplete. Main already makes it undecidable on `Update` and globs.
- Also decline if a non-SDK file gives `Reference` an `ItemDefinitionGroup` default. Main records these.

**What each exception buys**
- **.NET Standard: essential.** Four of the six projects in `project_corpus.txt` list 113 framework DLLs, which I take to be netstandard2.0.
- **NUnit: one of the author's 50 restored projects,** `WoofWare.Expect.Test`. `WoofWare.TestingFramework.Test` also turns the runner on. Both would become incomplete. Main calls `WoofWare.Expect.Test` complete although the adapter is missing. I haven't measured how many answers that loses; measure it before landing. NUnit projects without the runner are unaffected.

NUnit is the one real cost, so the user may want a say. If it's wanted, make it a separate PR after the provenance field, with `Content`/`None` rivals written down as unclaimed.

**Also lost against the branch:** doubts about non-`Reference` inputs. For example, Avalonia with private APIs goes back to main's certain, wrong answer.

**Write down as not claimed (all as on main)**
- Anything a target does, including adding or removing a `Reference`.
- Every other item type, including `Content`/`None` candidates, `ReferencePath` and `TransitiveFrameworkReference`.
- Properties and SDK switches, `-r:` in `OtherFlags`, and unrestored projects.
- That the listed DLLs are themselves right: the exception only says these items add nothing new.

File issues for target-added references and for ASP.NET Core arriving through a package. The report calls the latter the most important older bug.

**Test**
- Ask MSBuild for the evaluated `Reference` items, with `DefiningProjectFullPath` and `HintPath`, without running targets.
- Generate a grid: writer (project, `Directory.Build.props`/`.targets`, package) × operation (`Include`, `Exclude`, `Update`, `Remove`, `@(X)` copy, `Choose`, false condition, definition default) × net10.0/netstandard2.0/netstandard2.1.
- Our silence must imply that MSBuild's list is empty or exactly the package's. Pin the cases that must stay silent, so that declining everything fails.
- Add a few real builds compared with fsc's arguments: the `Shadow` case, netstandard2.0, and 2.1 with the 2.0.3 package.

A valid finding must then show an evaluated `Reference` item that we wrongly accepted. That is closed enough for a review to finish.

**Round 3**
1. NUnit candidates: no, the exception is gone.
2. Partial .NET Standard set: no, the project wrote the item.
3. NUnit provenance: no.
4. Target-added `ProjectReference`: **yes, as on main**; not claimed.

**Round 4**
1. Project item pointing into the package: no, wrong writer.
2. `TransitiveFrameworkReference`: **yes, as on main**; not claimed.
3. SDK switches: **yes, as on main**; not claimed. With `AssemblySearchPath_UseRawFileName=false`, the accepted package items themselves don't resolve, so name this case explicitly.
4. Semicolon expansion: no, that reader is deleted.
5. Capitalised `.Targets`: no, the audit is deleted.
6. `boundaries.tsv`: still owed, one row for the new grid.
