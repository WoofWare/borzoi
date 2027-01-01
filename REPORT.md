# #2212 restart: parked after Codex round 4

Branch `claude/short-fsharp-opens-withhold-2212`, `759a4b9` on `870379e`.
It is parked as it stands, at the coordinator's request. Round 4 found that
a dotted name's record covers its whole path. So with `open FSharp.Collections`
alone, `List.map`, `Map.ofList` and `Seq.sum` lose their right answers: the
sweep judges the whole path's record by its first name. That round's other
three findings are about work and memory. The parked branch before the
restart, `claude/open-fsharp-namespaces-2212`, took 3 rounds.

## What can be used again

**`FSharpCoreOpens`** (`crates/sema/src/assembly_env.rs`) is a table built
once per env, on first use, and reset with the fold memos.
- It covers every namespace and module FSharp.Core declares under
  `Microsoft.FSharp`, at any depth, keyed by dotted path. Modules also come
  under their `Module`-less name.
- For each, it lists the simple names an `open` of it brings, each with its
  declarations (`CoreDecl`): an entity, a member, a union case, or a
  namespace under it.
- The names are those of its types and modules, the namespaces right under
  it, the fold surface's entries (with `Opaque` targets listed with no
  declaration), and those of its `[<AutoOpen>]` modules, recursively.
- Only FSharp.Core's public declarations count, from the one assembly
  named FSharp.Core; with two, the table is empty.
- `fsharp_core_open_table()` (test-support) lists it.

**`fsharp_core_open_table_grid`** is generated from that table: 65 paths,
132 programs, 10,620 uses. Each path is opened short after `open
Rival.P<n>`, a generated namespace of classes, attributes and values of the
same names (`tests/fixtures/fsharp_core_rivals_env`, whose `Generated*.fs`
are written by the test). Each name is used as an expression, a type and an
attribute, and `[<X>]` for an `XAttribute`. Each program comes alone and
before a second short `open`. Every use is held to FCS with the rule and
without it (`AssemblyEnv::without_withheld_fsharp_opens`), and each use is
marked invalid where FCS reports an error on its line (`FileUses::error_lines`).

To run it:

```
cargo test -p borzoi-sema --test all -- fsharp_core_open_table_grid:: fsharp_root_open_grid::
```

**`fsharp_root_open_grid`** holds the hand-written cells: 205 of them,
including the findings' shapes.

## Cells that need care

- **Attributes.** F# reads `[<X>]` as `XAttribute` first, and as `X` only
  where that finds nothing. Where F# reads a type, only types, modules and
  namespaces of the `open` count. Without this, 2,832 right answers are lost.
- **`Checked`.**
  - `open Microsoft.FSharp.Core.Operators.Checked` then
    `open FSharp.Core.Operators`: `int` is `Operators.int`.
  - `open FSharp.Core.Operators.Checked` after a local `int`: it is
    `Checked.int`. So the table must reach nested modules.
  - A value answer must be exactly the `open`'s declaration, not something
    under its path.
- **A library's own root `FSharp.X`.** It is read by the `open` itself, and
  F# ranks it above FSharp.Core's: 29 right answers depend on this.
- **Another library's part of `Microsoft.FSharp.X`.** The short `open`
  doesn't reach it (`Shadow.Lender` stands).
- **A later short `open` that lacks the name** doesn't end the earlier one's
  hold (`LaterShortOpen`).
- **Chained short opens** (`open FSharp.Core`, then `open Printf`) and
  **`open type`** were left as on main.
- **Main's own cost.** Short `open`s repeated in one block cost main's walk
  their square once FSharp.Core is loaded (1.2 s → 3.8 s → 13.7 s at 64, 128
  and 256 repeats). That's worth an issue.

## The idea for next time (the coordinator's)

`signature-opens` (#2467) gives the resolver a barrier that knows which
names it hides: an earlier name asks each barrier raised since whether it
has that name. A short `open FSharp.X` is such a barrier, whose list is
`FSharpCoreOpens.names("Microsoft.FSharp.X")`. So:
- there's no sweep, no first written name and no second pass;
- `List.map` isn't touched, as its `List` is found as it is today.

The grid above is the test. Once #2467 is on main, this is a small change.
