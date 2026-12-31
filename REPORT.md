# #2473: give no answer where a project module that opens itself may hold the path

Branch `claude/own-modules-that-open-themselves-2473`: one commit, `5ab47a4`, on
`origin/main` `ce1e07c` (with #1996).

## What it claims

- A dotted path whose written head names a project module nested directly in
  a module that may open itself gets no library answer. This holds in
  expressions, in types and attributes (one walk), and in `open type`.
- "May open itself" means one of:
  - an attribute spelled `AutoOpen`;
  - any attribute, where attribute spellings can't be trusted;
  - `[<AutoOpen>]` in the module's signature file.
- The names come from each file's syntax, read whole before the walk
  (`LentModules`, carried to later files in `FileContributions`). So these
  count too:
  - a `private` lender read from another file of its namespace;
  - a file with no `module` line;
  - a lender after the use in a `module rec`.
- Patterns are untouched. F# reads `Result.Ok` as FSharp.Core's even where
  the project's lent `Result` declares a union case `Ok` (probed in the grid).
  So declining there would only have lost answers; an earlier version did,
  and I removed it.

## What it doesn't claim

- **Scope and position are ignored.** A lent `List` costs every library answer
  headed `List` in every file, including where the lender isn't open.
- **The easy certain case isn't done.** That's where the project's module holds
  the next name and is newest in reach. F# would pick it, so we could answer
  instead of declining. It needs the lent module's members and the scope
  order, which is more than a few lines.
- **Single-segment names are untouched.** A module can't be a bare type or
  value.

## How I know

- **`self_opening_module_grid`**: 70 cells, each graded against FCS.
  - Lenders (9): top-level `[<AutoOpen>] module N.Shims`; one opened from
    another namespace; same file; out of scope; no attribute; private;
    headerless file; after the use in `module rec`; `[<AutoOpen>]` only in the
    `.fsi`.
  - Probes (8): `Result.map`, `Array.map`, `Array.twice`, `Array.length`,
    pattern `Result.Ok`, `Text.StringBuilder`, `[<Diagnostics.DebuggerDisplay>]`
    and `open type IO.Path`.
  - On main, 23 of the 62 cells without the signature lender name the wrong
    thing. With the change every cell agrees with FCS.
  - Where nothing opens itself, every probe must answer, except the attribute
    and the `open type`, which main already declines.
- **Undoing each part** (each run fails the grid):
  - the syntax sets: 17 failures (private, headerless and `rec` lenders);
  - the signature fallback: 1 failure (`Signature/OpenType`; the others decline
    through existing signature machinery). Rechecked on the final commit.
  - the expression check: 30 failures;
  - the type check: 2 failures;
  - the `open type` check: 4 failures.

## The subagent

A fresh subagent got the issue and the diff of the first version. It found
four kinds of program where that version still answered wrongly, each probed
with fsc:

1. a `private` self-opening module, read from another file of its namespace;
2. a file with no `module` line;
3. a use in `module rec` / `namespace rec` before the lender;
4. `open type IO.Path` through a lent `IO`.

All four are now cells of the grid, and are fixed. 1–3 by reading names from
the syntax rather than the walk's bookkeeping, and 4 by the `open type` check.
It also listed costs (no scope check; commonly-extended names like `List`,
`Option` and `String` lose every answer). Those are the trade above.

The first full sema run of this change failed 5 tests. The signature fallback
had read the project's name-shadow sets, which hold types and module
abbreviations too. So a self-opening module holding a *type* named like the
head (which F# reads past) declined: the tier grid's `V…R` cells and two
`resolve_fsharp_abbrev` tests. The fallback now reads real modules only, and
all five pass.

## Moved manifests (all lines explained)

- **`dotted_head_order_grid`** (272 lines; one per cell and reference order).
  Every moved line now declines:
  - 28 were wrong answers (`wrong=#1778`);
  - 36 were right answers whose lent module lacked the leaf;
  - 208 already gave no answer and now name this check.
- **`tier_order_diff`** (12 lines). The `VExQ`/`VNsQ` known divergences (wrong
  answers) now decline, and their table entries moved to `KNOWN_DEFERRALS`.
  The other `Q` lines record the decline at the first tier.
- **`infer_corpus_dump`**: 3 FSharp.Editor files. No commit is lost; only the
  reasons for items that already weren't inferred changed (checked by diffing
  the dumps, and by the unchanged counts on the final commit).

## Cost on the corpora

None measured:

- the compiler-repository resolution sweep matches 22,895 uses either way;
- inference commits stay at 25,426 / 20,283;
- the pinned project corpus answers 26,733 (18,489 project, 8,244 assembly)
  either way, with no manifest movement. On the final base (with #1996) it
  answers 26,729 (18,485 project), again with no movement.

## Checks

All on `5ab47a4`, passed:

- `cargo fmt --check`;
- workspace `cargo clippy --all-targets --all-features -D warnings`;
- featureless `cargo clippy -p borzoi-sema --lib`;
- strict rustdoc for sema, with and without features;
- `hostile::`;
- `cargo test -p borzoi-sema` (2,315 tests);
- sweeps `resolve-corpus`, `infer-corpus-dump`, `attr-resolution` and
  `auto-open-member`;
- `project-corpus-gate.sh resolution`.

Left to CI: `cargo test -p borzoi` (lsp), the other sweeps (including the
lsp ones), and the rest of `project-corpus-gate.sh`.

## Follow-ups

- **An unexplained wrong answer, outside this change.** In an active pattern
  definition `let (|Ok|_|) (x: int) = if x > 0 then Some x else None`, nested
  in a module of the probe file, we answer `>` as an `Operators` member that
  FCS's record doesn't match. I sidestepped it in the grid and haven't
  investigated.
- **Scope.** Honouring where the lender is open would win back the out-of-scope
  cost. The comment in `tier_order_diff` about ranking risks per file applies.
