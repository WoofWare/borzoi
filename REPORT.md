# #2473, Codex round 1: decline only where the lent module may hold the next name

Branch `claude/own-modules-that-open-themselves-2473`: one commit, `88db1b8`, on
`origin/main` `ba7d25d`.

## What changed for round 1

- **Names, not just modules.** Each file's syntax, signature or implementation,
  now records each lent module by name. A lent module is one declared directly
  in a module that may open itself. For each, it records the names declared
  directly in it, in every file that declares it:
  - `let`s and `val`s, with an active pattern's cases;
  - types and their union cases;
  - exceptions, modules, module abbreviations and `extern`s.

  A lent module that holds something with an attribute that may open itself,
  or that didn't parse, may hold any name. `A.b…` declines only if a lent `A`
  may hold `b`. So a project's own `module List = let foo …` costs only
  `List.foo`, not `List.map`.
- **Finding 1 (side-by-side modules).** The scan goes top-down: each module
  that may lend is asked about its own attributes once, and lists its direct
  child modules. `walk_cost_scaling` gains `lent_modules` (modules side by
  side in an `[<AutoOpen>]` module) and `dotted_names_through_lent_modules`.
  That test counts instructions on macOS only. Here I timed both: 2,048 →
  16,384 repeats took 0.89 s → 7.3 s and 1.5 s → 12.0 s (debug build), so
  linear.
- **Finding 2 (each dotted name went through every module).** The fallback that
  did this is gone. The lookup is two map reads: this file's pre-scan and
  the earlier files' fold.
- **Finding 3 (`[<AutoOpen>] module private N.Shims` in a signature).**
  Signatures are now read the same way (`signature_slot`), private modules
  included. A new grid lender covers it.

## What it doesn't claim

- **Scope and order of opens are ignored.** A lent module still declines where
  its lender isn't open. It also declines where an explicitly opened module
  that's newer holds the same name (4 right answers lost in
  `dotted_head_order_grid`, below).
- **Only the next name is checked.** `A.b.c` declines if `A` may hold `b`,
  whatever `b` holds.
- **The easy certain case isn't done** (answering the project's own module where
  it's newest), as in round 0.
- **Patterns are untouched**; FCS reads `Result.Ok` as FSharp.Core's regardless.

## How I know

- **`self_opening_module_grid`**: 86 cells (11 lenders × 8 probes, less
  `Array.twice` where the lent module isn't in scope), all agreeing with FCS.
  - The new lenders:
    - `[<AutoOpen>] module private N.Shims` with the attribute only in its
      `.fsi`;
    - a lent `Array` holding an `[<AutoOpen>] module More` that declares
      `length`.
  - Where the lent `Array` can't hold `length`, `Array.length` must now be
    answered. It is, in 9 lenders.
  - Two exceptions:
    - The public signature lender declines through the existing signature
      screen, as main does.
    - Behind `More`, F# still reads FSharp.Core's `Array.length`. So "any
      name" over-declines there, which is safe.
- **Undoing each part:**
  - ignoring the names: 8 must-answer failures (`Array.length`);
  - not reading signatures: 6 wrong answers (`PrivateSignature/*`,
    `Signature/OpenType`);
  - not treating a nested attributed module as "any name": a manifest line
    moves.
  - The round-0 parts (expressions, types, `open type`) are unchanged. I
    didn't rerun their undo checks.

## Moved manifests (against main)

- **`dotted_head_order_grid`**: every moved line now declines.
  - 28 were wrong (`#1778`).
  - 4 were right. These are `HEOm1Aq1`/`HTOm1Aq1`: an explicitly opened module
    newer than the lender holds the leaf, and F# takes it.
  - 168 already declined, and now name this check.

  The 36 lost right answers of round 0 are down to those 4.
- **`tier_order_diff`**: unchanged from round 0. `VExQ`/`VNsQ` (wrong answers)
  decline, and the other `Q` lines name this check.
- **`infer_corpus_dump`**: no longer moves. The three FSharp.Editor files that
  moved in round 0 are back to main's digests.

## Cost on the corpora

None measured:

- the compiler-repository resolution sweep matches 22,895 uses, as on main;
- inference commits are 25,404 / 20,275, as on main, and its manifest is
  main's;
- the pinned project corpus answers 26,729 (18,485 project, 8,244 assembly),
  with no manifest movement.

FsToolkit.ErrorHandling and the other-authors projects: left to that session,
as the coordinator arranged.

## Checks

On the round's commit before the last rebase (on `d722e38`), passed:

- `cargo fmt --check`;
- workspace clippy;
- featureless `cargo clippy -p borzoi-sema --lib`;
- strict rustdoc for sema, with and without features;
- `hostile::`;
- `cargo test -p borzoi-sema` (2,316 tests);
- sweeps `resolve-corpus`, `attr-resolution` and `auto-open-member`;
- `project-corpus-gate.sh resolution`.

`infer-corpus-dump` failed, because round 0's manifest lines had moved back to
main's digests. I regenerated it, and the result is main's file.

After rebasing onto `ba7d25d` (#2505, a sema fold change), I reran:

- `cargo fmt --check` and workspace clippy;
- the groups this change moves: `self_opening_module_grid`,
  `dotted_head_order_grid`, `tier_order_diff`, `tier_order_replay`,
  `resolve_fsharp_abbrev` and `walk_cost_scaling` (78 passed);
- `resolve-corpus` and `infer-corpus-dump`.

All passed.

Left to CI: the full `cargo test -p borzoi-sema` on the rebased commit,
`cargo test -p borzoi`, the other sweeps and the rest of
`project-corpus-gate.sh`.

## Follow-ups

- **An unexplained mismatch, outside this change.** In
  `let (|Ok|_|) (x: int) = if x > 0 then Some x else None`, nested in a module
  of the probe file, our answer for `>` doesn't match FCS's record. Seen in
  round 0; not investigated.
- **Scope.** Honouring where the lender is open, and the order of opens, would
  win back the remaining cost.
