# #2473, Codex round 4: each head worked out once per file

Branch `claude/own-modules-that-open-themselves-2473`: one commit, `6e9944d`, on
`origin/main` `780c355`.

## What changed for round 4

1. **`lends` went through every declaration of the head for each dotted name
   (P2).** The resolver keeps a table per file (`lent_answers`), filled on a
   head's first use. An entry says the head isn't lent, may hold any name, or
   may hold one set of names.
   - Each entry is worked out by `LentModules::lent`: every declaration of the
     head whose lender may open itself (`may_auto_open_spelled`), merged.
   - After that, a dotted name costs one look into the table and one set
     lookup.
   - The raw facts are as before.
2. **`lender.clone()` copied the lender's attributes for every child (P2).**
   A lender's spellings are held once, as an `Arc<[String]>` shared by its
   modules.
3. **The scaling test.** `walk_cost_scaling` now grows each part by itself:
   - `lenders`;
   - `lent_modules` (modules in one lender);
   - `attributed_modules_in_a_lent_one`;
   - `attributes_on_a_lender`;
   - `names_in_a_lent_module`;
   - `uses_of_one_lent_head`.

   And these pairs, where the two parts can be written side by side in one
   repeated unit:
   - `lenders_and_uses_of_one_head` (Codex's case);
   - `dotted_names_through_lent_modules` (lenders and uses of each head);
   - `lent_modules_and_uses_of_one`;
   - `lent_modules_and_uses_of_each`.

   The other pairs (attributes, attributed modules or names in one module,
   each with uses) can't be written as one flat repeat, because the uses must
   sit outside the module the other part grows inside. They aren't covered.
   `every_shape_parses_without_errors` holds all of them to parsing cleanly.
   - **Timing.** The test counts instructions on macOS only, so I timed every
     new shape here (debug build, 1,024 → 8,192 repeats):
     - ratios 7.4–8.2, so linear;
     - the slowest, `dotted_names_through_lent_modules`, took 1.6 s → 12.8 s;
     - `lenders_and_uses_of_one_head` took 1.5 s → 12.1 s.
   - **Honest caveat.** Round 3's code also took 1.53 s → 12.27 s on
     `lenders_and_uses_of_one_head`. At these sizes the per-use scan is cheap
     beside the rest of the walk, so these shapes don't show the quadratic
     term Codex measured (1,600 declarations each with many attributed
     modules). The table removes that term by construction. Memory isn't
     measured for the flat shapes.

## Cost in answers, against today's main (asked for again)

- **The gate's projects (pinned project corpus):** 26,729 answers (18,485
  project, 8,244 assembly), exactly main's, with no manifest movement. **No
  right and no wrong answer goes.**
- **`resolve-corpus`:** 22,894 matches, main's.
- **`infer-corpus-dump`:** 25,404 / 20,275, main's.
- **Other people's projects:** I have none here. FsToolkit.ErrorHandling and
  the others are with the session the coordinator named.

## Checks

On the round's commit (on `6688e48`), all passed:

- fmt;
- workspace clippy;
- featureless sema clippy;
- strict rustdoc for sema, both ways;
- `hostile::`;
- `cargo test -p borzoi-oracle-harness`;
- `cargo test -p borzoi-sema` (2,328 tests);
- sweeps `resolve-corpus`, `infer-corpus-dump`, `attr-resolution` and
  `auto-open-member`;
- `project-corpus-gate.sh resolution`.

After rebasing onto `780c355`, passed:

- workspace clippy;
- the groups this change moves (81 passed);
- `resolve-corpus` and `infer-corpus-dump`.

Left to CI: the full sema and lsp tests on the final commit, the other
sweeps, the rest of the project gate, and the macOS scaling test.

## As before

- scope and the order of opens are ignored;
- only the next name is checked;
- the easy certain case isn't done;
- patterns are untouched.
