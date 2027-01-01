# Don't take FSharp.Core's `String` for .NET's without FSharp.Core (#2472)

Rules for a project for which we read no FSharp.Core, measured on about 81,900 answers in 25 files of `Fable.Transforms`, each compared with F#:

| rule | wrong answers that go | right answers lost |
|---|---|---|
| the old branch: no library name gets an answer | 18 | about 10,000 |
| no .NET type whose name FSharp.Core has | 18 | 23 |
| **this commit:** the same, but only before a dot, and only if the type lacks the name after it | **18** | **0** |

**The commit:** `df15406` on `claude/no-fsharp-core-names-2472`, on top of `main` at 8147280. It replaces `claude/no-fsharp-core-2472`, which shouldn't land.

## PR text

TITLE: Don't take FSharp.Core's `String` for .NET's without FSharp.Core (#2472)

```fsharp
open System
let f (xs: string list) = xs |> String.concat ", "     // we said System.String
```

This `String` is a module of FSharp.Core, since F# looks for modules first before a dot. We took it for .NET's `System.String` in a project for which we read no FSharp.Core: one that gets it through a `<Reference>`, or whose package folder holds FSharp.Core's directory without the DLL. F#'s compiler still has one there.

Now a library's type gets no answer if it's the first name of a path, it lacks the name after the dot, and FSharp.Core may have a type or a module of its name. Hover says that we could read no FSharp.Core, that it may have a module or a type of this name, and how to get it back. If a project reference isn't built or couldn't be read either, hover names that too, since it may add the missing name as an extension.

**18 wrong answers go, and no right one.** We asked for hover at each of the 129,807 names in the 26 files of `Fable.Transforms`, which gets its FSharp.Core through a `<Reference>`, with and without the change, and compared with F#'s own answers. Only those 18 differ, and F# takes FSharp.Core's `String` in all of them. Names like `String.IsNullOrEmpty` and `Task<int>` keep their answers.

| rule | wrong answers that go | right answers lost |
|---|---|---|
| no library name gets an answer | 18 | about 10,000 |
| no .NET type whose name FSharp.Core has | 18 | 23 |
| **this change:** the same, but only before a dot, and only if the type lacks the name after it | **18** | **0** |

The names of FSharp.Core are a fixed list, and a test compares it with the real DLL of version 11. A project's own can be older and lack some of them. That only costs an answer.

**It doesn't cover** a function that the project declares and FSharp.Core has too, such as `failwith`, with an `open` of FSharp.Core's namespace after it. We still take the project's there, and F# takes FSharp.Core's.

## Codex's round 4

**The finding:** hover said that the project's FSharp.Core has the name, but our list is from version 11. It now says what we know: "The analyzer could read no `FSharp.Core` for this project. It may have a module or a type of this name, which F# would try first." How to get it back stays, and it says nothing about the name after the dot any more. It says "of this name" and not the name itself, because these texts are fixed ones.

**`generator_metrics.txt`:** it doesn't move, as `NoFsharpCore` is a reason for hover and not a `DeclineCause`. I ran the command that regenerates it, and it changed nothing. All tests of `borzoi-corpus-diff` pass, 190 of them, those with F# included.

## Codex's round 3

**The finding:** an env built from types alone has no list of its assemblies, so it counted as having no FSharp.Core even with FSharp.Core's types in it. It now looks at the types' own assemblies then, as `unique_assembly_key_for_name` does. `types_alone_say_whether_there_is_an_fsharp_core` tries both. The server always has the list, so nothing changes for it, and the numbers from Fable stand.

## Codex's round 2

| finding | now |
|---|---|
| 1. the grid only asked whether an answer was FSharp.Core's | it compares the very declaration (`assembly_answer_agrees`), and wants at least four graded answers from the renamed library |
| 2. a reference that couldn't be read went unmentioned | hover has FSharp.Core's explanation first, and then a note for each of the two: not read, with the pointer to the log, and not built. One test asks the server with each kind and with both |

## Codex's round 1

| finding | now |
|---|---|
| 1. the compiled name was looked up | the source name is. The grid against F# has a type called `String` in source alone and one called `Array` in metadata alone, and both orders of the `open`s. Before the fix, both directions failed |
| 2. hover named only the missing FSharp.Core | it names an unbuilt project reference as well. A test through the server has both causes |
| 3. a row in `boundaries.tsv` | added |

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
| all tests of `borzoi-corpus-diff` | 190 pass, none fails |
| all eight steps of `project-corpus-gate.sh` | pass, and no manifest moves |
| undoing 11 parts, one at a time | a test fails each time |

**On 8147280,** after round 4, I ran formatting, Clippy, the docs, the tests that this change adds or touches, those of `assembly_env`, and the whole gate.

**On 870379e,** after round 3, I ran formatting, Clippy, the docs, the tests that this change adds or touches, and those of `assembly_env`.

**On 70531a8,** after round 2, I ran again: the docs, formatting, Clippy, all tests of `borzoi`, the tests of `borzoi-sema` that bear on this, and the undo checks of the two new notes. With the renamed library left out of what we read, the grid fails as well. The rest is from e142fe1 and b52bd09.

**Against F#:** `a_dot_after_a_shared_name_agrees_with_fcs` takes each name that .NET's `System.Runtime` and `System.Collections` and a small F# library share with FSharp.Core. After the dot comes each public static name that either side has, with and without the namespace in front, and in both orders of the `open`s. Where we name a library's type, F# does too, and no right answer goes.

**Through the server:** one test asks for hover without FSharp.Core, then lets a restore bring it, and asks the same server again.

**On Fable:** I asked for hover at each of the 129,807 names in all 26 files, with this version and with `main`, both at 70531a8. The 18 are the only answers that differ. Two files were asked with servers built without debug assertions, as released ones are: see below. The first two rows of the tables are from an earlier measurement, without `WarningCodes.fs`.

**Not run:** the sweeps, and codex. All tests of `borzoi` ran on 70531a8, after round 2. The sema sweeps can't move: only the server switches the rule on.

## Also seen on the way, both on `main`

- **The server panics in debug builds** on hover over a string that has a backtick in it. The text of an issue for it is at the end.
- **17 right answers in `FSharp2Fable.Util.fs` went** between ba7d25d and 6688e48. All are names in the arguments of an active pattern, such as `ctx` in `Some(Transform com ctx body) ->`, and two uses that follow. I think that's the intended cost of #1989 and #1847, which withhold a name that may be a pattern's parameter.

## The issue for the debug panic, ready to file

I haven't filed it, as my brief says that I don't open issues. The coordinator said that it files it. I found none that names `quotes_are_fenced`.

**Title:** lsp: a debug server panics on hover over a string with a backtick in it

> Hover over this string stops a server that's built with debug assertions:
>
> ```fsharp
> let name = "System.Nullable`1"
> ```
>
> `make_hover` in `crates/lsp/src/handlers/hover.rs` asserts that no line of a hover has F#'s double backticks outside a code span (`quotes_are_fenced`). The signature here is ``` ``"System.Nullable`1"`` ``` with its kind after it. That is a correct code span: Markdown needs two backticks around a text that has one in it. But the check takes every line with two backticks in a row for wrong unless it has three.
>
> Released builds aren't affected, as it's a `debug_assert`.
>
> Found on Fable's own source: `Transforms.Util.fs` and `Global/WarningCodes.fs` each stop the server.
>
> **Done when** hover over such a string works in a debug build, and the check still fails for F#'s double backticks outside a code span.
