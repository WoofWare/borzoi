# `hint-path`: `<Reference>` items

**Commit:** `db90df68f` on `claude/reference-items-with-hint-paths`, on top of `39acbb98b`. No open issue covers this, so the commit names none.

## The bug

We ignored every `<Reference>`, and were certain that the references were complete. I built a project with a `<Reference Include="Shadow">` and a `HintPath`, where `Shadow.dll` hides some of FSharp.Core's names, and ran it. We named the wrong thing for four names:

| Name | We said | The program used |
|---|---|---|
| `Console` | `System.Console` | Shadow's |
| `List.map`, `id`, `Seq.length` | FSharp.Core's | Shadow's |

A plain `net472` project was wrong too, with no items of its own: we said its references were complete with one DLL, `FSharp.Core`. It's marked incomplete now.

## What it claims

If we don't mark a project's references incomplete, the DLLs that we read are the ones that a build gives the compiler. We now answer for:

- an item with a `HintPath` to a DLL that's there, however the item is named and whichever way the slashes go;
- an item whose name is a DLL's path;
- the bare name of an assembly that the framework or a package gives anyway.

An item gets no answer, and marks the references incomplete, if it has:

- metadata other than `HintPath`, `Private`, `Visible`, `Pack` and `SpecificVersion=false`, or metadata that we can't work out;
- the name of another reference, by file or by assembly, or of a `None` or `Content` DLL in the project (a build prefers that one);
- no DLL at its hint, or one whose assembly isn't named after the file;
- a target framework that isn't .NET or .NET Standard.

So does a project that changes `AssemblySearchPaths` and has items, or that holds an item type which the SDK passes straight to the compiler (`ReferencePath` and eight more).

## What it doesn't claim

- `-r:` in `OtherFlags`, and items that a project's own target adds.
- An `<ItemDefinitionGroup>` for `Reference`, or changed search paths, in a project with **no** `Reference` items. The reviewer found that a build applies these to the framework's own references. The four such projects it tried don't compile, so I left it.
- A project that isn't restored, with on-demand restore switched on: we don't see its packages' build files. That's #1029, and it's why such a package's `<Reference>` is still missed there.
- .NET Framework: I couldn't build one offline, so we never answer. A unit test holds that.

## How it's known

`reference_items_msbuild_diff` compiles small projects with the real SDK, as far as the compiler's arguments, and compares the DLLs. Where we're sure, the sets must be equal.

| Test | Projects | Answered | Wrong |
|---|---|---|---|
| The ordinary shapes; each must be answered | 36 | 36 | 0 |
| A grid of name, hint, metadata, surroundings and framework: every pair of values | 168 | 12 | 0 |
| The same, every two steps from a plain item (ignored; I ran it) | 557 | 42 | 0 |
| Odd projects, among them one for every item type and property that the installed SDKs' own targets make references of | 27 | pins nothing | 0 |

The grid is mostly strange combinations, so few are answered. Reading the item types from the SDK found two that neither I nor the reviewer had.

## How often it matters

- None of the 30 or so projects in the corpora I had writes its own `<Reference>`. One, `WoofWare.Expect.Test`, gets one from NUnit's runner. We now read that DLL (212 DLLs, as in its build; it was 211), and it's still complete. None of the other 21 that I could restore changed.
- In the F# compiler's repository, 17 of 74 write their own: nearly all bare names for `net472`, three with a `HintPath`, and one a path. I could restore 28. The 24 of those that were incomplete still are, and seven of them gain two DLLs. The other four are still complete.
- **Cost:** about 0.3 s, once each time a project's references are loaded, and only if it has a hinted item. It's the check on assembly names, which reads every other DLL's.

## The fresh reviewer

It tried about 200 shapes and found nine ways to a wrong answer. Fixed, each with a test:

- a project opened through a link, with a hint that leaves the folder by `..`;
- `AdditionalExplicitAssemblyReferences`, and three item types that I'd missed;
- a package's DLL whose assembly has the hinted name and whose file doesn't;
- a path that a build decodes twice (`a%2520b`);
- `Include="Shadow.dll"` with a `Shadow.dll.dll` among the `None` items;
- a file called `System.Xml` beside the project.

Not fixed: the two in "What it doesn't claim" (definitions and search paths, and #1029). It also warned that MSBuild remembers a wrong name for a DLL across the projects of one run, which could have made the grid flaky. The case that causes it now has a DLL of its own.

It also made 22 changes under one long-lived server (DLLs replaced and deleted, links moved, props files coming and going), and the answers were a fresh server's each time.

## Undoing each part

I undid 26 parts separately, and each one fails a test. Three survived at first: hints like `lib\Shadow.dll`, blanks in a path, and the assembly-name check. The first two needed new cases, and the third needed a real package.

## Checks

All passed: `cargo fmt --check`; clippy on the workspace, and featureless for `borzoi-msbuild`; strict rustdoc, both ways; full tests of `borzoi-msbuild`, `borzoi`, `borzoi-corpus-diff` and `borzoi-oracle-harness`; the `msbuild` and `lsp` sweeps; the whole-project gate. No manifest moved.

These ran one commit back, before #2450 landed. After the rebase I reran the reference tests and the harness's, not the rest. #2450 only touches `cst`, `print` and their tests.

**Not checked:** macOS and Windows, and a real `net472` build.

## Follow-ups worth an issue

1. **The wrong `List.map` with an ordinary project reference.** If a referenced library has a `module List` in the consumer's own namespace, or a `module Seq` inside an assembly-level `AutoOpen` module, F# uses the library's and we say FSharp.Core's. This has nothing to do with `<Reference>`, and I found no issue for it. I'd do this one first.
2. **Two DLLs for one assembly.** The SDK drops a framework's DLL if a package has a newer one, and drops some of a package's copies. We keep both, and are certain. The reviewer saw it with `System.Security.Cryptography.Xml` 8.0.2 on `net6.0`, and with `Microsoft.NET.Test.Sdk` 17.12.0. I haven't looked for a wrong answer that comes of it.
3. **A project opened through a link** may have the same trouble with `..` in its `Compile` and `ProjectReference` paths as it had here. I haven't tried it.
