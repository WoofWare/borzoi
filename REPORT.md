# #2473, Codex round 3: one judge of attributes

Branch `claude/own-modules-that-open-themselves-2473`: one commit, `e64baae`, on
`origin/main` `6688e48`.

## What changed for round 3

- **Findings 1 and 2: one judge.** The pre-scan no longer decides whether an
  attribute opens anything. For each module declared directly in a module
  with attributes, it records:
  - the lender's attribute spellings as written (`attribute_spellings`);
  - what the module holds: its names, plus the spellings of each module and
    type in it that has attributes.

  At lookup, the resolver asks `may_auto_open`'s own rule (factored as
  `may_auto_open_spelled`) of those spellings. It asks for the lender, and
  for the attributed things inside. Only one that may open itself makes the
  lent module hold any name.
  - So `[<AO>]`, an alias, now lends.
  - A `[<RequireQualifiedAccess>] module Extras` inside costs nothing.
  - Nothing else in the change looks at attributes.
- **Finding 3: the property.** The names property now requires every lent
  module to be found for each lender that lends, and none for `NotAutoOpen`.
- **The attribute dimension.** A new test, `every_attribute_cell_agrees_with_fcs`,
  crosses the attribute on the lender and on `Extras` (a module in the lent
  `Array`, declaring `length`): none, `AutoOpen`, `[<AO>]` with
  `type AO = AutoOpenAttribute` in the project, and `RequireQualifiedAccess`.
  It probes `Array.map` (which the lent `Array` declares) and `Array.length`
  (which it doesn't). That is 32 cells, all agreeing with FCS.
  - Where neither attribute can open, both must be answered.
  - With `AutoOpen` on the lender and `RequireQualifiedAccess` on `Extras`,
    `Array.length` must be answered.
  - A declared alias makes every written attribute name untrusted, so the
    alias is declared only in the cells that write it, and those cells only
    must not be wrong.
- **Not covered:** "an alias that wasn't decoded" (a library's alias whose
  signature we couldn't read). I have no fixture that produces one. The
  project alias exercises the same rule (`attribute_spellings_trusted`).

## Undoing each part

- Judging nested attributes by "has any attribute": `AutoOpen/RequireQualifiedAccess/Array.length`
  must answer, and doesn't.
- Judging the lender by the spelling `AutoOpen` alone: 4 wrong answers
  (`Alias/*/Array.map` names FSharp.Core's; F# names the project's).

## Cost on real projects, against today's main

In the pinned project corpus (the gate's projects): **no right answer and no
wrong answer goes**. It answers 26,729 uses (18,485 project, 8,244
assembly), exactly as main does, with no manifest movement.

In the compiler-repository corpus, `resolve-corpus` has 22,894 matches and
`infer-corpus-dump` 25,404 / 20,275 commits, both main's figures with main's
manifests.

I have no other projects here. FsToolkit.ErrorHandling and the other-authors
projects are with the session the coordinator named.

## Checks

On the round's commit (on `ee4d067`), passed:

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

After rebasing onto `6688e48`, passed:

- fmt and workspace clippy;
- the groups this change moves (81 passed);
- `resolve-corpus` and `infer-corpus-dump`.

Left to CI: the full sema and lsp tests on the final commit, the other
sweeps, and the rest of the project gate.

## As before

- scope and the order of opens are ignored;
- only the next name is checked;
- the easy certain case isn't done;
- patterns are untouched.
