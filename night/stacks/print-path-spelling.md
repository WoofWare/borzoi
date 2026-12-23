# The normalised tree tells a backticked path segment from an operator

Stack `print-path-spelling`. Branch: `claude/night/print-path-spelling`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**This stack starts somewhere else.** It follows a finished stack. Start from the tip of its branch: `git fetch origin claude/night/print-lowering && git switch -c claude/night/print-path-spelling FETCH_HEAD`. The code has moved on since the tickets were written, so check each one against what that branch changed.

**Why these belong together.** This edits the same functions as the finished stack `print-lowering`.

## 1. cst oracle: the normalised AST spells a backticked path segment and the operator or `global` of the same spelling alike

Issue: [1641](https://github.com/WoofWare/borzoi/issues/1641). Size L. Value: test gap.

**Claim.** The normalised AST gives different segments for a plain or backticked name, a parenthesised operator name, and the `global` keyword, on FCS's side and on ours, for every segment of a long identifier in expressions, patterns and types. A plain name and the same name in backticks stay equal, because FCS's tree does not tell them apart.

**First test.** Smallest: in `parser_diff_prefix_operator_grid`, add "M.(+)", "M.``+``" and "``global``.p" to NEIGHBOURS (`global.p` is there already). `diff_prefix_operator_grid` then fails in `assert_currency_keeps_fcs_trees_apart` with the groups [M.(+), M.``+``] and [global.p, ``global``.p] at every language version (the issue reports running this). Today both sides give LongIdent(["M","+"]) and LongIdent(["global","p"]) for both of a pair; FCS's own trees are [M; op_Addition] with OriginalNotationWithParen "+" against [M; +] with no trivia, and [`global`; p] with OriginalNotation "global" against [global; p] with none (from the issue and pars.fsy, not run here). A pure Rust companion that also fails today: `normalise_parse` of `let x = M.(+)` must differ from that of `let x = M.``+`` `, and likewise for the `global` pair. Then a new group, `parser_diff_path_segment_grid`, crosses {plain, backticked, operator in parentheses, `global`} with each position of a path in an expression, a pattern and a type at every version.

**Files.** `crates/cst/tests/all/common/normalised_ast/model.rs`, `crates/cst/tests/all/common/normalised_ast/from_fcs.rs`, `crates/cst/tests/all/common/normalised_ast/from_cst.rs`, `crates/cst/tests/all/common/normalised_ast/decode.rs`, `crates/cst/tests/all/parser_diff_prefix_operator_grid.rs`, `crates/cst/tests/all/parser_diff_path_segment_grid.rs (new)`, `crates/cst/tests/all/main.rs`, `crates/cst/tests/all/print_roundtrip/lower.rs`, `crates/cst/tests/all/print_roundtrip/unit_parameter.rs`, `crates/cst/tests/manifests/prefix_operator_grid.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi-cst

**Note.** It was left out of the first stacks for this reason, which may now be out of date: Print issue 1562 changes the same functions for the same reason: fcs_syn_long_ident_segments, fcs_ident_list_texts and strip_backticks lose whether a segment was quoted, an operator or `global`. Two sessions can't both rewrite them tonight. Do 1562 first, then this as the grid of path segments and the positions 1562 doesn't reach. It is also a large test-only change.

**What the first reader found on 1641.** Both normalisers still reduce a path segment to a bare String: the FCS side returns the trivia's notation (`+`, `global`) and throws away that it was trivia, and our side strips the double backticks. So `M.(+)` and M.``+``, and `global.p` and ``global``.p, still come out equal. The fix is confined to test support; the product tree already keeps the source text apart. Root cause: The normalised model spells a path as `Vec<String>` (crates/cst/tests/all/common/normalised_ast/model.rs, e.g. `NormalisedExpr::LongIdent(Vec<String>)`). `from_fcs.rs::fcs_syn_long_ident_segments`, `fcs_syn_long_ident` and `fcs_ident_list_texts` drop which kind of identifier the text came from, and `from_cst.rs::long_ident_segment_texts`, `long_ident_segments`, `long_ident_pat_head_segments`, `normalise_long_ident_type` and the other `idents().map(strip_backticks)` sites drop the backticks that would say so. The pure Rust companion lets the from_cst half be written with no SDK, but the from_fcs half and the grid need FCS.
There are about 35 `strip_backticks(tok.text())` sites in from_cst.rs; put the segment reading in one helper. Our tree marks the operator and `global` only by text: both are IDENT_TOK, so decide by 'starts with a double backtick', then `global`, then a non-identifier character.
Changing the Debug form of a segment rewrites 434 lines of prefix_operator_grid.txt, which needs an FCS run to regenerate. If plain names keep printing as a plain string, only operator and `global` segments move.
Both `a + b` (OriginalNotation) and `(+)` (OriginalNotationWithParen) are one-segment LongIdents; `PrefixApp` and is_infix already tell the applications apart.
Two neighbours have the same hole and the grid should decide them openly. An active pattern name M.(|A|_|) against the same text in backticks: FCS marks the first with HasParenthesis (pars.fsy:7039), which `ident_original_notation` ignores. And single names held in a SynIdent (`let (+) = ..` against `let ``+`` = ..`, SynPat.Named; val signatures via `fcs_syn_ident_name`), which are outside the issue's 'path segment'.
- crates/cst/tests/all/common/normalised_ast/from_fcs.rs:557 `fn fcs_syn_long_ident_segments(syn_long_ident: &Value) -> Vec<String>` (returns ident_original_notation's text, or idText with a single-backtick pair stripped)
- crates/cst/tests/all/common/normalised_ast/from_fcs.rs:4286 `"OriginalNotation" => inner_fields.first()?` and :4287 `"OriginalNotationWithParen" => inner_fields.get(1)?` (both become the same plain string)
- crates/cst/tests/all/common/normalised_ast/from_cst.rs:4161 `fn long_ident_segment_texts(inner: &LongIdent) -> Vec<String>` with :4184 `strip_backticks(tok.text()).to_string()`
- crates/cst/tests/all/parser_diff_prefix_operator_grid.rs:177 `const NEIGHBOURS: &[&str] = &["global p", "``global`` p", "global.p", "p"]` (``global``.p and M.(+) are left out)
- fsharp src/Compiler/pars.fsy:7020 `ident(CompileOpName $2, ...), IdentTrivia.OriginalNotationWithParen(lpr, $2, rpr)`; :7000 `SynLongIdent([ident(MangledGlobalName, ...)], [], [Some(IdentTrivia.OriginalNotation "global")])`
