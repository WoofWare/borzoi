# #2212 restart, Codex round 2: the sweep after the walk

Branch `claude/short-fsharp-opens-withhold-2212`: one commit, `d266f46`, on
`origin/main` `1d7d33f`. Part of #2212. It is round 2 of the restart; the
parked branch `claude/open-fsharp-namespaces-2212` took 3 rounds.

## What the rule does

- Each short `open` (`open FSharp.X` or `open global.FSharp.X`) notes every
  simple name an `open` of `Microsoft.FSharp.X` brings from FSharp.Core, of
  any kind and with its `[<AutoOpen>]` modules.
- Once the walk is over, an answer becomes `Deferred` if it comes after the
  last such `open` before it, in its block, and its first written name is
  one of those names.

An answer stays when it is:

1. FSharp.Core's declaration from `Microsoft.FSharp.X`;
2. one the `open`'s own readings reach (a library's root `FSharp.X`, which
   F# ranks above FSharp.Core's);
3. a declaration of this file after the `open`.

The walk is exactly main's, so no answer it reads back changes, and the rule
only takes answers away. Entries, prefixes, `open type` and the vetoes are
as on main. This answers all seven round-2 findings by removing the code
they were about. **Chained short opens** (`open FSharp.Core`, then
`open Printf`) **and `open type` stay as on main.**

Size: sema source grows by +270 / −1 lines in 4 files (217 of them code).
Round 1 was +288 in 8 files.

## The grid

`fsharp_root_open_grid` has 201 cells, each resolved with the rule and
without it. Every answer with the rule is the one without it, or none, and
agrees with FCS.

**25 cells gave a wrong answer and now give none:**

- `List` and `List.map` after `open FSharp.Collections`, short and rooted,
  with a library's `Rival` opened first (4 cells);
- `id`, `Ok` as a value, `Ok` in a pattern, `StringFormat` and the
  constructor `Map`, likewise (10 cells);
- `List<int>` after `open System.Collections.Generic` and then the short
  `open` (4 cells, module and namespace), and with the short `open` repeated
  after it (1 cell);
- `Linq` after a `Shadow` library (4 cells);
- `UnderMicrosoftFSharp` `Linq`, where main named another library's
  `Microsoft.FSharp.Control.QueryBuilder` (2 cells).

**One right answer goes:** `open FSharp.Collections`, then `open Rival`, then
`List`. F# takes `List` from `Rival`, the later `open`.

**The undo checks each fail a test:**

- removing the sweep: 27 wrong answers;
- removing exception 2 (the `open`'s own readings): 29 right answers lost.
  My earlier message to you said 22; 29 is right.
- removing exception 3 (declared after the `open`): 1 right answer lost.

## The figures against main

- **The gate's projects:** 26,729 answers (18,485 project, 8,244 assembly),
  as on main, with no manifest movement. No right or wrong answer goes.
- **`resolve-corpus`:** 22,894 matches, 0 divergences, as on main.
- **`infer-corpus-dump`:** 25,404 / 20,275 commits, exactly main's. Round 1
  lost 18 here; none are lost now.
  - Two files' dumps (`ilreflect.fs`, `NicePrint.fs`) change only in a
    decline's reason; their commit counts are unchanged. I checked this by
    comparing the whole dump with the sweep and without it.
  - Their manifest lines are regenerated.

## Checks

On the commit before the last rebase, on `780c355`, all passed:

- fmt;
- workspace clippy;
- featureless sema clippy;
- strict rustdoc, both ways;
- `hostile::`;
- `cargo test -p borzoi-oracle-harness`;
- `cargo test -p borzoi-sema` (2,326 tests);
- sweeps `resolve-corpus`, `infer-corpus-dump`, `attr-resolution` and
  `auto-open-member`;
- `project-corpus-gate.sh resolution`.

After rebasing onto `1d7d33f`, these passed:

- workspace clippy;
- `fsharp_root_open_grid`, `root_marker_reads` and `walk_cost_scaling`;
- `resolve-corpus` and `infer-corpus-dump`.

Left to CI: `cargo test -p borzoi`, the other sweeps, the rest of the
project gate, and the macOS scaling test.

## Still open

main's wrong answers that remain after a chained short `open` or an
`open type`, and the four kinds from the first report: contestant classes,
a project type as a qualifier, project active patterns, and a project
module as a dotted head. `FSharpType` after a short `open` waits on #2519.
