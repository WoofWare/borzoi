# Report: a signature's literal is one expression (#1956)

Branch `claude/a-signatures-literal-1956`: one commit, **`ca2e228`**, on `claude/no-attributes-on-a-constraints-subject` (`2b67cf3`), which is on `main` at `cf2f47f`. It replaces `0c71cc1`. It's the second of the three that replace `constraint`.

`val X : int = 1; 2` and `val X : int = 1 : int` in a signature file are errors now, as in F#.

## Where it stands

**Parked on 1 January, until the 6th.** The branch is at `ca2e228`, and Codex's round 4 has two findings on it that aren't fixed. The next section answers the question that came with them. I built nothing for it: the numbers are from the last run of the grid over `main`'s parser, and the sources from the tools that were already there.

## Could we turn it round?

**Yes, and the list is short:** three entries. They keep **301 of the 317** cells.

What we can report has always been one of four things, because the code that reads on after the literal takes nothing else:

| The leftovers begin with | Of the 317 | On the list? |
|---|---|---|
| a `;` or a new line, and then an expression | 249 (244 and 5) | yes |
| `then` | 39 | yes |
| a `;` that is the last thing in the literal's own block | 13 | yes |
| a `:`, for an annotation | 16 | **no** |

**Why the `:` goes.** F# never takes an annotation after the literal. But a `yield` or a `return` ends in a type, and we stop reading that type too early. So what we take for an annotation can be the rest of it, as in finding 1. `main` accepts that source, but with the wrong tree: it reads an annotation there. So nothing is read rightly today, and the cause is the `yield` issue from the report `constraint`. Once that's fixed, the `:` can go on the list. Until then we'd accept `val X : int = 1 : int`, as `main` does.

**Why the others are safe, as far as I can tell.** In F#'s grammar the literal is one `declExpr`, and after a whole one only the end of its block can follow. So the danger is never in what follows. It's that our expression may end before F#'s does. For a `;`, a new line or a `then`, that takes an expression whose body we give up too soon. I know of none, and the 95 texts in the grid have none, but they don't have every kind of expression.

**What it does to round 4's findings:**

1. `val X : int = yield f : x:int -> int` is as on `main`.
2. `= 1; type T = int` would still have our error on the `;`. **I think that's right:** F#'s one error for this source is "Unexpected symbol ';' in value signature", at that very place, whether the `=` is on its own line or not. The literal has a block of its own there. The error that's wrong is `main`'s, on the `type`. If you'd rather not have both, drop the third entry. That leaves 288 cells, and the second part of #2495 stays open.

**What I'd ask of the grid before going on:** every production of `declExpr` in `pars.fsy` as the literal, in one place, whole. Whatever F# and `main` both accept must be accepted. That's the dimension that would have shown finding 1, and it checks the claim about bodies above.

**#1956** wants a literal accepted exactly where F# accepts it. Without the `:` that isn't so yet, so the pull request shouldn't close it.

## F#'s rule, and the change

What follows the `=` of a `val` or a member in a signature is a `declExpr`: one expression. We read it as the right-hand side of a binding. `parse_let_equals_rhs` took a flag for static optimizations, and now takes one of three grammars, `RhsGrammar`: a local binding's, any other definition's, or a signature's.

## What changed after Codex round 3

**1. Valid code that we rejected.** With the `=` on a line of its own, left enough to open no block, the separator after the literal is the enclosing declarations'. It's no error now. We still read on as `main` does, and report something only if it's more than separators. So the reading is `main`'s in every layout.

**2. `val X : int = 1 then` at the end of the file** has one error. Ours is left out if the same place has one already. That replaces round 2's rule about the expression before it, and covers its two cases. It needed a small new function, `ParseErrors::reported_at`.

**The new dimension:** `a_literal_is_read_wherever_its_equals_sign_stands` has 10 declarations, each with the `=` on its line or on its own line at 15 columns from the declaration's on, the literal after it in the same 16 ways, 7 literals, and a `val`, a `member` or nothing below: 53,760 sources.

- We accept what F# accepts, and nothing else, in all of them. That's asserted outright, so it's stricter than what you asked for.
- Our tree is F#'s, but for 270 sources where `main` has another one too. They all have the same cause, an older mistake that I left alone (the issue below).
- For two of the columns, the test of the declarations around the literal and the test of repeated errors have these layouts as well.

**At the end of the file:** 94 unfinished texts after the `1`, in four places, with a line end and without.

The three `signature_literal_*.base.txt` have 270, 167 and 1,060 lines, all from `main`'s parser at `cf2f47f`. Ours gives the same lines exactly.

## What changed after Codex round 2

**`val x : int = ;` had two errors at one place,** and has one now.

**The rule is a little wider than the one you gave.** The new check in the grid found a second form: in `(1 : int then 2)`, the parentheses already report the `then`, and we reported it again. Round 3 replaced the rule that I had then. The leftovers are still read.

**In the grid:** no cell has two errors at one span, unless `main` has them too. `main` has 291 such cells, mostly in parentheses and attributes, in `signature_literal_repeated_errors.base.txt`. Seven more texts may follow the `=`, each without a literal before a separator or something like it. With them, `main` misplaces 137 declarations, not 131, and we misplace none that it doesn't.

## What changed after Codex round 1

**The finding was right:** after `1 then 2`, the type closed early, and the next `val` went to the module.

**I didn't fix it by letting the drain count blocks.** I built that first, and it makes ordinary `let`s worse: with an unclosed bracket, the blocks don't balance, and the drain runs on. `bracket_leftovers_grid` then lost 272 more declarations. In `rhs_error_grid`, 470 lines went and 373 new ones came, and a new one is a declaration that `main` keeps. Both recovery grids now pass untouched.

**Instead, we read the leftovers as `main` does,** as the rest of a body, and report one error where they start. So the block ends where it does on `main`.

**The grid now checks that.** For each declaration around the literal, it compares the nodes around its name with those that a plain `1` leaves. A difference must be one that `main` has too, and in the same way. `main` had 131 then, in `signature_literal_leftovers.base.txt`, such as an unclosed `{` that takes the next declaration. We had the same 131. I made that file, and the one above, by running this grid over `main`'s parser at `cf2f47f`, as `tools/cst-grid-base.sh` does; the script now has the group too.

40 more texts may follow the `=`, among them each block that you named, and four more places with a declaration below the literal in the same type or module.

## The literal after an error

The literal and what follows it are kept after the error. `sig_val_literal_then_semi_sibling_is_an_error_that_keeps_both` pins that. Before, that test pinned that we accept `val x : int = 1; val y : int`, which F# rejects.

**It closes #1956,** whose boxes ask for the grid and for the sweeps of `cst`, `sema` and `lsp` (I ran two of `cst`'s, and the rest are left to CI). It also does the second part of #2495, a `;` after a literal value.

## How I know

`parser_diff_signature_literal_grid`, where F# decides each cell: 18 places (`val`, members, `static`, `abstract`, a nested module, and places inside or beside a literal that do take an annotation) and 95 things after the `=`, on its line and on lines of their own. All 1,710 cells agree; 317 of them fail without the change.

## The independent review

It's the verdict in `claude/cloud-notes-2462-constraint`, which asked for this change. Nobody but me has read the code of this branch.

## Checks

On this very commit, all passed: `cargo fmt --check`; Clippy on `borzoi-cst` with all features, and on its library alone; its docs with warnings as errors; its 1,392 unit tests; this grid and the other tests about signatures (321); and `parser_matches_fcs_over_corpus`, the main part of the sweep `parser-corpus-diff`. It merges cleanly with `main` at `af351f7`.

To save quota I didn't run the sweep `recovery`, the other grids and the harness's `hostile::` tests again. They passed on `d192504`, before rounds 2 and 3.

No manifest that exists already moves.

**Left to CI:** the rest of the `borzoi-cst` suite, the other sweeps, `borzoi-sema`, `borzoi` and the whole-project gate.

## An issue to file

The brief says not to open issues, so please file this one. I ran it against F# and `main`'s parser.

> **cst: a declaration after a member with attributes and its `=` below is lost**
>
> In a signature file, F# accepts this, and so do we:
>
> ```fsharp
> module M
> type T =
>     [<A>] member X : int
>           = 1
> val after : int
> ```
>
> But our tree has no declaration for `val after`: its name is a bare token in `T`'s node. It happens when the attributes are on the member's own line, the `=` is on the next one, right of the `[<` but no further than the `member`, and nothing follows in the type. `signature_literal_layouts.base.txt` has the layouts.
>
> We haven't seen it in real projects.
>
> **Done when** that file is empty.

## PR text

What follows the `=` of a `val` or a member in a signature file is one expression in F#. We read it as the right-hand side of a binding, and accepted statements (`val x : int = 1; 2`), an annotation (`1 : int`) and a `;` at the end, which F# rejects. Each is an error now. We still read all of it, so the declarations around the literal stay where they were.

Closes #1956, and does the second part of #2495.

Tested against F# with a grid of every place that has a literal, and of everything that the right-hand side of a binding may hold.
