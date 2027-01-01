**Verdict: restart from `origin/main` as one pull request, without the project graph.** Ask the owner about the two points at the end.

I read the code and ran a rough text count over local checkouts. I built nothing.

## 1. What the findings share

- **1, 2, 5–8:** the change models how a build or a compiler could reach a symbol, and the model misses a route.
- **9:** two code paths collect the gaps, and one drops unread folders.
- **3, 4, 10–12:** ordinary bugs. 3 and 4 sit in code that exists only for that model.

**Short proof possible:**
- file-bound symbols
- "nothing else is there"
- "the name is written nowhere else"

**Open-ended:**
- `Routes` and `packages_have_none_of`
- `ORDINARY_ITEMS` and `REFERENCING_PROPERTIES`
- `change_files`
- reading `<AssemblyAttribute>` and `CompiledName`
- "a script reaches nothing by itself"

## 2. The narrower claim

**Promise:** no other source file under the opened folders has a use. This is about files, not projects, so it needs no evaluation.

**One sweep** feeds every rule:
- Visit every folder except `.git` and `.direnv`, including `bin`, `obj` and `node_modules`. Follow links, and visit each real folder once.
- Collect F# files (`.fs`, `.fsi`, `.fsx`, `.fsscript`; fsc accepts no others), C#/Razor (add `.csx`), VB, and MSBuild files (`*proj`, `.props`, `.targets`).
- Include open buffers that aren't on disk.
- Anything unreadable, not UTF-8, containing NUL or not a regular file is a gap, whatever the symbol.

Give a list only under A, B or C.

**A. File-bound symbols**
- These are expression locals, type parameters, a class's own `let`s, parameters of `let` functions, and `private` `let`s directly in a module. F# limits such a `private` to its module, which can't span files. Test that against F#.
- The declaring file has no `#if`, or every written place in it is listed.
- Except for type parameters and locals inside a body, the C# rule below must pass too. Lambda parameters count as function parameters.

**B. Nothing else there**
- There is no other project file of any language, and no source file outside `bin`/`obj` that the search didn't read.
- No searched file has `#if`.
- This is the only route for members, constructors, fields, exceptions, enum cases, operators, active patterns, `NumericLiteral…` functions, and everything declared in a DLL.

**C. Name not written**
- Only for source-declared functions, values, types, modules and union cases with ordinary names.
- No F# file has the name as a word (also `Limit` for `LimitAttribute`, and `IsCircle`). Treat a non-ASCII neighbour as a word boundary.
- Unlisted places in the project's own files count too, because another project may compile them. Skip this if there's no other project file and the file has no `#if`.
- For types and modules, no MSBuild file contains `assemblyattribute`, ignoring case. Don't interpret it.
- The C# rule passes.

**C# rule**
- Any VB file is a gap.
- If there is C#, the name must be ASCII, and no F# file may contain `CompiledName`.
- Search for the name as a substring, in the raw text and in a copy with `\u`/`\U` escapes decoded and Unicode format characters removed. Refusing such files outright would cost every PawPrint list: 424 of its 1,712 C# files have an escape or non-ASCII text.

A to C do without (d).

## 3. The 12 findings

| Finding | Narrower version |
|---|---|
| 1 `OtherFlags` | Gone: `Extra.fs` is swept |
| 2 scripts and DLL members | Gone: only B applies |
| 3 VB offsets | Gone |
| 4, 5 assets files | Gone |
| 6 `AssemblyAttribute` case | Gone for that spelling. An item name built from a property or entity remains, until a build writes the file into `obj`. Document it |
| 7 lambda parameters | Remains unless A's lambda rule is built |
| 8 escaped `CompiledName` | Gone |
| 9 unread folders | Gone: one sweep |
| 10 non-UTF-8 paths | Remains: use a display string |
| 11 quadratic quoting | Remains: read lines only for the 50 uses shown |
| 12 truncated gaps | Remains: put the reason and every file and line in `data` |

## 4. Cost

The author's figures aren't split by rule, so I counted names with regexes. My checkouts are newer than theirs, so compare only across a row.

| Public symbols | All | Lists with graph | Without | Also no mention in own `//` comments |
|---|---|---|---|---|
| `Domain` | 1,248 | 86 | 86 | 78 |
| `WoofWare.PawPrint` | 4,062 | 1,278 | 1,252 | 960 |
| `PawPrint.Test` | 3,855 | 2,649 | 2,477 | 2,062 |
| `Expect` | 101 | 52 | 52 | 44 |
| `Incremental` | 618 | 311 | 311 | 290 |
| `Incremental.Test` | 79 | 79 | 63 | 63 |

- **The graph buys libraries almost nothing.** It saves roughly 5–25% of lists in test projects.
- **The own-files rule costs more.** The last column leaves out unrelated symbols of the same name, so measure it properly. If it's too dear, skip comments in files without `#if`.
- **`private` functions** keep about nine lists in ten.
- **Two gains:** an unrestored `analyzers.fsproj` no longer blocks a repository, and the 2.4–3.7 s, nearly all evaluation, mostly goes.

It's still better for an agent than today's silent lists: the error carries the same uses and says where to grep.

## 5. What goes

**Delete from the upper branch:**
- In `other_projects.rs`: `Routes`, `packages_have_none_of`, `Installed`, `by_name`, `compiled_names`, `Name::of_a_dlls`, `Scope::Compilers`, the `#load` pass, and `Reason::{FilesUnknown, ChangesFiles, Attribute}`.
- `BuildFacts` and both constant lists.
- All changes to `crates/msbuild` and `tools/msbuild-condition-oracle`.

**Don't merge `project-maps-175`.** Park it for step 4, which searches other projects. Take only `find_in`/`find_projects` (with the sweep above) and the design document. Leave out `ProjectMaps`, `EveryBuild`, `every_build`, `one_build`, `tfm_policy::Builds` and `project_maps_msbuild_diff.rs`.

**Keep** the `references.rs` and `server.rs` work, with 10–12 fixed.

Product code falls from about 1,650 lines to about 500–600 (my estimate).

## 6. Tests

- **Return the reason for a list** (A, B or C) as an enum. Pin it per symbol kind and workspace.
- **Keep the 18 F# consumers.** Assert that no list omits an F# use, and re-pin `LISTED`.
- **Generate workspaces:** each symbol kind, times each place a use can sit. Places: sibling project, file named in `OtherFlags`, `obj`, linked folder, script, unsaved buffer, own file under `#if`, own file linked elsewhere, C# with an escape, C# named argument to a lambda. Assert an error each time.
- **Any unreadable entry gives an error for every kind.** Draw the FIFO and non-UTF-8 names from `hostile`.
- **A DLL symbol never gets a list** beside another source file.
- **Removing any one condition fails a test.**
- **The error reply** always serialises, holds every gap place, and takes linear time.

## 7. What to do

Start a new branch from `origin/main`. Say in the description that it restarts `say-which-projects-were-not-searched-175` after one round. File issues for the graph, attribute items, `CompiledName` and VB. If review finds another route to a symbol, refuse that kind instead of modelling the route.

**For the owner:**
1. Is "source files under the opened folders" the right promise? It leaves out a file outside them that a project inside compiles. Document that.
2. Git worktrees inside an opened folder, such as `.claude/worktrees`, hold copies of every name, so C would refuse nearly everything there. Skip them, or accept the errors? Until answered, give the error.
