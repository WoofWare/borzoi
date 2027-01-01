# Don't take FSharp.Core's `String` for .NET's without FSharp.Core (#2472)

Rules for a project for which we read no FSharp.Core, measured on about 81,900 answers in 25 files of `Fable.Transforms`, each compared with F#:

| rule | wrong answers that go | right answers lost |
|---|---|---|
| the old branch: no library name gets an answer | 18 | about 10,000 |
| no .NET type whose name FSharp.Core has | 18 | 23 |
| **this commit:** the same, but only before a dot, and only if the type lacks the name after it | **18** | **0** |

**The commit:** `d751159` on `claude/no-fsharp-core-names-2472`, on top of `main` at e142fe1. It replaces `claude/no-fsharp-core-2472`, which shouldn't land.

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

## Codex's round 1 on the old branch

None of the three findings applies any more: the shortfall, its hover text and the stand-in assemblies are all gone. No test project needed a change, the C# ones included.

## Checks

| check | result |
|---|---|
| strict docs of `borzoi-sema`, with and without features, and of the workspace | pass |
| formatting | passes |
| Clippy, whole workspace, and `borzoi-sema` without features | passes |
| all tests of `borzoi` | 2,113 pass, none fails |
| all tests of `borzoi-sema` | 2,326 pass, none fails |
| all tests of `borzoi-corpus-diff` | 158 pass, none fails |
| `project-corpus-gate.sh resolution` | passes: no wrong answers, and its manifest doesn't move |
| undoing 8 parts, one at a time | a test fails each time |

**Against F#:** `a_dot_after_a_shared_name_agrees_with_fcs` takes each name that .NET's `System.Runtime` and `System.Collections` share with FSharp.Core, and after the dot each public static name that either has, with and without the namespace in front. Where we name .NET's type, F# does too, and no right answer goes.

**Through the server:** one test asks for hover without FSharp.Core, then lets a restore bring it, and asks the same server again.

**On Fable:** I asked for hover at each of the 128,826 names in those 25 files, with this commit and with `main`, both at 6688e48. The 18 are the only answers that differ. The 26th file is `WarningCodes.fs`, see below.

**Not run:** the sweeps, the other steps of the gate, and codex. The sema sweeps can't move: only the server switches the rule on.

## Also seen on the way, both on `main`

- **The server panics in debug builds** on hover over a string that has backticks in it, such as the one in Fable's `WarningCodes.fs`. `quotes_are_fenced` in `hover.rs` takes the double backticks around the whole text for F#'s. It's a `debug_assert`, so released builds aren't affected.
- **17 right answers in `FSharp2Fable.Util.fs` went** between ba7d25d and 6688e48. All are names in the arguments of an active pattern, such as `ctx` in `Some(Transform com ctx body) ->`, and two uses that follow. I think that's the intended cost of #1989 and #1847, which withhold a name that may be a pattern's parameter.
