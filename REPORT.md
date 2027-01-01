# `175-step1`: find-references says when another project may have more uses

**Commit:** `fd3aa8019` on `claude/say-which-projects-were-not-searched-175`. It's one commit on top of `175-maps` (`131d45904`), which is on `main` (`870379e66`). It needs the maps, and neither `hint-path` nor #2480.

## What it does

Find-references still searches the cursor's project alone. Now it gives a list only if nothing else under the opened folders may have a use. Otherwise it answers with an error that carries the uses, in the message and in the data:

```
Found 2 uses in this project, but there may be more elsewhere. Find-references doesn't search other projects.

- /w/B.fsproj has the name, and I don't check what it means there: /w/B.fs:1, /w/B.fs:2
- /w/C.cs may use it, and needn't write its name to do so

The uses in this project:

- /w/A.fs:12  let x = limit
- /w/A.fs:13
```

It names up to 10 gaps and 50 uses, and then says how many more there are. The data has them all.

**Another F# project is ruled out** if none of its files has the name, or if it can't reach the symbol: not by project references, not through a package, and not by compiling the file that declares it. The name counts only for functions, values, types, modules, union cases and parameters. For the rest, such as members, operators and active patterns, F# also lists uses without the name. A local is ruled out everywhere unless its file is built twice and has an `#if`. A `private` one can be used only by a project that compiles its file.

**What counts as another way to reach it:** a project may also get the library's DLL from a file of its own, as by a `<Reference>`. So it isn't ruled out by its references if a file outside the SDK has an item that isn't one of 26 ordinary kinds (`Compile`, `None`, `PackageReference`, …), a target that changes items, or one of three properties that can name a DLL, such as `OtherFlags`. The name still rules it out.

**A script, C#, Visual Basic or Razor file blocks the list** if it has the name, also as part of a word and by its `CompiledName`. For a kind of symbol that needn't be named, any such file blocks it.

## What it doesn't cover (the module's header says so)

- projects outside the folders, and folders opened later: the server doesn't handle that notification;
- files that a package's targets add, by the owner's decision;
- a package that a project names and hasn't restored since;
- names in strings;
- uses that we miss inside the cursor's own project (#2225).

## What it costs

**Lists that are left,** over the symbols that each library exports (a sample of up to 400 for PawPrint):

| | Lists | Errors |
|---|---|---|
| `WoofWare.Expect` | 52 | 21 |
| `WoofWare.Incremental` | 293 | 283 |
| `WoofWare.LiangHyphenation` | 22 | 15 |
| `TypeEquality` | 25 | 10 |
| `WoofWare.PawPrint.Domain` | 109 | 509 |
| `WoofWare.PawPrint` | 273 | 241 |
| The test projects of these, together | 926 | 54 |
| The F# compiler (21 projects, a few symbols of each) | 0 | 83 |

`Domain` keeps about one in six, which is the "four in five" of the design.

**One project can block a whole repository.** I saw it again while I measured: `WoofWare.Expect` had no list at all until I restored its `analyzers.fsproj`. Three of the six repositories have an `analyzers.fsproj` whose SDK is a package. Until that is restored we can't tell what it compiles, and hardly any public symbol gets a list. The message names it and says that restoring may help. I could take such a project to compile only files under the opened folders, and then look for the name in all of those. That would give most of the lists back, at the price of a wrong one if it compiles a file from elsewhere. **That's a choice for you or the owner, and I didn't make it.**

**Time:**

| | First question | Later ones |
|---|---|---|
| PawPrint (9 projects, 599 other files) | 0.2 to 0.3 s | 10 to 20 ms |
| The F# compiler (74 projects, 7,076 other files) | **2.4 to 3.7 s** | 0.3 s |

So it takes more than 3 s at worst on a folder of that size, once. You said that 3 s is fine there. Nearly all of it is evaluating the projects.

## How it's known

`references_other_projects_diff` takes about a minute:

- **Against F#.** 18 projects reach one library by each route that we know of, with the names of its symbols or without. MSBuild says what the compiler gets, and F# what it uses. No list may leave out a use. The test also pins which symbols get a list beside each project, so a lost one shows.
- **By hand, where F# has no say:** scripts, files that a script loads, C#, Visual Basic, Razor, projects that are broken, unrestored or have a missing file, and folders that can't be read.
- A file that no project in its folder compiles; names for other languages; and a file with 600,000 mentions of the name.

I undid about 60 parts by themselves, and a test fails for each. A few needed a better test first. For the last version I repeated only the ones that had changed.

## The fresh reviewer

It saw the version before this one, which still stood on `hint-path`. **Nobody fresh has seen the rule on other ways to reach a library** (the 26 kinds of item), so that's where I'd look first.

It found four ways to a wrong list. All are fixed and in the test:

- **A file whose own project we don't find,** as with a shared folder of linked files, skipped the check altogether. That was the likely one.
- **Type parameters and local operators** in a file that is built twice and has an `#if`.
- **Operators and patterns by another spelling:** `let op_MinusMinus` used as `1 -- 2`, `` ``|Big|_|`` ``, and a `(::)` case.
- **C# and Visual Basic by other names:** `CompiledName`, and the case of letters.
- And an assembly attribute that a task makes, which it called contrived.

It also found a search whose time grew with the square of a file's size (47 s on a 1.3 MB file), a message that blamed the wrong project, and that `private` functions needlessly lost their lists. All fixed.

## Worth an issue

- A client that sends only the old `rootPath` has no opened folders for us, so it always gets lists.
- Folders that are opened or closed later are ignored, here and by workspace diagnostics.

## Together with #1474

That branch says "no uses, but I can't be sure" for a list that's empty. Both hook in at the same place, after the search of the project. When the second lands, its check should run first for an empty list, and mine after it.

## Checks

All on `fd3aa8019`, in one or two runs, since my runs are cut off after two hours:

| Check | Result |
|---|---|
| fmt, clippy and strict docs for the whole workspace | pass |
| featureless clippy and docs for `borzoi-msbuild` | pass, before the last rebase |
| All tests of `borzoi` | 1,278 + 839 pass, 0 fail |
| All tests of `borzoi-msbuild`, `borzoi-corpus-diff` and `borzoi-oracle-harness` | pass, before the last rebase |
| Sweeps `msbuild` and `lsp` | pass |
| Project gate, all steps | pass, no manifest moved |

`main` has gained two commits since (`814728031`). They merge without a conflict, and I haven't tested them together.


**Not checked:** macOS and Windows.
