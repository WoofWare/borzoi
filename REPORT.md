# Report: #1859, `(mod)` is an operator name

Branch `claude/mod-operator-name-1859`: one commit, **`66b8994`**, on `origin/main` at `7ffdad0`.

`(mod)` now reads as F# reads it everywhere F# takes an operator's name, apart from the two places below. That includes `AST.(mod) a b`, from the list of shapes in real code.

## F#'s rule, and the change

F#'s lexer gives `mod` the token of `/` (`INFIX_STAR_DIV_MOD_OP`), which `operatorName` takes. Our predicate `is_paren_operator_name` had no arm for it. Adding one fixed every place. `land`, `lor`, `lsl` and the rest have no gap: in F# they are identifiers.

## Since Codex round 1

- **`?(op)` is out.** The parser's only change is now the `mod` arm. `expr_atom.rs` is as on `main`.
- **The sweep compares whole trees.** It used `{:?}`, which prints only the root's kind and range; it now uses `{:#?}`. I made the parser split the `mod` token in two: the new sweep fails at its first pair, and the old one passes.
- **My other branches don't have that mistake.** Their tests compare trees with `assert_verdicts_match_on`, `assert_asts_match` or `debug_tree`, which all go through the whole tree. A text search of the other tests in the repository found none either.

## What it doesn't cover: for your issue

Both are valid F#, and we report an error, before and after. Both are in `docs/fcs-divergences.md`, and a test pins each.

- **A union or enum case named by an operator** (`| (+) = 1`, `| (mod) of int`, `| (|A|_|)`). F# compiles and runs an enum always, and a union with `[<RequireQualifiedAccess>]`. The frozen facades have no way to show an active-pattern name there, and the wire form and the server's documentation pairing read a case's name too.
- **A caller's optional argument named by an operator** (`C.M(?(+) = Some 1)`, `C.M(?(|A|) = Some 1)`). Whoever does it also has to teach `label_name` in `crates/sema/src/resolve/exprs.rs` about such names, or sema reads the `=` as an operator.

Known already, and left alone: `(or)`, `(??+)` and its like (#1639), a comment inside `( .. .. )` (#1860), and an anonymous record's field (#1861, done in `real-code-parser-anonymous-copy-and-update`).

## Two old gaps, seen by the reviewer

- **`module A = M.(/)`:** F#'s parser reports no error, and gives a module abbreviation, `A` for the path `M`, `op_Division`. We report no error either, but give a nested module `A` that holds the expression `M.(/)`. `M.(+)` and a bare `(/)` do the same. No issue that I know of.
- **`let x = ~~~?a`:** F# reports FS1208, "Invalid prefix operator". We report nothing, and our tree is F#'s: `~~~?` applied to `a`. #1639 covers it: it is a `PREFIX_OP` that `IsValidPrefixOperatorUse` refuses, like its `~-p`.

## How I know

- `parser_diff_operator_name_grid` crosses 61 names (at least one for every token that `operatorName` lists, active patterns, and near misses) with 68 places in an implementation file and 10 in a signature file, and ten kinds of spacing, comment and line break inside the parentheses for the names that those can change. F# decides each cell.
- `mod_reads_as_a_slash_operator_does` replaces `mod` by `/./`, which is the same token to F# and as long, in every place, whole and cut short at every token: same tree, same error positions.
- In sema, `the_word_operator_answers_to_its_quoted_name`: an infix, parenthesised, quoted or qualified use reaches the definition that F# names.
- Without the `mod` arm, the grid and the `/./` sweep fail: 587 of the grid's 12,104 cells for implementation files, and 90 of 1,780 for signature files.

## The independent review

A fresh subagent ran about 130,000 generated sources through the parser with and without the change, when it still had the `?` part. It found no valid code that we now read wrongly.

## Checks

On this very commit, all passed:

- `cargo fmt --check`; Clippy on `borzoi-cst` and `borzoi-sema` with all features, and on `borzoi-cst`'s library alone; `borzoi-cst`'s docs with warnings as errors.
- All of `cargo test -p borzoi-cst`: 1,374 unit and 4,356 integration tests.
- In `borzoi-sema`, the group `operator_name_diff`, where this branch adds its test.
- The harness's `hostile::` tests, which check `boundaries.tsv`.

I also ran more on a merge of my six branches, on `39acbb9`, when this one still had the `?` part: the whole `borzoi-sema` and `borzoi` suites, every `cst`, `print`, `sema` and `lsp` sweep, and the whole-project gate. All passed but two sweeps, neither because of this branch: `parser-corpus-diff` found two lines that the `extern` branch owed, and `infer-extension-damage` ran out of memory.

**Left to CI:** the same sweeps, suites and gate on this branch alone. `main` has since got `8b51c73`, which I haven't rebased onto.
