# Offside diagnostics, glued list patterns and default constraints

Stack `cst-offside-patterns`. Branch: `claude/night/cst-offside-patterns`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** 18, 114 and 19 port three missing rules of FCS's lex filter and share its files and its stream differential. 1323 and 7 are small, separate parser gaps, each inside one function family that no other stack touches. They fill out the night.

**Watch out for:**

- cst-recovery-units (foundation 2), stages A2 and C2, both tonight, edit the `type` and `module` arms of lexfilter/pushes.rs (module_type_pushes), FilterRun and Filter in lexfilter/mod.rs, and may add unit tests to undentation_tests.rs. These tickets edit other functions and a doc comment, so keep to them and the merge is mechanical. A later stage, waiting for the maintainer, changes the LetDecl arm of clause_offside_pops.
- cst-recovery-units C2 and 18, 114 or 19 can all move decl_sequence_grid_streams.txt and the recovery grids' manifests. Regenerate after the second one lands.
- cst-lexical-diagnostics: 1323 and 1059 both concern `foo#[b]`. After both land, remove the bracket pair from LEFT_OUT in the grid 1059 adds. 98 there filters every warning, FS0058 included, in one place, so 19's new warning is silenced by `#nowarn "58"` once both land.
- docs/parser-plan.md: 7 here, 6 in cst-operands and 11 in cst-braces each edit a different entry. 11 also corrects a doc comment in pat.rs that no ticket here touches.
- Print issues 1562, 1568 and 1776 edit the same normalised_ast files as 7, in other functions.
- Tooling issue 1119 gives undentation_tests.rs a hostile-input row. 114 adds a test beside those.

## 1. A match bar one column out reports FCS's error

Issue: [18](https://github.com/WoofWare/borzoi/issues/18). Size S. Value: wrong answer real code.

**Claim.** When a `|` arrives with a match-clauses context on top whose first clause had a leading bar, and the `|` is exactly one column left of that context's column, the filter reports one FS0058 error over the `|` with FCS's message, at every language version. No other token, offset or clause list without a leading bar reports it. The token stream does not change.

**First test.** Pure Rust, in crates/cst/src/parser/tests/control_flow.rs: parse "let f x y =\n  match x with\n  | 0 ->\n   match y with\n   | 1 -> 0\n  | _ -> 1\n" and expect one error, over the last `|`, saying "The '|' tokens separating rules of this pattern match are misaligned by one column. Consider realigning your code or using further indentation." Today we report no errors (read from the code, not run). FCS reports that FS0058 error, inferred from LexFilter.fs:2099-2114: the inner clause list is at column 3 and the outer `|` at column 2, so cond1 holds and cond2 does not. Then add assert_asts_match_with_diagnostic(src, 58) in tests/all/parser_diff_offside.rs, and a small grid over the bar's offset (-3 to +2) and with or without a leading bar, graded by assert_filtered_streams_match.

**Files.** `crates/cst/src/lexfilter/offside_pops.rs`, `crates/cst/src/parser/tests/control_flow.rs`, `crates/cst/tests/all/parser_diff_offside.rs`, `docs/offside-diagnostics-plan.md`

**Suites.** borzoi-cst

**Note.** Edit only the MatchClauses arm of clause_offside_pops: foundation 2 may later change the LetDecl arm of the same function. Without a leading bar both FCS conditions use the same slack, so they never differ and nothing is reported. For a leading bar the test is `bar.col + 1 == pos.col`. FCS evaluates this only when the token is not `;;`, which a `|` never is. Mark Stage 3 landed in the plan. A corpus manifest line that moves should move towards FCS.

**What the first reader found on 18.** The match-clauses pop arm closes the context and reports nothing. FCS reports an FS0058 error when a `|` sits exactly one column left of a leading-bar clause list. With nested matches indented by one space, the rest of the parse is clean, so we accept a file FCS rejects. Root cause: crates/cst/src/lexfilter/offside_pops.rs::clause_offside_pops: the MatchClauses arm ports FCS's cond1 but not cond2 or the errorR that fires when the two differ. Without a leading bar both FCS conditions use the same slack, so they never differ and nothing is reported. For a leading bar the test is `bar.col + 1 == pos.col`. FCS evaluates this only when the token is not `;;`, which a `|` never is. Same files as #19 and #114. Mark Stage 3 landed in the plan. A corpus manifest line that moves should move towards FCS.
- crates/cst/src/lexfilter/offside_pops.rs:628 `let shift: i64 = match (&tt.token, leading_bar)`
- crates/cst/src/lexfilter/offside_pops.rs:635 `if is_semi_semi || shifted < pos.col as i64` then pop_ctxt, with no diagnostic
- fsharp src/Compiler/SyntaxTree/LexFilter.fs:2108-2111 `let cond1 = ... let cond2 = ... if (cond1 <> cond2) then errorR(IndentationProblem(...Misaligned()...`
- fsharp src/Compiler/FSComp.txt:1003 `The '|' tokens separating rules of this pattern match are misaligned by one column...`

## 2. The lex filter treats while! as while

Issue: [114](https://github.com/WoofWare/borzoi/issues/114). Size S. Value: wrong answer contrived.

**Claim.** The lex filter treats `while!` exactly as it treats `while`: for any source, replacing `while!` by `while` padded to the same width leaves the filtered stream (apart from the keyword's own kind) and the FS0058 diagnostics unchanged. The two stale Skipped comments go, and docs/fcs-divergences.md gains entries for the rules not ported here.

**First test.** Pure Rust, in crates/cst/src/lexfilter/undentation_tests.rs: compare filter_collect on "let f () = async {\n    while! c do\n  ()\n    return 1 }\n" with the same text using `while ` (one trailing space, so every column is equal). Expect the same kinds and spans apart from the keyword, and the same diagnostics. Today `while ` gives an FS0058 at `()` limited by the `while` at column 4, and `while!` gives none. Extend it to a small grid of body columns and `done` placements. Then add the FCS case with assert_filtered_streams_match on the same source in tests/all/lexfilter_diff/loops.rs. FCS's answer (same as `while`) is inferred from LexFilter.fs:2534.

**Files.** `crates/cst/src/lexfilter/pushes.rs`, `crates/cst/src/lexfilter/offside_pops.rs`, `crates/cst/src/lexfilter/undentation_tests.rs`, `crates/cst/tests/all/lexfilter_diff/loops.rs`, `docs/fcs-divergences.md`

**Suites.** borzoi-cst

**Note.** The issue accepts ledgering the rest, so ledger the `>]` rule, mid-line `#if` and BAR_JUST_BEFORE_NULL, and don't port them here. The `>]` rule matters only when `>]` starts its own line at the block's column: from source, `[<\n  A\n>]\nlet x = 1\n` gets two OBLOCKSEPs from us that FCS doesn't emit. The parser absorbs both, so no verdict changes. The issue overstates it for `[<A>]` on one line, where FCS emits the OBLOCKSEP too. The stale comments are the two that start "Skipped:", in block_offside and in expr_keyword_pushes.

**What the first reader found on 114.** All the listed gaps are still there: only TokenKind::While pushes Context::While, no arm handles `>]` at a sequence block, and both stale Skipped comments remain. The `while!` gap makes us miss an FS0058 that FCS reports and gives a different token stream. The other rules are benign or only touch malformed input. Root cause: crates/cst/src/lexfilter/pushes.rs, the WHILE arm: it matches TokenKind::While only, so `while!` falls through to the ordinary-token arm and pushes a Vanilla context. An under-indented `do` body then meets no CtxtWhile limit. Port the `>]` arm as a second, separate commit or pull request, or only ledger it. It matters only when `>]` starts its own line at the block's column: from source, `[<\n  A\n>]\nlet x = 1\n` gets an OBLOCKSEP before `>]` and another before `let` from us, and none from FCS. The parser absorbs both, so no verdict changes. The issue overstates it: after `[<A>]` on one line the head context is Vanilla, so FCS's arm does not fire and FCS also emits the OBLOCKSEP. Ledger only: mid-line `#if` (malformed input; #1322 is the neighbouring issue) and BAR_JUST_BEFORE_NULL. Shares lexfilter files with #18 and #19, so put the three on one branch, one commit each.
- crates/cst/src/lexfilter/pushes.rs:714 `if let TokenContent::Real(TokenKind::While) = &tt.token` (no WhileBang)
- crates/cst/src/lexfilter/mod.rs:1390 `| TokenKind::WhileBang`, the filter's only mention, in a lookahead
- fsharp src/Compiler/SyntaxTree/LexFilter.fs:2534 `| (WHILE | WHILE_BANG), _ ->` pushes CtxtWhile
- fsharp src/Compiler/SyntaxTree/LexFilter.fs:1881 `CtxtSeqBlock(NotFirstInSeqBlock ...) when GREATER_RBRACK` - no counterpart in block_offside
- crates/cst/src/lexfilter/offside_pops.rs:89 `Skipped: the infix grace adjustment`, implemented at line 140
- crates/cst/src/lexfilter/pushes.rs:937 `Skipped: isIfBlockContinuator`, implemented at continuators.rs:103 and used at offside_pops.rs:582

## 3. A binding head glued to a list pattern parses as the spaced form

Issue: [1323](https://github.com/WoofWare/borzoi/issues/1323). Size M. Value: wrong answer contrived.

**Claim.** In a pattern, a `[` glued to the identifier before it parses as the spaced form does. After a head name (plain, `rec`, `inline`, access-modified, dotted, member, or a case in a match pattern) it is silent, as FCS's `atomicPatternLongIdent HIGH_PRECEDENCE_BRACK_APP` arms are. After an identifier argument (`let f x[b] = 1`) it gives the same tree with FCS's "Successive patterns" error. The set is closed: the lex filter emits this marker only between an IDENT and an adjacent LBRACK, so `[|` never gets it.

**First test.** Pure Rust, in crates/cst/src/parser/tests/patterns.rs: `parse("let f[b] = 1\n")` should have no errors and a LONG_IDENT_PAT with one list-pattern argument, the same as `let f [b] = 1` apart from whitespace and the zero-width marker. Today it reports "expected `=` after binding pattern" at the `[`. FCS accepts it, per the issue's own differential and pars.fsy:3790.

**Files.** `crates/cst/src/parser/pat.rs`, `crates/cst/src/parser/tests/patterns.rs`, `crates/cst/tests/all/parser_diff_glued_brack_pat_grid.rs`, `crates/cst/tests/all/main.rs`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi-cst, borzoi-sema, borzoi

**Note.** One helper such as is_adjacent_app_marker(virtual), used at all four sites, is the whole product change. Leave at_name_pat_pairs and parse_name_pat_pairs on the paren marker only. In the sweep, prev_permits_hpa must stay true after the head name. After a paren argument the lex filter emits no bracket marker, because the previous token is `)`. Members go through the same sweep.

The FCS grid is binding heads x atomic patterns x glued or spaced, and its boundaries.tsv row can't be `pending`. The issue also asks to edit parser_diff_glued_ident_suffix_grid: that file is being added by 1059 in another stack, so don't look for it here.

**What the first reader found on 1323.** The lex filter puts a HighPrecedenceBrackApp marker between an identifier and an adjacent `[`, but the pattern parser recognises only the paren marker, HighPrecedenceParenApp. So `let f[b] = 1` stops at the marker with a false "expected `=`" error on code that FCS's grammar accepts. Root cause: `crates/cst/src/parser/pat.rs::sweep_curried_arg_pats`, the `is_function_form` test in `try_emit_head_binding_pat_element`, `try_emit_active_pat_head`'s `filtered_starts_arg` and `op_head_args_follow` each match only `Virtual::HighPrecedenceParenApp`. The bracket marker is therefore not a pattern start, and it is never consumed before `try_emit_atomic_pat`. One helper such as `is_adjacent_app_marker(virtual)` used at all four sites is the whole product change. Leave `at_name_pat_pairs` and `parse_name_pat_pairs` on the paren marker only. In the sweep, `prev_permits_hpa` must stay true after the head name. After a paren argument the lex filter emits no bracket marker, because the previous token is `)`. Members go through the same sweep (decls_member.rs). The FCS grid is binding heads × atomic patterns × glued or spaced. If 1059 lands first, also delete the `[b]` pair from LEFT_OUT in its grid; if this lands first, 1059 should not add it.
- crates/cst/src/parser/pat.rs:374 `matches!(ft, FilteredToken::Virtual(Virtual::HighPrecedenceParenApp))`: `is_function_form` has no BrackApp arm
- crates/cst/src/parser/pat.rs:469 `sweep_curried_arg_pats` skips only `Virtual::HighPrecedenceParenApp`
- crates/cst/src/lexfilter/predispatch.rs:254 `token: TokenContent::Virtual(Virtual::HighPrecedenceBrackApp)`
- $BORZOI_CORPUS/src/Compiler/pars.fsy:3790 `| atomicPatternLongIdent HIGH_PRECEDENCE_BRACK_APP atomicPatsOrNamePatPairs`
- $BORZOI_CORPUS/src/Compiler/pars.fsy:3831 `| atomicPattern HIGH_PRECEDENCE_BRACK_APP atomicPatterns` with parsSuccessivePatternsShouldBeSpacedOrTupled

## 4. A default type constraint parses with FCS's library-only error

Issue: [7](https://github.com/WoofWare/borzoi/issues/7). Size M. Value: missing answer.

**Claim.** A type constraint `default <typar> : <type>`, in any `when` clause that reaches parse_typar_constraint, parses to a TYPAR_CONSTRAINT holding the `default` keyword, the subject typar and the type, equal to FCS's WhereTyparDefaultsToType. It carries exactly one diagnostic, FCS's library-only error over the constraint, and the text after it parses as it would after any other constraint. An incomplete form (no typar, colon or type) stays a recoverable error. `static type` stays rejected.

**First test.** Pure Rust, in crates/cst/src/parser/tests/structure.rs beside typar_constraint_deferred_forms_error_without_panic (move the `default` row out of that test). Parse "type T<'a when default 'a : int> = 'a\n" and assert exactly one error, 'this construct is for use only in the F# library', spanning `default 'a : int`, and one constraint with a DEFAULT_TOK, subject 'a and type int. Today the errors come from the missing-typar and missing-colon paths and the constraint has no type. FCS, read from pars.fsy:2703-2705 and not run, reports libraryOnlyError and builds WhereTyparDefaultsToType('a, int). Then add the FCS differential to parser_diff_when_constraints.rs with assert_asts_match_allow_errors, over a type definition, a `val inline` signature and an inline member whose body has local `let`s (the Query.fs shape).

**Files.** `crates/cst/src/parser/decls_type.rs`, `crates/cst/src/syntax/kinds.rs`, `crates/cst/src/syntax/union.rs`, `crates/cst/facades/union.lock`, `crates/cst/facades/preview.lock`, `crates/cst/src/syntax/generated/facades/preview.rs`, `crates/cst/tests/all/facade_properties/matrix.rs`, `crates/cst/tests/manifests/accessor_coverage.txt`, `crates/cst/src/parser/tests/structure.rs`, `crates/cst/tests/all/parser_diff_when_constraints.rs`, `crates/cst/tests/all/common/normalised_ast/model.rs`, `crates/cst/tests/all/common/normalised_ast/from_fcs.rs`, `crates/cst/tests/all/common/normalised_ast/from_cst.rs`, `crates/cst/tests/manifests/parser_corpus_diff.txt`, `docs/parser-plan.md`

**Suites.** borzoi-cst, borzoi-astgen, borzoi-sema, borzoi

**Note.** Real source hits this: FSharp.Core's Query.fs, Nullable.fsi and prim-types.

Avoid a new TyparConstraintKind variant: the published facades freeze that enum and their consumer fixtures match it exhaustively. Self-constraints set the precedent, with an accessor (self_constraint) and kind() of None.

Every `pub fn` in union.rs must be a locked accessor, so the new one changes generated files. Regenerate with `cargo run -p borzoi-astgen --example generate`, then run `cargo test -p borzoi-astgen` (pure Rust; CI's "Test astgen" job runs it on any cst change). union.lock, preview.lock, facades/preview.rs and matrix.rs move. The published locks v4_6 to v11, their facades and their consumer fixtures must not: if one does, the change is wrong. accessor_coverage.txt is written by the ignored parser_corpus_diff sweep, which needs FCS and the corpus: `cargo test -p borzoi-cst --test all parser_corpus_diff:: -- --ignored` with BORZOI_UPDATE_MANIFESTS=1. If you can't run it, say so in the commit.

from_cst.rs::normalise_type_constraint must check the new form before its kind() expect. Check that sema's walk over a clause's constraints (resolve/types.rs, about line 1472) resolves the new constraint's type.

The error is always reported, as for the other library-only constructs. The parser-corpus-diff, version-dependence, recovery and print-roundtrip sweeps may move lines, and regenerating them needs FCS. The issue's other half, `static type`, should be dropped: F# 10 and later reject it in the lex filter and every version's checker refuses it. Say so in the commit.

**What the first reader found on 7.** `default 'a : t` has no parser surface: the constraint parser treats `default` as a bad subject typar and records an error, and the rest of the declaration is damaged. Real source hits it: FSharp.Core's Query.fs, Nullable.fsi and prim-types use it, and in Query.fs the body of the member after such a constraint escapes to module level as stray `let`s that FCS does not have. The other half, `static type`, should be dropped: F# never compiles a nested type definition. Root cause: crates/cst/src/parser/decls_type.rs::parse_typar_constraint has no arm for Token::Default. It falls through to parse_typar_decl, which records an error without consuming the keyword, and then to the 'expected `:` or `:>`' error, leaving `default ^T : t` for the enclosing declaration to trip over. The lex filter already accepts `default` in its type-argument scan (lexfilter/typars_close_op.rs:214). Avoid a new TyparConstraintKind variant if you can: the published facades v4_6 to v11 freeze that enum and their consumer fixtures match it exhaustively. Self-constraints set the precedent, with an accessor (`self_constraint`, union.rs) and kind() of None; do the same for `default`. A new union accessor must go through tools/astgen and the accessor tests. from_cst.rs::normalise_type_constraint must check the new form before its kind() expect. Check that crates/sema/src/resolve/types.rs:1472 (the walk over a clause's constraints) resolves the new constraint's type. The library-only error is always reported, as for the other library-only constructs, because we do not model --compiling-fslib. The corpus sweeps parser-corpus-diff, version-dependence, recovery and print-roundtrip may move lines, and regenerating them needs FCS. For `static type`: F# 10 and later reject it in the lex filter, and every version's checker refuses it (tcTypesCannotContainNestedTypes), so our rejection is right; only the recovered tree differs.
- crates/cst/src/parser/decls_type.rs:1253 'non-type head (`default 'a : t`, a stray token) records a clean error'
- crates/cst/src/parser/tests/structure.rs:5782 "type T<'a when default 'a : int> = 'a\n" (pinned as rejected)
- crates/cst/tests/all/common/normalised_ast/from_fcs.rs:1015 panic!("unsupported SynTypeConstraint case")
- crates/cst/tests/manifests/parser_corpus_diff.txt:8 src/FSharp.Core/Query.fs both-reject divergent 206/206/207 at:module[0]/Let@6428,...
- ../fsharp src/FSharp.Core/Query.fs:149 'and default ^Value : int>' (offset 6428 is in this member's body, line 152)
- ../fsharp src/Compiler/pars.fsy:2703 '| DEFAULT typar COLON typ' then libraryOnlyError and WhereTyparDefaultsToType

## 5. An in left of its let reports FCS's warning

Issue: [19](https://github.com/WoofWare/borzoi/issues/19). Size S. Value: missing answer.

**Claim.** When an `in` token closes a let context and its column is less than the let's column, the filter reports one FS0058 warning over the `in` token with FCS's message, at every language version. Otherwise it reports nothing new. The token stream does not change.

**First test.** Pure Rust, in crates/cst/src/parser/tests/bindings.rs: parse "(let x = 1\nin x)\n" and expect one warning spanning 11..13 with the message "The indentation of this 'in' token is incorrect with respect to the corresponding 'let'". Today parse.warnings is empty. Control: "let x = 1\nin x\n" (equal columns) gives none. Then in tests/all/lexfilter_diff/let_if.rs call assert_filtered_streams_match on the same source: it already compares FS0058 span, severity and message with FCS at every version band. FCS's answer is inferred from LexFilter.fs:1685; that FCS otherwise accepts this source is also inferred.

**Files.** `crates/cst/src/lexfilter/offside_pops.rs`, `crates/cst/src/lexfilter/mod.rs`, `crates/cst/src/parser/tests/bindings.rs`, `crates/cst/tests/all/lexfilter_diff/let_if.rs`, `docs/offside-diagnostics-plan.md`

**Suites.** borzoi-cst

**Note.** The assert_asts_match_with_warning helper the issue asks for isn't needed to grade this: assert_filtered_streams_match compares the whole FS0058 set with severity. Add a tree comparison only if the parse is clean on both sides. Update the OffsideDiagnostic doc comment in lexfilter/mod.rs (it says the accumulator is always empty) and mark Stage 4 landed in the plan. If decl_sequence_grid_streams or a corpus manifest moves, it should only lose lines.

**What the first reader found on 19.** The arm where `in` balances a let context still skips the warning and says so in a comment. FCS always warns there with FS0058 when `in` sits left of the `let`. We report nothing. Root cause: crates/cst/src/lexfilter/offside_pops.rs::in_done_balances: the IN arm destructures LetDecl without `pos` and pushes no OffsideDiagnostic. The separate assert_asts_match_with_warning helper the issue asks for is not needed to grade the emission: assert_filtered_streams_match compares the whole FS0058 set with severity. Add a tree comparison only if the parse is clean on both sides. Update the OffsideDiagnostic doc comment in lexfilter/mod.rs (it says the accumulator is always empty) and mark Stage 4 landed in the plan. Same files as #18 and #114. If decl_sequence_grid_streams or a corpus manifest moves, it should only lose lines.
- crates/cst/src/lexfilter/offside_pops.rs:329 `warning (tokenStartCol < offsidePos) is elided - diagnostics`
- crates/cst/src/lexfilter/offside_pops.rs:330 `aren't wired yet; first input that misindents in will force` - false now, Filter has a diagnostics field (mod.rs:1052)
- fsharp src/Compiler/SyntaxTree/LexFilter.fs:1685 `if tokenStartCol < offsidePos.Column then warn tokenTup (FSComp.SR.lexfltIncorrentIndentationOfIn())`
- fsharp src/Compiler/FSComp.txt:1001 `The indentation of this 'in' token is incorrect with respect to the corresponding 'let'`
