# Don't take FSharp.Core's `String` for .NET's without FSharp.Core (#2472)

Rules for a project for which we read no FSharp.Core, measured on about 81,900 answers in 25 files of `Fable.Transforms`, each compared with F#:

| rule | wrong answers that go | right answers lost |
|---|---|---|
| the old branch: no library name gets an answer | 18 | about 10,000 |
| no .NET type whose name FSharp.Core has | 18 | 23 |
| **this commit:** the same, but only before a dot, and only if the type lacks the name after it | **18** | **0** |

**The commit:** `dc2721c` on `claude/no-fsharp-core-names-2472`, on top of `main` at b52bd09. It replaces `claude/no-fsharp-core-2472`, which shouldn't land.

## PR text

TITLE: Don't take FSharp.Core's `String` for .NET's without FSharp.Core (#2472)

```fsharp
open System
let f (xs: string list) = xs |> String.concat ", "     // we said System.String
```

This `String` is a module of FSharp.Core, since F# looks for modules first before a dot. We took it for .NET's `System.String` in a project for which we read no FSharp.Core: one that gets it through a `<Reference>`, or whose package folder holds FSharp.Core's directory without the DLL. F#'s compiler still has one there.

Now a library's type gets no answer if it's the first name of a path, it lacks the name after the dot, and FSharp.Core has a type or a module of its name. Hover says that we read no FSharp.Core and how to get it back. If a project reference isn't built either, hover names that too, since it may add the missing name as an extension.

**18 wrong answers go, and no right one.** We asked for hover at each of the 128,826 names in 25 files of `Fable.Transforms`, which gets its FSharp.Core through a `<Reference>`, with and without the change, and compared with F#'s own answers. Only those 18 differ, and F# takes FSharp.Core's `String` in all of them. Names like `String.IsNullOrEmpty` and `Task<int>` keep their answers.

| rule | wrong answers that go | right answers lost |
|---|---|---|
| no library name gets an answer | 18 | about 10,000 |
| no .NET type whose name FSharp.Core has | 18 | 23 |
| **this change:** the same, but only before a dot, and only if the type lacks the name after it | **18** | **0** |

The names of FSharp.Core are a fixed list, and a test compares it with the real DLL.

**It doesn't cover** a function that the project declares and FSharp.Core has too, such as `failwith`, with an `open` of FSharp.Core's namespace after it. We still take the project's there, and F# takes FSharp.Core's.

## Codex's round 1

| finding | now |
|---|---|
| 1. the compiled name was looked up | the source name is. The grid against F# has a type called `String` in source alone and one called `Array` in metadata alone, and both orders of the `open`s. Before the fix, both directions failed |
| 2. hover named only the missing FSharp.Core | it names an unbuilt project reference as well. A test through the server has both causes |
| 3. a row in `boundaries.tsv` | added |

**Not changed:** a reference that we *couldn't read* gets no such note, as with every other reason.

## What was wrong, and what we do now

```fsharp
open System
let f (xs: string list) = xs |> String.concat ", "     // we said System.String
```

- **F#'s compiler always has an FSharp.Core:** from a `<Reference>` that we don't read, or the copy that it comes with. Before a dot, it looks for modules first, so this `String` is FSharp.Core's.
- **Now a library's type gets no answer there** if it's the first name of the path, it lacks the name after the dot, and FSharp.Core has a type or a module of its name.
- **Hover says why,** and how to get FSharp.Core back if it should come from its package.
- **Everything else keeps its answer:** `String.IsNullOrEmpty`, `(s: String)`, `System.String.Empty`.

## Why it's narrower than the rule you approved

- **The 18 wrong ones and the 23 right ones differ in one thing:** .NET's `String` has no `concat`, but it has `IsNullOrEmpty`.
- **By name alone, it would have cost more than we measured.** FSharp.Core 11 has the modules `Task` and `ValueTask`, so each `Task<int>` in such a project would have lost its answer. Fable doesn't show that.

## The list of names

It's a fixed list of 247 names, in `fsharp_core_names.rs`. A test reads the real FSharp.Core and prints the right list if ours differs. I didn't have the build make it, since a build of borzoi has no FSharp.Core at hand.

## It doesn't cover

- **A function that the project declares and FSharp.Core has too,** such as `failwith`, with an `open` of FSharp.Core's namespace after it. `main` has that fault as well.
- **A type in a type position** if the file opens one of FSharp.Core's namespaces again after .NET's: `open System.Collections.Generic`, then `open FSharp.Collections`, then `List<int>`.

## Codex's round 1 on the old branch, `claude/no-fsharp-core-2472`

None of the three findings applies any more: the shortfall, its hover text and the stand-in assemblies are all gone. No test project needed a change, the C# ones included.

## Checks

| check | result |
|---|---|
| strict docs of `borzoi-sema`, with and without features, and of the workspace | pass |
| formatting | passes |
| Clippy, whole workspace, and `borzoi-sema` without features | passes |
| all tests of `borzoi` | 2,118 pass, none fails |
| all tests of `borzoi-sema` | 2,326 pass, none fails |
| all tests of `borzoi-corpus-diff` | 158 pass, none fails |
| `project-corpus-gate.sh resolution` | passes: no wrong answers, and its manifest doesn't move |
| undoing 9 parts, one at a time | a test fails each time |

**On b52bd09,** after round 1, I ran again: the docs, formatting, Clippy, all tests of `borzoi`, the 177 tests of `borzoi-sema` that bear on this, the table of hostile inputs, and the undo checks of the two new parts. The rest is from e142fe1, before round 1.

**Against F#:** `a_dot_after_a_shared_name_agrees_with_fcs` takes each name that .NET's `System.Runtime` and `System.Collections` and a small F# library share with FSharp.Core. After the dot comes each public static name that either side has, with and without the namespace in front, and in both orders of the `open`s. Where we name a library's type, F# does too, and no right answer goes.

**Through the server:** one test asks for hover without FSharp.Core, then lets a restore bring it, and asks the same server again.

**On Fable:** I asked for hover at each of the 128,826 names in those 25 files, with the first version of this commit (`d751159`) and with `main`, both at 6688e48. The 18 are the only answers that differ. I didn't ask again after finding 1, which only changes the answer for an F# type with a `CompiledName`. The 26th file is `WarningCodes.fs`, see below.

**Not run:** the sweeps, the other steps of the gate, and codex. The sema sweeps can't move: only the server switches the rule on.

## Also seen on the way, both on `main`

- **The server panics in debug builds** on hover over a string that has backticks in it, such as the one in Fable's `WarningCodes.fs`. `quotes_are_fenced` in `hover.rs` takes the double backticks around the whole text for F#'s. It's a `debug_assert`, so released builds aren't affected.
- **17 right answers in `FSharp2Fable.Util.fs` went** between ba7d25d and 6688e48. All are names in the arguments of an active pattern, such as `ctx` in `Some(Transform com ctx body) ->`, and two uses that follow. I think that's the intended cost of #1989 and #1847, which withhold a name that may be a pattern's parameter.
