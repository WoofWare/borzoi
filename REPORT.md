# Report: `(<@ @>)` and `(<@@ @@>)` as operator names (#1057)

Branch `claude/parser-shapes-from-real-code-quotation-names`: one commit, **`116f26f`**, on `origin/main` at `0426843`. It replaces `6e48a6a`.

`let (<@@ @@>) x = x` now gets F#'s tree. This is another session's `claude/quotation-operator-names-1057` moved over, and it replaces that branch.

## What changed after Codex rounds 2 and 3

Only the grid.

- **Names, with no excuses left.** Where we read a quotation operator's name and F#'s tree has none, the file is a line of the manifest. F#'s tree is searched for an identifier, skipping the operator that F# makes up for a `SynExpr.Quote`; a test holds that to `let x = (<@ @>+)`, the file of round 2.
- **The list has 39 lines of two kinds**, each with its reason:
  - 27 files with a stray `;` at the top. F# keeps nothing after it, and we do.
  - 12 with an unfinished constraint, `(^a : (static member (<@ @>)`, which is #2137's problem. F# drops the constraint, and we read on.
- A line of any other kind would say "no known reason". None does.
- **No file is graded twice:** the cells are sorted, and doubles are out.

On this commit I ran the grid, `cargo fmt --check` and Clippy on `borzoi-cst`. The checks under "Rebased" ran on `abd1c87`, whose product code is the same.

## Rebased

`docs/fcs-divergences.md` was the only conflict. The entry on FS0609 that #2556 added stays, and this branch's entry, "A comment or line break inside a two-token operator name is an error", replaces the old one about the range step.

On `abd1c87` I ran `cargo fmt --check`, Clippy, every grid of `borzoi-cst` (all the `_grid::` groups, and those of `extern` and the anonymous records), the harness's `hostile::` tests, and the sweeps `recovery` and `parser-corpus-diff`. All passed. I also ran the 16 tests of `extension_names` again. The full suites below ran on the commit before the rebase.

## What changed after Codex round 1

1. **The closing marker must be a whole token.** `(<@ @>.)` is an error and names nothing: the lexer reads `@>.` and `@>|}` as one token, and the lex filter splits them. What follows the marker must be the `)`.
2. **The grid says how we differ:** we reject, we accept, or both accept with different trees. Where a comment or a line break stands between the markers, only rejecting is allowed. All 36 such lines of the manifest are of that kind.
3. **`(<@@>)` in damaged code** counts only as `op_LessAtAtGreater`, and `(<@@@@>)` the same way. The two-token names are found by their separate tokens.

**A new check in the grid:** the first finding was in a file that both sides reject, so comparing verdicts couldn't see it. Now each file where we read a quotation operator's name and F#'s tree has none is pinned. Without fix 1 the grid fails on dozens of its cells.

The grid has 16 more near misses: each closer with `.`, `|}`, `]`, `|]` and others joined to it, and a third token. Four new lines of losses come with them, `static member (<@ @>})` and then a declaration, in four settings. `main` loses it too, so they are in the base file as well. I made that file by running this one grid over `main`'s parser at `780c355`, as `tools/cst-grid-base.sh` does for all of them.

## What it doesn't cover

A comment or a line break between the markers is still an error for us (#1860).

## Broken code that gets worse

`static member (<@ @>) (a: T)` with no `=` now takes the next declaration with it, as a member named `(+)` or `F` does. **#2137 is exactly that**, and the commit names it. The same happens in an unfinished constraint, for which I found no issue (below).

## How I know

- `parser_diff_quotation_op_name_grid`, above.
- #1859's grid, `parser_diff_operator_name_grid`, has both names in every place, in implementation and signature files.
- A unit test in `borzoi-sema` for finding 3.

## The independent review

None for the move, apart from the two Codex rounds.

## Checks

On the commit before the rebase (`44f2244`), all passed: `cargo fmt --check`; Clippy on `borzoi-cst`, `borzoi-assembly` and `borzoi-sema` with all features, and on `borzoi-cst`'s library alone; the docs of `borzoi-cst` and `borzoi-sema` with warnings as errors; all of `cargo test -p borzoi-cst` (1,386 unit and 4,394 integration tests); `borzoi-assembly`'s unit tests; the 16 tests of `extension_names`; the harness's `hostile::` tests; the test that holds `parser_corpus_diff.txt`; and the sweep `infer-extension-damage`, which finding 3 touches (89,989 cases, no violations).

**Left to CI:** the rest of the `borzoi-sema` and `borzoi-assembly` suites, which passed on `57c501b`; the other sweeps; `borzoi`; and the whole-project gate.

## An issue to file

The brief says not to open issues, so please file this one.

> **cst: a member constraint that stops short takes the next declaration with it**
>
> ```fsharp
> let inline f< ^t when ^t : (static member (+) =
> let b = 2
> ```
>
> F# keeps `f` and `b`. We lose both. It happens with every kind of member name: `(+)`, `(|A|_|)`, `F`, and since #1057 `(<@@ @@>)`.
>
> It's like #2137, for a member of a type: `static member (+) (a: T)` with no `=`. There the next declaration goes too.

## PR text

`let (<@@ @@>) x = x` is valid, and we read the parentheses as holding an empty quotation, an error. F# takes a quotation's two markers as an operator's name (`op_Quotation`, `op_QuotationUntyped`) wherever it takes one. We now read them as we read `( .. .. )`: one name of two tokens. Fixes #1057.

Only spaces may separate the two: a comment or a line break between them is still an error for us (#1860). A pair that doesn't match, such as `(<@ @@>)`, is an error, and so is a closer with something joined to it, such as `(<@ @>.)`.

A member that stops short after such a name now takes the next declaration with it, as one named `(+)` does (#2137).

Tested against F# with a grid of the names and their near misses, whole and cut short.
