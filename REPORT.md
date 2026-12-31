# Report: `>:` after a type application

Branch `claude/parser-shapes-from-real-code-after-type-application`: one commit, **`9f1d34e`**, on `origin/main` at `7ffdad0`.

`(f none<int>: int option)` now gets F#'s tree.

## F#'s rule, and the change

The lexer joins the `>` and the `:`. F#'s lex filter takes `>:` for the end of the type arguments and splits it. We had the split, but the scan before it didn't see the end.

`claude/prefix-after-type-application-2457` lists `f<int>:x` as not done, so I did it here. The two branches don't conflict, but that branch's grid names `f<int>:x` as a known failure, and has to drop it once both are in.

## What it doesn't cover: worth an issue

F# also ends the type arguments at `>` joined to `:>`, `:?`, `.!` and others, and at `>>:`, and then *drops* the text after the `>` without an error. So `f<int>:>x` is `f<int>` applied to `x`, and in `let f<'a when 'a :> g<int>>: int = 1` the `int` is an argument. We read these otherwise, before and after. Our tree would have to hold text that nothing reads. It's in `docs/fcs-divergences.md`, and a test pins it.

Also on `main`: the panic you listed, for a literal with a measure in a pattern, happens for `let f 1<m>:c = 1` too. It fires only with the test-only check of the views.

## How I know

`parser_diff_type_application_colon_grid` crosses 17 heads, 7 ways to write the colon, 9 types, 11 places and 14 declarations. F# decides each cell. With the change to the lex filter undone, 1,900 of its 11,795 cells fail.

## The independent review

**Not finished.** The subagent stopped on a permission prompt that nobody was there to answer, before it could report. Its probes had finished, about 46,000 sources, so I read their results. One odd text goes from an error to a wrong tree, `(a<b>:||d<e>:f)`; no other answer about valid code got worse. So nobody but me has judged this change.

## Checks

On this branch alone, all passed:

- `cargo fmt --check`; Clippy on `borzoi-cst` with all features, and on its library alone; its docs with warnings as errors.
- `cargo test -p borzoi-cst`, except the groups `print_roundtrip::` and `generator::`: 1,374 unit and 3,785 integration tests. I skipped those two groups for time.
- The harness's `hostile::` tests, which check `boundaries.tsv`.

These ran on `39acbb9`. Since then `main` got two commits, which don't touch the parser. I rebased, and the patch is identical.

On a merge of all six of my branches, on `39acbb9`: the whole `borzoi-cst` suite (the two groups included), `borzoi-sema` and `borzoi` passed. So did the whole-project gate and every `cst`, `print`, `sema` and `lsp` sweep but two. `parser-corpus-diff` failed for one reason, two lines that the `extern` branch owed (since added there), so no sweep manifest of `cst` moves because of this branch. `infer-extension-damage` ran out of memory, because I was compiling beside it. Run again by itself on the quotation branch, the only one that touches it, it passed. Formatting, Clippy and docs of the workspace passed on that merge with the new `main`.

**Left to CI:** the same sweeps and gate on this branch alone.
