# Treat a missing FSharp.Core as a reference that wasn't read (#2472)

## Please don't land this branch as it is: the rule costs far too much

You asked how many wrong answers go in Fable's files, beside the right ones. I compared every hover with F#'s own answer, in `Fable.AST` and in 25 of the 26 source files of `Fable.Transforms`. (The last has no names to compare.)

| rule, if we read no FSharp.Core | wrong answers that go | right answers lost |
|---|---|---|
| **this branch:** no library name gets an answer | 18 | **about 10,000 of 81,900** |
| no name that FSharp.Core has, whatever it is | 18 | about 1,600 |
| **what I propose:** no .NET *type* whose name a module or a type of FSharp.Core has | 18 | **23** |

- **The two figures I gave before were changed hovers, which nobody had compared with F#.** Of the 17 in `Fable.AST`, all were right. `Prelude.fs` loses 28 right names and one wrong one.
- **All 18 wrong ones are `System.String`,** where F# takes FSharp.Core's module `String`. The issue's own examples, `List.toArray` and `Array.zeroCreate`, are the same kind.
- **How the narrow rule would work:** a fixed list of the names of FSharp.Core's modules and types, and a test that compares it with the real FSharp.Core, so that it can't go stale.
- **What it wouldn't cover:** a function such as `failwith`, which the project declares too, with an `open` after it. Fable has no such case.
- **The other way** is to wait until we read the FSharp.Core that a project names in its `<Reference>`. That would fix these answers and cost nothing.

**Your three findings of round 1** are done, but not pushed, because the narrow rule changes two of them. The C# tests got past my search because I gave a stand-in only to projects whose *answers* are checked, and those three check only that the references are incomplete. To find any others, I'd switch off the other reasons for "incomplete" and run the suite with the rule and without it.

**The decision I need: the narrow rule, or wait for `<Reference>`? I recommend the narrow rule.** The rest of this report is about the branch as it is.

**The commit:** `ca29f35` on `claude/no-fsharp-core-2472`, on top of `main` at 8b51c73.

**If we read no FSharp.Core for a project, no library name gets an answer now, and hover says why.** Before, we took FSharp.Core's names for .NET's:

```fsharp
open System.Collections.Generic
let f (acc: int list) = acc |> List.toArray     // F#: FSharp.Core's List. We said System.Collections.Generic.List.
```

## What it does

- F#'s compiler always finds an FSharp.Core: one that the project hands it in a way we don't read, or the copy that it comes with. So if none of the assemblies that we read calls itself FSharp.Core, we treat it as a reference that we haven't read. That uses what exists for those (`mark_referenced_assemblies_incomplete`).
- **The package folder without its DLL is the same case**, and is tested.
- **A project for which we read no assembly at all is, too.** The names it declares itself then get no answer after an `open` that may bring in FSharp.Core's.
- **Hover says:** "The analyzer read no `FSharp.Core` for this project. The compiler may still have one: from a reference that the analyzer doesn't read, or the copy that the compiler comes with." Then it says how to get it back.
- **One thing to know about getting it back:** once NuGet has written `project.assets.json` for a package without its DLL, `dotnet restore` keeps the empty list, even with `--force` and with the package whole again. The assets file has to be deleted. The hover says so.

## What it doesn't cover

- **We don't read the compiler's own copy**, so these projects get no library names, where a better fix would give them all.
- **`<Reference Include="…/FSharp.Core.dll">` still isn't read.** Fable's `Fable.AST` and `Fable.Transforms` do this. They lose a few right answers from .NET: 17 of 1,127 hovers in `Fable.AST`, and 29 of 604 in one file of `Fable.Transforms`.
- **If a reference is also unbuilt or unreadable, hover speaks of that one alone.** After the build, the names are still without an answer, and hover then speaks of FSharp.Core.
- **Still wrong, contrived, and the same on `main`:** a DLL that calls itself FSharp.Core inside, but whose file has another name. F# goes by the file's name, and we go by the name inside.
- With several target frameworks, the text doesn't say which one it speaks of.

## How I know

- **F# builds the project** with `DisableImplicitFSharpCoreReference`, and finds `List.toArray` and `Array.zeroCreate` in FSharp.Core (SDK 10.0.401).
- **The new test** hovers over `Array`, `length`, `String`, `DateTime` and a `failwith` that the file declares too, before `open Microsoft.FSharp.Core`. It does so with FSharp.Core, without it, without any reference, and with the package but no DLL. Then it lays a sound restore under the same running server, which has to answer again.
- **I undid 8 parts of the change, one at a time.** A test failed for 6: the check itself, the case with no assembly at all, an unbuilt and an unread reference winning over the missing FSharp.Core, and both texts. Two survived, and both make no difference to an answer. Marking the extension members unknown is already covered by marking the references incomplete. An assembly whose name we can't read already counts as unread.
- **The real server on the issue's program:** before, `List` is `System.Collections.Generic.List` and the second `Array` is `System.Array`. Now both get no answer, with the text above.

**Test projects changed.** Many tests used a project with `System.Runtime` alone, so the new rule applied to them. They now have a small stand-in called FSharp.Core that declares none of its names, or the real one. I looked for tests that would pass for the wrong reason: I had the server log each time that it found no FSharp.Core, ran the whole suite, and gave one to each project whose answers are checked. No manifest changed and no check was loosened.

## What the fresh subagent found

- **A real wrong answer, fixed:** my first version left out a project for which we read no assembly at all, "as there is nothing to answer wrongly". There is: the file's own `failwith`, `Ok` and `List.map` were given where F# takes FSharp.Core's.
- **Untrue text, fixed:** it said that no reference is FSharp.Core, which is false for Fable's projects, and that the compiler uses its own copy.
- **Advice that didn't work, fixed:** the restore, above.
- **Missing tests, added:** FSharp.Core missing beside an unbuilt or unread reference, the extension members, and a running server that gets it back.
- **Left, listed above:** the DLL with another file name, the unbuilt reference that hides the message, and the target framework.
- **It held:** about 80 lines of FSharp.Core names, patterns and attributes; removing and restoring the package while the server runs; a project that gets FSharp.Core through a project reference; an empty, cut-off or damaged DLL.

## Checks

| check | result |
|---|---|
| `cargo fmt --check` | passes |
| clippy, whole workspace, and featureless for `sema` and `assembly` | passes |
| strict rustdoc for `borzoi`, `borzoi-sema`, `borzoi-assembly` | passes |
| tests of `borzoi` | 1,262 unit and 824 integration tests pass, none fails |
| tests of `borzoi-sema` and `borzoi-assembly` | 2,308 and 1,102 pass, none fails |
| `corpus-sweeps.sh lsp sema` | all pass, and no manifest moves |
| `project-corpus-gate.sh resolution` | passes: no wrong answers, and no line of the manifest moves |

I ran these on top of 39acbb9. `main` has moved by three commits since (#2474, #2477, #2479). On top of those I ran 61 tests of `borzoi` again: this change's own, and the ones about project environments and unbuilt or changed references.

One run of the sema tests was killed for lack of memory while other runs were going. The figure is from a second run on its own.

**Not run:** the other steps of the whole-project gate, the subagent on the changes made after its report, and Windows or macOS. The tests of `borzoi-corpus-diff` weren't run on this branch, but the gate's step uses it.

## Follow-ups

- Read the FSharp.Core that the compiler comes with, and `<Reference>` items. Either would give these projects their names back.
