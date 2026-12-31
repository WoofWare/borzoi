# #2212, restart: withhold what `open FSharp.X` would change (part of #2212)

Branch `claude/short-fsharp-opens-withhold-2212`: one commit, `7a7a47e`, on
`origin/main` `ee4d067`.

This restarts `claude/parked-open-fsharp-namespaces-2212`, which reached Codex
round 3. The design review is on `claude/cloud-notes-2212`. This is round 1
of the restart.

## What it claims

`open FSharp.X` (and `global.FSharp.X`) still reads nothing. Where
FSharp.Core's `Microsoft.FSharp.X` has the name, today's answer stands only if
it is that same declaration; otherwise there is no answer.

- **Bare names.** At the `open`, each name in the module's or namespace's fold
  surface that now answers another declaration gets a declined entry.
- **Dotted paths and types.** A withheld reading of `Microsoft.FSharp.X` is
  pushed, and the walk keeps its answer only where that reading gives the same
  one, or none.
- **Types nested in an opened module** (the reviewer's open point: `Printf`'s
  `StringFormat`). The type walk's veto at a withheld prefix asks whether the
  module holds a public type of the head's name; if so, the head declines.
- **Chains.** A later short `open` under a withheld one (`open FSharp.Core` then
  `open Printf`) is withheld the same way.

The prototype from the review was the start. I added:

- the nested-type veto;
- a test-support switch, `AssemblyEnv::without_withheld_fsharp_opens`, to
  compare with and without the rule;
- the grid's restructure, and docs.

Gone, against the parked branch: the namespace table, the off-root and
internals scans, the project flags, the lookup's cache and its counter.

## How I know

- **`fsharp_root_open_grid`**: 188 cells. Each is resolved with the rule and
  without it.
  - Every answer with the rule must be the one without it, or none.
  - Every answer must agree with FCS.
  - Each cell's verdict is pinned as `answer`, `decline`, `fixed` (a wrong
    answer taken away) or `lost` (a right one).
  - New dimension: a library namespace `Rival`, opened first, with a type
    `List`, a module `List`, a value `id`, a union case `Ok`, an active
    pattern `KeyValue`, and a type `StringFormat`. Each is named again after
    `open FSharp.Collections`, `FSharp.Core.Operators`, `FSharp.Core` or
    `FSharp.Core.Printf`, in all three spellings.
  - **18 cells `fixed`, 0 `lost`.** The fixed ones:
    - `List<int>` after `System.Collections.Generic`;
    - `QueryBuilder` after the fixture's `Shadow`;
    - `Rival`'s `List`, `List.map`, `id`, `Ok` and `StringFormat`.
  - `KeyValue` already declines on main.
- **Undoing each part** (each fails the grid with wrong answers):
  - the bare-name declines: `id` and `Ok`;
  - the comparison in the walk: 16 failures (`List`, `QueryBuilder`, …);
  - the nested-type veto: `StringFormat`.

## Cost on the corpora (against main)

- `resolve-corpus`: 22,894 matches, as on main. No resolution answer lost.
- Pinned project corpus: 26,729 answers, as on main, with no manifest
  movement.
- `infer-corpus-dump`: 25,386 / 20,266 commits against main's 25,404 / 20,275.
  That is 18 single-file and 9 directory commits, in 8 files:
  - 6 open `FSharp.Core.Printf`;
  - one opens `FSharp.Quotations.Patterns`;
  - one opens `FSharp.Core.CompilerServices.StateMachineHelpers`.

  Names like `sprintf` that F# reads from those modules (main names
  `ExtraTopLevelOperators.sprintf`, another declaration) now decline. No
  count rose. The manifest is regenerated in the commit.

## The subagent

A fresh subagent got the issue and the code and tried to break it, probing
with fsc. It found no wrong answer the change creates, and no right answer it
loses. It found four kinds of wrong answer that main already gives and that
the change leaves alone, all in names the short `open` takes over. The full
spelling gets the first three right.

1. **A FSharp.Core class or abbreviation over a bare name.** For example
   `let Map …` then `open FSharp.Collections` then `Map [ … ]`; also
   `ResizeArray` and `MailboxProcessor`. A class is a contestant name, not a
   fold entry, and `value_slot` reads `assembly_open_prefixes`, which the
   withheld open doesn't fill.
2. **A project type as a qualifier.** `type Async = static member Sleep`, then
   `open FSharp.Control`, then `Async.Sleep`. Also the pattern `Result.Ok`
   against a project `Result`. `lexical_type_is_latest` reads
   `assembly_open_prefixes` too.
3. **A project active pattern** (`(|Ok|_|)`, `(|Call|_|)`) after
   `open FSharp.Core` or `open FSharp.Quotations.Patterns`. `lookup_entry`
   skips pattern-only entries.
4. **A project module as a dotted head.** `module List = let map …`, then
   `open FSharp.Collections`, then `List.map`. The qualified-value branch never
   looks at assembly readings. It is probably wrong with the full spelling too.

The common cause of 1–3: the withheld open fills `scope.imports` only, not
`assembly_open_prefixes`/`explicit_open_prefixes`, the surface's
`contestant_names`, or pattern-only entries. I left them for a decision: each
is a decline that main doesn't make today, so each would cost answers to be
measured.

## Checks

On the commit before the last rebase (on `26fa99d`), passed:

- fmt;
- workspace clippy;
- featureless sema clippy;
- strict rustdoc for sema, both ways;
- `hostile::`;
- `cargo test -p borzoi-oracle-harness`;
- `cargo test -p borzoi-sema` (2,322 tests);
- sweeps `resolve-corpus`, `attr-resolution` and `auto-open-member`;
- `project-corpus-gate.sh resolution`.

`infer-corpus-dump` moved as above, and was regenerated.

After rebasing onto `ee4d067` (#2188, a sema change), passed:

- fmt and workspace clippy;
- the grid;
- `resolve-corpus` and `infer-corpus-dump`.

Left to CI: the full sema and lsp tests on the final commit, the other
sweeps, and the rest of the project gate.

## Round counts

- Parked branch: 3 Codex rounds.
- Restart: none yet. Codex isn't run from here.
