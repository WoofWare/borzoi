# #2212 restart, Codex round 1: each path once, FSharp.Core only, `open type`

Branch `claude/short-fsharp-opens-withhold-2212`: one commit, `b8eb27e`, on
`origin/main` `6688e48`. Part of #2212. Round 1 of the restart; the parked
branch took 3 rounds.

## What changed for round 1

1. **Each withheld path is held once (P1).**
   - The bases an `open` is read under are distinct.
   - A withheld reading is pushed only if no withheld reading of that path is
     already in scope. It never answers, so its order doesn't matter.
   - With finding 3, a base is FSharp.Core's alone, so the set is bounded by
     its namespaces.
   - `walk_cost_scaling` gains `short_fsharp_opens`, which repeats
     `open FSharp.Quotations` / `open Patterns`. That test counts instructions
     on macOS only, and I didn't time it here.
2. **`open type` (P2).** `opened_type_target` keeps its type where a withheld
   reading names that same type (FSharp.Core's), and declines otherwise. It
   no longer goes opaque. A new cell,
   `open FSharp.Core` / `open type CompilationRepresentationFlags` /
   `ModuleSuffix`, answers as FCS does.
3. **Only FSharp.Core (P2).** Every withheld comparison counts FSharp.Core's
   declarations alone:
   - the bare-name surfaces: only modules and entries from FSharp.Core;
   - the walk's held answer: every resolution it names must be FSharp.Core's
     (a small `WalkAnswer` trait over the walk's two answer types);
   - the `open type` check.

   Another library's declaration under `Microsoft.FSharp.X` takes nothing
   away.
   - **A first attempt** skipped the whole `open` where another reference
     declared under the path. The grid showed that leaves a wrong answer `main`
     gives. FSharp.Core's implicit open of `Microsoft.FSharp.Control` reads
     every library's part of the path, so after `open FSharp.Linq` main named
     another library's `Microsoft.FSharp.Control.QueryBuilder`. So the filter
     is per declaration instead.

## How I know

- **`fsharp_root_open_grid`**: 192 cells, with the rule and without it. Every
  answer with the rule is the one without it, or none, and agrees with FCS.
  **20 `fixed`, 0 `lost`.** New cells:
  - `UnderMicrosoftFSharp/QueryBuilder`: `open Shadow`, then
    `open FSharp.Control`, beside another library's
    `Microsoft.FSharp.Control.QueryBuilder`. The earlier open's
    `Shadow.QueryBuilder` stands (FCS agrees).
  - `UnderMicrosoftFSharp/RootOnly` and `Helpers.value`: names that library
    also declares under `Microsoft.FSharp.Control`. The root ones stand.
  - `OpenType/CompilationRepresentationFlags`: answers.
  - The `UnderMicrosoftFSharp/Linq` cells now decline, where main names that
    other library's `Control.QueryBuilder` (`fixed`).
- **Undoing the FSharp.Core filter in the walk:**
  `UnderMicrosoftFSharp/QueryBuilder` becomes `lost`.
- The earlier undo checks (bare names, the walk's comparison, the nested-type
  veto) are as in the first report.

## The figures against main (asked for again)

- **The gate's projects (pinned project corpus):** 26,729 answers
  (18,485 project, 8,244 assembly), exactly main's, with no manifest movement.
  **No right or wrong answer goes.**
- **`resolve-corpus`:** 22,894 matches, 0 divergences, main's figure with
  main's manifest. **No answer goes.**
- **`infer-corpus-dump`:** 25,386 / 20,266 commits against main's 25,404 /
  20,275. So 18 single-file and 9 directory commits go, in 8 files:
  - 6 open `FSharp.Core.Printf`;
  - 1 opens `FSharp.Quotations.Patterns`;
  - 1 opens `FSharp.Core.CompilerServices.StateMachineHelpers`.

  The names they rest on, such as `sprintf`, are ones F# reads from the
  opened module, and main names another declaration
  (`ExtraTopLevelOperators.sprintf`). They are commits built on a wrong
  name; their inferred types may well be right. Unchanged from the first
  report.

## Checks

On `b8eb27e` (on `6688e48`, the newest main), all passed:

- fmt;
- workspace clippy;
- featureless sema clippy;
- strict rustdoc for sema, both ways;
- `hostile::`;
- `cargo test -p borzoi-oracle-harness`;
- `cargo test -p borzoi-sema` (2,326 tests);
- sweeps `resolve-corpus`, `infer-corpus-dump`, `attr-resolution` and
  `auto-open-member`;
- `project-corpus-gate.sh resolution`.

Left to CI: `cargo test -p borzoi`, the other sweeps, the rest of the project
gate, and the macOS scaling test.

## Still open, from the first report

main's wrong answers that the rule leaves alone, in names the short `open`
takes over:

1. a FSharp.Core class or abbreviation over a bare name (`Map`,
   `ResizeArray`);
2. a project type as a qualifier (`Async.Sleep`, the pattern `Result.Ok`);
3. a project active pattern;
4. a project module as a dotted head (`List.map`).

Closing 1–3 means declining where main answers today, so each would need its
cost measured.
