# Find-references across projects

> **Status:** the design for [#175](https://github.com/WoofWare/borzoi/issues/175). The owner agreed to step 1 on 31 December 2026 (see "Decisions").
> Step 1 is built, and more narrowly than sections 1 and 3 say: see "What step 1 became". Those sections are for step 4, which will search other projects.
> The measurements are from 31 December 2026. The throwaway code behind them is on the branch `claude/cloud-report/175-measured`.

## The problem

Find-references searches one project. Ask it at a public function of a library, and it lists the library's own uses. It doesn't say that the projects which reference the library weren't searched.

In WoofWare.PawPrint, 762 symbols of `WoofWare.PawPrint.Domain` are used from other projects, 16,844 times. Any list that we give for one of them today leaves those uses out without a word.

## The recommendation

1. **Give a list only when it's complete across the folders that the client opened.** Otherwise answer with an error, which names the projects that we couldn't settle and carries the uses that we did find.
2. **Know a symbol by the place that declares it, and its name.** F# joins projects this way itself. The key is the same whether we read the library from its DLL or, later, from its source.
3. **Rule projects out by their text first,** for symbols with an ordinary name. If a project's files never write the name, it has no use for us to miss. This needs no restore, no build and no name resolution.
4. **Search the projects that are left one at a time,** and keep only a small index of each.
5. **Make every "yes" a closed list.** A list needs each condition below to be proved. Anything that isn't on the list of cases we've tested against F# gets an error. An earlier draft listed what to refuse instead, and a reviewer found ten ways round it.
6. **Don't wait for references from source.** Reading DLLs works now for a library that has been built since its last edit, and the key carries over.

**What to expect.** Keys aren't what limits this: the resolver is. For those 762 symbols, we could list every outside use, and know that we had, for 211 (28%). By kind, that's about half of the module functions and types, a third of the union cases, and none of the members, record fields or active patterns. The rest get an error until the resolver settles more names (#2225 has the same limit within one project).

## What step 1 became

Step 1 was first built with the three rules of section 1, over a graph of the projects. One round of review found twelve ways for it to be wrong, most of them another way for a build to bring a file or a library to a project. So it doesn't ask what reaches what any more.

**A list promises that no other project in the solution has a use.** The owner chose the solution as the scope on 1 January 2027, in place of everything below the opened folders.

**Which solution.** The one that the initialization option `solution` names. Otherwise, go up from the cursor's project as far as the opened folder, and stop at the first folder with a `.sln` or `.slnx` that lists the project. All there that list it count together.

**Which files.** An F# project's evaluated `Compile` items (with `CompileBefore` and `CompileAfter`), for each framework. A C# project's `.cs`, `.razor` and `.cshtml` files below its folder, and the `Compile` items that it writes.

Each kind of symbol has one way to a list, and everything else is an error that carries the uses:

| Kind | A list if |
|---|---|
| Type parameter; local inside an expression | always |
| Parameter of a `let` function or a lambda; a class's own `let`; a module's `private` `let` | C# doesn't stand in the way |
| Function, value, union case, or type that isn't a record (we don't answer for a module at all) | no other F# file has the name as a word, and C# doesn't stand in the way |
| Record type, member, constructor, field, exception, enum case, operator, active pattern, what a `5Q` calls, and all that a DLL declares | there's no other project |

- **The file that declares the first two kinds** may have no `#if`, unless we list every place in it that has the name.
- **A searched file's own unlisted places** count for the third kind if another project compiles that file too, or if it has an `#if`. Comments don't, where there's no `#if`.
- **C# stands in the way** if a file has the name in any part of a word, also by an escape such as `\u0069`, if an F# file has a `CompiledName` or an `Extension`, or if the name isn't plain ASCII. It doesn't if the name has, say, a space, which C# can't write.
- **A record type** is in the last row because F#'s find-all-references counts `{ r with Field = 2 }` as a use of it. `GetAllUsesOfAllSymbols` leaves that out, and so did the measurements below.

These stand in the way too, of all but the first kind, and some only of the last two:

- no solution lists the project, or we know of no project for the file;
- a solution in the same folder that we can't read or parse;
- a project that's missing, that's neither F# nor C#, or whose files we aren't sure of;
- a file that we can't read;
- a project that may compile more than its items say: a target of its own that writes `Compile` items, an `AssemblyAttribute`, and in C# a `Using` item or a Razor file from elsewhere.

If another way to use some kind of symbol turns up, that kind moves down in the table. We don't model the way. And a build that's made on purpose to hide what it compiles goes in the next paragraph, not in that list.

**Not covered:** scripts; projects that no solution in question lists, such as an `analyzers.fsproj`; files that a package's targets add, and what a source generator writes; a source file in `OtherFlags`, and the like.

## 1. What we can honestly say

### What "complete" means

A list is complete if it has every use that F#'s own find-references would list, in every F# project under the opened folders, as the server evaluates it (today that's `Configuration=Debug`).

F#'s own list is narrower than "everything that breaks if I change this". It leaves out calls that don't write the member's name:

| Written | Calls | In F#'s list? |
|---|---|---|
| `let! x = …` | `Bind` on the builder | no |
| `v + v` | `op_Addition` on `Vec` | no |
| `let e : int = v` | `op_Implicit` | no |
| `for i in v`, `use w = …` | `GetEnumerator`, `Dispose` | no |
| `keep 3` in a computation expression | the member with `[<CustomOperation("keep")>]` | no |
| `lenOf v`, where `lenOf` is `inline` and needs a `Len` | `Len` | no |
| `5Q` | `FromInt32` in the module `NumericLiteralQ` | no |
| `v.[0]`, `v.[0..1]` | `Item`, `GetSlice` | yes |
| `{ r with Field = 2 }` | the record type | yes |

Any public member can be called through an `inline` function like `lenOf`. So we should never give an *empty* list for a public member, or for a function in a `NumericLiteral…` module: "F# lists no uses" isn't "nothing uses this".

### The rule

The symbol must first be of a kind that we can answer for (section 2), and its own project's list must be complete. Then every other project must be **settled**, in one of three ways.

**1. It can't reach the library.** All of these hold, for every framework it targets, and for every project it reaches:

- we're sure of its project references;
- it has no `<Reference>` and no package, direct or not, that could be the library under another route;
- it doesn't compile the file that declares the symbol. F# joins the two copies of a linked file, even between projects that don't reference each other, so this goes for `private` symbols too.

**2. It can't write the name.** All of these hold:

- the symbol is a function, value, type, module or union case, and its name is an ordinary identifier;
- we're sure of the project's list of files, and read them all. We read the raw text, so that branches of `#if` that aren't compiled count;
- none has the name in any of its spellings, and nor has an `<AssemblyAttribute>` item, which the build turns into source;
- none of the project's own targets adds files to compile.

**3. We searched it.** All of these hold:

- it loaded, and all its references were read;
- it targets one framework. A second framework can have other references, and so give a name another meaning, with no `#if` to show it;
- **every** DLL that it reads from a project under the folders is current, not only the library's. In the probe, a stale `Mid.dll` still had a `limit` of its own, which hid the use of the library's `limit`;
- we settled every place that writes the name.

If any project isn't settled, the answer is an error.

**How well the last condition does.** In PawPrint, 499 of the 762 symbols have an outside use that we don't resolve. In all 499, the name is also written somewhere that we didn't settle, so the rule refuses. It also refuses 48 symbols whose outside uses we had all found. On the F# compiler's projects it refused 291 of 292, and the last is the `.fsi` case in section 2. But neither solution writes a use in any way other than by its name. So this shows that the rule works for ordinary names, and says nothing about the spellings below.

### What we say in each case

| Situation | Answer |
|---|---|
| Not restored, not built, or built before the last edit | Error that names the project and the command to run, unless rule 1 or 2 settles it |
| Won't load, or we're unsure of its references | Error, unless rule 2 settles it |
| We're unsure of its files | Error, unless rule 1 settles it. It could compile the declaring file itself |
| Several frameworks | Error, unless rule 1 or 2 settles it |
| `InternalsVisibleTo` | Search for an `internal` symbol as if it were public. That only costs time |
| C#, Visual Basic or Razor | Error if it may reach the library and its text has the F# or a compiled name (`NewCircle`, `IsCircle`, `FooModule`, `OopsException`). We don't resolve these |
| Scripts (`.fsx`) | Error if one has the name in its text. Only `#r` and `#load` could connect it, and we don't follow them |
| A `.fsi` file in another project | The resolver doesn't read signature files, so a name in one isn't settled |

**Not covered,** which the documentation has to say, since a plain list can't:

- projects outside the opened folders, and builds with other properties than the server's own, such as another configuration, or what a reference passes on in `AdditionalProperties`;
- files that a *package's* targets add while building. The server doesn't run targets, and doesn't see these files for any other request either;
- names in strings, reflection or XAML, which F# doesn't list.

### How the client sees it

The protocol's answer is a bare list of locations, with nowhere to say "partial". Its error can hold a message and data. So:

- the message says what we found and what stopped us, for example: *"Found 14 uses, but the list may not be complete. App.Tests hasn't been built. Tools.fsproj writes `limit` in 2 places that I couldn't settle."*
- the data holds the uses, and each gap with its project, its reason and its places.

This follows #1474 and #2208, where the owner chose an error with a reason over a partial list. I don't know which clients show an error's data to their user, so the message has to be enough by itself.

## 2. How a symbol is known in another project

### The key

**The project that declares it, the file, line and column of its declaration, and its name.**

F# compares a symbol from one project with a symbol from another in the same way. `valRefDefnEq` and `tyconRefDefnEq` (`src/Compiler/Checking/NameResolution.fs`) accept two symbols that share a name and either their place in the signature or their place in the implementation. An F# DLL records those places in its signature data, so they survive the build.

I tested this on two small libraries that cover the cases below. Each library's symbols were taken from its own check, and F# was asked for their uses in a second project (`FSharpCheckProjectResults.GetUsesOfSymbol`):

- F# gave the same answers with the library as source and as a DLL.
- The key gave F#'s exact list for 145 of 158 symbols. The other 13 are the three kinds marked **†**. The probes hold few named arguments and no aliases, so the parameter and constructor rows rest on the reviewer's separate probes.

In PawPrint, all 7,112 places that we resolved to a type, module or function had F#'s own declaring place. The other 2,494 that we resolved were union cases, with F#'s name for the case. None was wrong.

### Each kind of symbol

"Has it" says whether our assembly reader keeps the place today. Apart from cases and fields, which have the type's place and their own name, the DLL's signature data has it wherever the reader doesn't.

| Symbol | Key | Has it | Step |
|---|---|---|---|
| Module function or value, with or without `[<CompiledName>]` | place + F# name | yes | 4 |
| Type, module, exception, measure, abbreviation | place + name. `Box` and `Box<'T>` have different places | yes | 4 |
| Union case | the union's key + the case's name | yes | 4 |
| `[<Literal>]` | place + name | no | 4 |
| Optional extension member | place + name | yes | 6 |
| Overloaded method | place + name. Each overload has its own place | no | 6 |
| Constructor **†** | place. F# also lists `C()` as a use of the type `C`. `Mid.Alias()` is a use of the constructor and doesn't write `C` | no | 6 |
| Property or event **†** | The declaration is recorded as `get_P`, and a use as `P`. Join a property to its accessors | no | 6 |
| Record field, enum case, field of a union case or exception | the type's or case's key + the field's name | only the name | 6 |
| Active pattern case **†** | the whole pattern's place + the case's name. A use never gives the case's own place | no | 6 |
| Parameter of a method or constructor, used as `f(count = 3)` | place + name. With a signature, the `.fsi`'s name | no | none yet |
| Operator, indexer, `NumericLiteral…` module, namespace | refuse | | none |

**Until a kind has its step, we refuse it** wherever another project may reach the library. Text can't rule a project out for these kinds, because F# lists uses that don't write the name:

| Library declares | Another project writes |
|---|---|
| `module NumericLiteralQ` | `5Q` |
| `let (~-.) x` | `-."x"` |
| `let (?<-) o n v` | `"a"?foo <- 3` |
| a constructor of `C` | `Mid.Alias()`, `[<Mid.LimitAlias>]` |
| a property that `[<DefaultMember>]` names | `x[3]` |

Two modules of the same full name in different projects are one symbol to F#: asked for one, it lists both. We'd list only the module that was asked about, which is the better answer. The test has to allow for it.

Names alone, or XML documentation IDs, aren't enough. F#'s records give no documentation ID for types, cases and fields. The IDs use compiled names, and two members that differ only in return type can share one.

### Which places we hold

A library with a signature file has two places for each symbol. For a function, we keep the `.fs` one, but F# reports the `.fsi` one. For a type, the DLL records only the `.fsi` one. So the key must hold both where both exist, and match on either, as F# does. In the library itself, joining the two is #2208, which has to be done first for libraries with signatures.

### Where no key is safe

Refuse if:

- **the DLL isn't current.** The places would be out of date, and could name the wrong symbol. Today's check (`built_from.rs`) only reports a change that it can prove. This needs the opposite: proof that nothing changed. That takes the debug file's checksums for every source file, open buffers included, and a project file and imports that are no newer than the DLL. Sources alone aren't enough: if `f` is declared in both branches of an `#if`, a new define moves it with no source changing.
- **the build rewrote its paths** (`PathMap`, which deterministic CI builds use). F# writes the mapped path into the DLL. Refuse unless we can match each mapped path to exactly one of the project's files.
- **two symbols of the same name share a place,** or the reader couldn't tell which method a place belongs to.
- **the member is virtual, abstract, an override or an interface's.** One use can mean several declarations. In the probe, a call goes to the `default`'s place and an override in an object expression goes to the `abstract`'s.
- **the file has `#line` directives,** or the library is a type provider. I haven't looked at what F# records for these.

The project half of the key is the project whose output the DLL is, by path. The assembly's name isn't enough, since two projects can share one. If a DLL has the library's name but isn't at its output path (a copy, say, or a Release build), refuse.

## 3. Which projects to search

1. **Find every project file** under the opened folders. The workspace diagnostics request already does this.
2. **Evaluate each one** for its files, references and frameworks. The server caches this for the framework that it shows a project as. Others are evaluated each time.
3. **Turn that round** into two maps: a file to the projects that compile it, and a project to the projects that reach it.
4. **Start from every project that compiles the declaring file.** If two projects link to one file, F# treats its declarations as one symbol, because it compares places. Search each of those projects and what depends on it, for a `private` symbol too.
5. **Rule projects out,** as in section 1. Search the rest.

The first map is the ownership index of #103, and it's what #104 needs for linked files. `docs/workspace-index-plan.md` shelved that index until something needed it. This does, and so do they.

I'd use the opened folders and not the solution file: a solution can leave projects out, and a folder can hold several. A project counts as reachable unless rule 1 proves otherwise.

**What ruling out by text gives.** For the 681 names of types, modules, functions and union cases that `PawPrint.Domain` shows to other projects, out of the five projects that depend on it:

| Dependent projects with the name in their text | 0 | 1 | 2 | 3 | 4 or 5 |
|---|---|---|---|---|---|
| Names | 126 | 100 | 406 | 34 | 15 |

- Reading all the text took 33 ms.
- It never ruled out a project where F# has a use.
- Where some project does have the name, F# has a real use in one of them 93% of the time (517 of 555).

F#'s compiler service has an option that does the same for its own find-references (`captureIdentifiersWhenParsing`). It compares only the plain name and the attribute form, so I wouldn't take it as proof that this is safe.

**The spellings** for these kinds are the name, the name in double backticks (also as `` ``Box`1`` ``), `Limit` for `LimitAttribute`, and `IsCircle` for `Circle`. A test must hold that list to F#'s records over generated programs. #2226 shows how such a list goes wrong when it's written from memory.

## 4. What it costs

Measured on Linux with 4 cores and 16 GB, in one process, with a release-like build. "Resolve" includes reading the referenced DLLs.

| | WoofWare.PawPrint | The F# compiler |
|---|---|---|
| F# projects | 9 | 18 |
| Projects that reach the library | 5 | 14 |
| Lines in them | 91,914 | 244,937 |
| Evaluate every project | 0.4 s | 0.7 s |
| Work out what reaches the library | 0.6 s | 2.1 s |
| **Resolve them, first time** | **4.5 s** | **43.5 s** |
| Infer their types | 0.24 s | 0.15 s |
| Search every record | 0.07 s | 0.08 s |
| **Same question again, nothing changed** | **0.06 s** | **0.04 s** |
| **Memory, all kept** | **2.5 GB** | **11.7 GB** |
| Peak memory, each project dropped after its search | 1.1 GB | 4.0 GB |

**The F# compiler's column isn't its solution as it stands.** The server can't load that: it's unsure of the references of 38 of the repository's 74 projects, and of the files of 26. I made plain project files from the arguments that MSBuild gives the compiler, with the real sources, symbols and references. I added the repository's six small samples, and told the server to trust the symbols, since it refuses files that ask about `NET5_0_OR_GREATER` and the like (#1250).

**Most of the time goes on reading one DLL again and again.** Every project reads `FSharp.Compiler.Service.dll` (24 MB) for itself, which takes 2.25 s and about 0.8 GB. Reading it once would save about 29 of the 43 seconds. That's arithmetic, not a measurement. I don't know how much memory it would save, since each project also builds its own tables. The on-disk cache doesn't help: it holds packages and .NET's own assemblies, not a project's output.

After the library is rebuilt, every dependent project has to be resolved again, so the next question costs the "first time" figure.

**What that means for the design:**

- Read each DLL once for the whole server (step 2).
- Keep an index of each searched project (its uses by key, and the names it didn't settle), and drop the rest. I haven't measured the index.
- Allow for the cost of proving that DLLs are current: each source file under the folders is hashed once, and again when it changes. I haven't measured this.
- Search in small steps, as the workspace diagnostics request does, so that other requests aren't held up, and report progress.

## 5. The steps

Each is one pull request and is useful by itself.

**1. Stop leaving other projects out silently.** Done, as "What step 1 became" says: `crates/lsp/src/other_files.rs` and `solution.rs`, and `references_other_files_diff`, which holds it to F#. It gives no new uses, but a list now means what it says.

**2. Read each DLL once.** Share what's read between the projects that reference it. Hover and go-to-definition get faster too.
*Test:* the existing gates don't move, and a count of reads is one for each DLL.

**3. Give every F# declaration its key.** Keep both places in the assembly reader, for members, properties, literals and constructors too, and add the proof that a DLL matches the current text. Go-to-definition can then go from a use to the referenced project's own source.
*Test:* for generated libraries and the corpus, each key is the place and name that F# gives, or there's none.

**4. Search other projects for functions, values, types, modules and union cases.** This is rule 3. These are the kinds that we resolve best.
*Test:* the F# comparison below, over whole lists.

**5. Ask from a use.** With the cursor on a library's symbol in `App`, find the library's project and answer as if asked there. It must give the same list as asking at the declaration.

**6. Constructors, members, properties, fields and active patterns.** Use the rules marked † above, and never give an empty list for a public member. This gives little until the resolver settles more: of the 5,936 places it declined in PawPrint, 4,913 are names after a dot.

**7. Several frameworks, scripts, and named arguments,** each if it turns out to matter. C# needs its own design.

Libraries with signature files get a list only after #2208. #2225 has to be answered as well: a list can't be complete across projects if it isn't in its own.

### The test against F#

`fcs-dump` already checks a group of projects that reference each other from source (`uses-project-graph-batch`). It needs one new operation: take each symbol that the library declares, and ask each other project's results for its uses with `GetUsesOfSymbol`. (`GetUsesOfSymbolInFile` is the same question about one file, on `FSharpCheckFileResults`.) Then, for every symbol:

- a list must be exactly F#'s, over all the projects, apart from modules and namespaces that F# joins by name;
- an error is allowed, and its uses must all be in F#'s list;
- the manifest pins which symbols get a list, so a lost answer shows.

Two inputs are needed. The generated library-and-consumer graphs behind the project-graph oracle cover the kinds of symbol. WoofWare.PawPrint, already in the corpus, is a real solution, but it has to be built first, and today's gate only restores.

## What I don't know

- **One solution.** The figures for what we resolve come from PawPrint. F# reported 124 errors in its test project under our oracle, which may have changed some records there. On the F# compiler, only 21 of 313 symbols got every use, but F# reported errors in most of those projects too, and couldn't check the two largest test projects. So I use that solution for cost, and not for accuracy.
- **The 28% is a ceiling.** It counts outside uses only. The library's own uses have to be complete too, which I didn't measure together.
- **What other ways F# has** to list a use that doesn't write the name. The tables have what two rounds of probes found. That's why the kinds are a closed list, and why the step 1 test has to come from generated programs.
- **A real project with several frameworks.** The case against searching only one was run with a define in place of a second framework.
- **How often a project's own targets add files,** which decides what that condition of rule 2 costs.
- **macOS and Windows.** Everything ran on Linux.
- **How long a client waits,** and what it shows for an error.

## Decisions

By the owner, on 31 December 2026:

1. **An incomplete list is an error that carries the uses.** The message itself holds them, as well as the data, since some clients show only the message: each as `path:line`, with the text of the line if it's short, up to a sensible number, and then "and 212 more".
2. **Step 1 goes in before step 4.** `PawPrint.Domain` loses its lists for about four in five of its outward functions, types and union cases, and 93% of those really are incomplete today.
3. **A C# project or a script that mentions the name blocks the list.**
4. **Files that a package's targets add aren't covered,** and the documentation says so.

And on 1 January 2027: **the scope is the solution.**

One question is open, and step 1 doesn't need it:

5. **How long may the first question take, and how much memory may it use?** Without a limit it's 43 s on the larger solution, or perhaps 15 s after step 2. A limit would give an error that says how far it got.
