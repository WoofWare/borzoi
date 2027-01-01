# Report: no attributes on what a constraint is about

Branch `claude/no-attributes-on-a-constraints-subject`: one commit, **`2b67cf3`**, on `origin/main` at `cf2f47f`. It replaces `8d7cc5d`, with the same patch. It's the first of the three that replace `constraint`.

`'T when [<A>] 'T : null` is an error now, as in F#, wherever we read constraints.

## F#'s rule, and the change

Only a declaration of a type parameter (`typarDecl`) has attributes. What a constraint is about is a bare `typar`. `parse_typar_decl` already knew which one it was reading, because only a declaration takes a `& …` run. It now also reports the attributes on a bare one, and reads them all the same.

**One thing more than the verdict names:** the condition of a static optimization (`x when [<A>] 'T : int = 1`) goes through the same function, and F# rejects the attribute there too. I checked that against F#, and the grid has it.

## How I know

`parser_diff_constraint_edits_grid`, where F# decides each cell:

- **Where attributes could stand:** 18 places that have constraints, 5 of them in signature files, crossed with 17 clauses and 5 ways to write attributes, no attributes among them: 1,530 cells. All agree; 464 of them fail without the change.
- **One thing wrong:** every edit of one token to 21 constraints, in a parameter's annotation. The test asserts that we accept none that F# rejects, and build no other tree. `constraints_one_edit.txt` lists the 28 that we reject and F# accepts. All 28 are on `main` too.

**Two differences from the verdict:**

- It asks for the body form of that second test. On this branch a body doesn't read constraints yet, so the test uses a parameter's annotation. It's the same parser.
- The `/` isn't among the tokens, because `no-slash` wasn't in `main` yet. The third branch adds it, so that this patch stays the one that was reviewed.

## The independent review

It's the verdict in `claude/cloud-notes-2462-constraint`, which asked for this change. Nobody but me has read the code of this branch.

## Checks

**Moved onto today's `main`** without a conflict. Only the commit message changed: it said that we accept a `/` in a member's type, which `main` no longer does.

On this very commit, all passed: `cargo fmt --check`; Clippy on `borzoi-cst` and the harness with all features, and on `borzoi-cst`'s library alone; its unit tests (1,392) and every grid; the harness's `hostile::` tests; and the sweep `parser-corpus-diff`, one test at a time. It merges cleanly with `main` at `d6fdcd5`.

On `8d7cc5d`, the same patch, its docs with warnings as errors and the sweep `recovery` passed too.

No manifest of a sweep moves.

**Left to CI:** the rest of the `borzoi-cst` suite, the other sweeps, `borzoi-sema`, `borzoi` and the whole-project gate.

## PR text

In F#, only a declaration of a type parameter has attributes (`f<[<A>] 'T>`). What a constraint is about is a bare type parameter, so `'T when [<A>] 'T : null` is an error. So is an attribute in the condition of a static optimization. We accepted both, wherever we read constraints, and now report them.

Tested against F# with attributes before each part of a constraint, in every place that has constraints, and with every edit of one token to each form of a constraint. The 28 valid constraints that we still reject are listed in a manifest.
