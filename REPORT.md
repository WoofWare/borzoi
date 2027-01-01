# #2212 restart, Codex round 3: one table, one pass

Branch `claude/short-fsharp-opens-withhold-2212`: one commit, `759a4b9`, on
`origin/main` `870379e`. Part of #2212. It is round 3 of the restart; the
parked branch `claude/open-fsharp-namespaces-2212` took 3 rounds.

## What changed, as you laid it out

**The table, built once per env on first use** (`FSharpCoreOpens`):
- It covers each namespace and module FSharp.Core declares under
  `Microsoft.FSharp`, at any depth.
- For each, it lists the simple names an `open` of it brings, each with the
  declarations it stands for.
- Only FSharp.Core's own declarations count, from the one assembly found
  once.
- It is reset with the fold memos.

This answers findings 4 (nested modules), 5 (another library's part of the
namespace) and 7 (a per-type scan of every assembly on each `open`).

**The question for an answer.** Of the short `open`s before it and in scope,
the last one that brings its first written name decides (finding 1). For an
attribute, `XAttribute` counts; so does `X`, unless the answer is itself named
`XAttribute`, since F# reads the suffixed name first (finding 5). The answer
goes unless it is:
1. one of the declarations that `open` gives for the name, or, past the
   first written name, a declaration under one of them. So a value answer
   is checked for membership, not for "something below the path"
   (finding 3);
2. directly under one of the `open`'s own readings (a library's root
   `FSharp.X`);
3. declared in this file after the `open`.

**One thing I added:** where F# reads a type (a `LONG_IDENT_TYPE`, or an
attribute), only the types, modules and namespaces the `open` brings count.
A value of the same name can't change what F# reads there. Without this
filter the generated grid loses 2,832 more right answers and finds no wrong
one.

**The pass** (finding 2):
- The heads of every long identifier come from one walk over the tree.
- The answers are sorted by position.
- One pass goes through the answers beside a stack of the `open`s in scope.
  Blocks nest, so an `open` whose block has ended is on top. For each name
  it also keeps the `open`s that bring it.
- `declared_after` reads a map of items made once. It used to scan every
  item for each answer.

**Scaling** (finding 8): `walk_cost_scaling` now loads FSharp.Core for its
short-`open` shapes and builds the table before counting. The shapes:
- `uses_after_a_short_open`: uses grow, of names the `open` brings and
  names it doesn't;
- `short_opens_in_modules`: short `open`s grow, each with uses after it,
  one module apiece.

I timed them here in a debug build at 512, 1,024 and 2,048 repeats. Both are
linear with the rule and without it: 0.59 s → 1.18 s → 2.32 s and
1.36 s → 2.84 s → 6.43 s.

**Not a shape, and main's own cost:** short `open`s repeated in one block
grow with the square on main, with FSharp.Core loaded and without the rule.
It took 1.2 s → 3.8 s → 13.7 s at 64, 128 and 256. The macOS gate would fail
on it, so it isn't in the test. **Worth an issue.**

## The generated grid: 132 programs, 10,620 uses

`fsharp_core_open_table_grid` is generated from the table, so it has no
hand-written cells.
- Each of its **65 paths** is opened short after `open Rival.P<n>`, a
  generated namespace declaring the same names as classes, attributes and
  (lowercase) values.
- Each name is used once as an expression, once as a type and once as an
  attribute. An `XAttribute` name is also used as `[<X>]`.
- Each program comes alone and with a second short `open` after it.
- Where a path brings `XAttribute`, a second rival namespace holds a class
  `X` and no `XAttribute`.

Each use is compared with FCS, with the rule and without it.

- **Wrong answers with the rule: 0. New answers: 0.**
- Verdicts: 6,528 answered, 3,018 fixed (a wrong answer now gives none),
  708 lost, 366 declined either way.
- The 708 lost are where F# takes the library's class over FSharp.Core's
  name of another kind: a value in an expression position, or a generic type
  written without its arguments.
- Each use is also marked `invalid` where F# reports an error on its line or
  on the `open`s. FCS's uses dump now keeps each error's line for this
  (`FileUses::error_lines`). About a third of the uses are invalid.
  Nothing is wrong in either group.

**The old grid** keeps its cells and gains the findings' shapes:
- finding 1: a later short `open` without the name — `fixed`;
- finding 3: `int` after `open Microsoft.FSharp.Core.Operators.Checked` /
  `open FSharp.Core.Operators` — `fixed`;
- finding 4: `open FSharp.Core.Operators.Checked` after a local `int` —
  `fixed`;
- finding 6: `Shadow.Lender()` beside another library's
  `Microsoft.FSharp.Control.Lender` — `answer`.

In all, 28 cells are `fixed`, and one is `lost` (the later `open Rival`).

**Undoing each part fails a grid:**

| Part undone | Effect |
|---|---|
| last open that brings the name | 1,507 wrong answers |
| `XAttribute` counts for `[<X>]` | 6 wrong answers |
| exact membership | 1,937 wrong answers |
| nested modules in the table | 1 wrong answer, 7,006 lines move |
| FSharp.Core's alone | `Lender` lost |
| type-position filter | 2,832 lines move |

## The figures against main

- **The gate's projects:** 26,729 answers, as on main, with no manifest
  movement.
- **`resolve-corpus`:** 22,894 matches, 0 divergences.
- **`infer-corpus-dump`:** 25,404 / 20,275 commits, exactly main's, with no
  manifest movement.

Size: sema source grows by +589 / −3 lines. That's much more than round 2,
and it's mostly the table (231) and the pass (340 with its docs). The whole
diff is 12,989 lines, mostly the two manifests (the generated grid's has
10,620 lines).

## Checks

On the commit before the last rebase, all passed:

- fmt;
- workspace clippy;
- featureless sema clippy;
- strict rustdoc for the workspace (it failed first on a private link, which
  I fixed, then passed);
- `hostile::`;
- `cargo test -p borzoi-oracle-harness`;
- `cargo test -p borzoi-sema` (2,328 tests);
- sweeps `resolve-corpus`, `infer-corpus-dump`, `attr-resolution` and
  `auto-open-member`;
- `project-corpus-gate.sh resolution`.

After rebasing onto `870379e`, these passed:

- workspace clippy;
- both grids, `root_marker_reads` and `walk_cost_scaling`;
- `resolve-corpus` and `infer-corpus-dump`.

Left to CI: `cargo test -p borzoi`, the other sweeps, the rest of the
project gate, and the macOS scaling test.

## Still open

- Chained short `open`s and `open type`, as on main.
- The four kinds of main's wrong answers from the first report.
- Main's square cost for repeated `open`s in one block.
