# #2473 restart, round 1: each file decides once

Branch `claude/modules-that-open-themselves-per-file-2473`: one commit,
`42170b8`, on `origin/main` `8147280`. This restarts
`claude/own-modules-that-open-themselves-2473`, which took five Codex
rounds. It follows the design review's verdict
(`claude/cloud-notes-2473-own-modules`).

## The design

- **Each file decides once, in its prescan,** which of its modules may open
  themselves:
  - an attribute spelled `AutoOpen`, or any attribute where this file or an
    earlier one makes spellings untrusted (an alias of `AutoOpen`);
  - in a signature, any attribute, as the walk already treats them.

  It publishes `head → Any | Names(set)`. Nothing about attributes is kept.
- **The project merges** the files' tables into `ProjectItems`, one table
  extended file by file. A dotted name asks this file's table, then the
  project's: two map lookups and a set lookup. Nothing is copied into a
  file, and there is no per-head cache.
- **A module or type with an attribute inside a lent module no longer
  makes it "any name",** because F# doesn't look in there. So `Array.length` is
  now answered in `OpensItself` and the `AutoOpen/*` attribute cells, as
  FCS answers it. Those are must-answer cells now.
- **A file that doesn't parse lends `Any`** under each of its heads. That
  covers a recovery record listing errors, no record at all (`Unretained`),
  or an ERROR node or token over text in the tree.
- **Kept from the old branch:** the three lookup checks, collecting from
  signature syntax, `lent_by`'s direct-child collectors, `let_decl_names`
  and `type_case_names`.
- **Size:** sema source grows by +321 / −48 lines. The old branch was +381
  added.

## Tests

- **Both FCS grids, as they were.** Every moved line is `Array.length` going
  from decline to answer (7 cells), and each agrees with FCS. Names are still
  compared with FCS for every lent module.
- **`a_broken_lender_lends_any_name`:** a lender file that parses lends
  `{map}`, and `Array.length` answers. Broken, it lends any name and
  `Array.length` declines, both with the parse's record and without it.
- **`lent_module_scaling`** replaces the ten hand-written shapes. It
  generates projects from 8 counts:
  - lenders;
  - attributes on each;
  - wrapper modules around each;
  - lent modules in each;
  - names in each lent module;
  - attributed modules in each lent module;
  - uses in each later file;
  - later files.

  Each count and each pair (36 sets) grows eightfold. The test then
  requires the cost *past a twin whose lenders lend other names* to grow no
  more than the source's larger part (the lenders' file, or the files of
  uses). It measures allocations and retained bytes everywhere, and
  instructions on macOS. A test also checks that its uses reach the check.
  - **Run against the old branch's code, it fails on 19 measures,** among
    them `names+files` (round 5's copied names: 95 → 34,419 allocations past
    the twin) and `lenders` (95 → 10,175).
  - Round 5's other finding (attributes judged again per first name)
    doesn't allocate, so only the macOS instruction count can see it.
- **Undo checks:**

  | Part undone | Effect |
  |---|---|
  | the broken flag | the broken test fails |
  | the trust rule | 8 wrong answers |
  | the file's own table | 19 wrong answers |
  | the project's table | 44 wrong answers |
  | the tree scan | the unretained case fails |

## Cost in answers, against main

- **The gate's projects:** 26,729, with no manifest movement.
- **`resolve-corpus`:** 22,894 matches.
- **`infer-corpus-dump`:** 25,404 / 20,275, main's.

So no right or wrong answer goes. The old branch's cells move as on it:
in `dotted_head_order_grid` and `tier_order_diff`, 32 wrong answers go and
4 right ones, as before.

## The fresh reviewer (code and issue only)

It found no wrong answer this change creates, and judged the cost linear.
It raised two things:

1. **Damage was detected by ERROR nodes only,** while the parser mostly
   leaves ERROR *tokens*. Fixed as above: the check now keys on the recovery
   record, and on any ERROR element over text. Clean trees hold zero-width
   ERROR tokens, so those don't count.
2. **Main's own gap, left alone:** answers from the project's own modules
   never ask the table. The cases are:
   - a module path through the enclosing namespace (`namespace N` with
     `N.Result` and an opened `M.Shims.Result`);
   - a module abbreviation of such a head;
   - an in-file enum case or static member under a lent head.

   FCS takes the lent module, newest first. **Worth an issue.**

## Checks

On the commit before the last rebase, all passed:

- fmt;
- workspace clippy;
- featureless sema clippy;
- strict rustdoc, both ways;
- `hostile::`;
- `cargo test -p borzoi-oracle-harness`;
- `cargo test -p borzoi-sema` (2,335 tests);
- sweeps `resolve-corpus`, `infer-corpus-dump`, `attr-resolution` and
  `auto-open-member`;
- `project-corpus-gate.sh resolution`.

After rebasing onto `8147280`, these passed:

- workspace clippy;
- the four affected groups;
- `resolve-corpus` and `infer-corpus-dump`.

Left to CI: `cargo test -p borzoi`, the other sweeps, the rest of the
project gate, and the macOS instruction counts.
