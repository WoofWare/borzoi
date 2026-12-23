# Fix what the review found in `print-path-spelling`

Stack `fix-print-path-spelling`. Branch: `claude/night/fix-print-path-spelling`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/print-path-spelling.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/print-path-spelling` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/print-path-spelling
    git switch -c claude/night/fix-print-path-spelling FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of print-path-spelling`, so the coordinator knows you have finished.

## 1. Our normaliser drops an active pattern name from a DotSet path, although the claim covers DotSet

R3: a test checks less than it claims. In `19dec1ccd`, at `crates/cst/tests/all/common/normalised_ast/from_cst.rs:3777`.

**What goes wrong.** Input: `(id 1).(|Bar|_|) <- 2`. The FCS grammar takes it (minusExpr LARROW declExprBlock) and mkSynAssign turns the DotGet into DotSet with the path [|Bar|_|], whose trivia is HasParenthesis. So FCS's side normalises to long_dot_id [Notation("|Bar|_|")]. Our side gives long_dot_id [], so a differential on this input reports a divergence the parser does not have. On our side `(id 1).M.(|Bar|_|) <- 2` and `(id 1).M <- 2` also normalise to the same tree. The same happens in the DotNamedIndexedPropertySet arm at line 3827, e.g. `(id 1).(|Bar|_|)(0) <- 2`. The drop predates this commit, but the commit rewrote both lines, and its message claims the kinds are kept apart on our side for every segment, naming `DotGet`/`DotSet` member paths. No cell of the new grid has a DotSet, so nothing fails. I read this from source and did not run it.

**Evidence.** from_cst.rs:3777 and :3827 both read `inner.idents().map(|tok| segment(&tok)).collect()`. `LongIdent::idents` (crates/cst/src/syntax/union.rs:2997-3003) yields only IDENT_TOK and NEW_TOK tokens. The doc on `path_segments` (from_cst.rs:4175-4185) says `idents()` cannot see an ACTIVE_PAT_NAME node, and that a DotGet member list can hold one (`(id 1).(|Bar|_|)`). The DotGet arm uses `path_segments`. Our parser puts that node in the DOT_GET_EXPR's LONG_IDENT (expr_atom.rs:4048-4058 and 4342-4349). FCS: SyntaxTreeOps.fs mkSynAssign, `SynExpr.DotGet(e, _, v, _) -> SynExpr.DotSet(e, v, r, m)`.

**Suggested fix.** Use `path_segments(&inner)` in both arms, as `normalise_dot_get` does, and add `(id 1).(|Bar|_|) <- 2` to the grid's NEIGHBOURS. Otherwise take `DotSet` out of the claim.

**Second reader.** Traced, and I found no guard. parse_postfix_tail takes `.(|Bar|_|)` through at_active_pat_name_at (expr_atom.rs:3685-3695) into parse_dot_get_tail, which puts an ACTIVE_PAT_NAME node in the DOT_GET_EXPR's LONG_IDENT. An existing test, `let x = (id 1).(|Bar|_|)` (parser_diff_active_pattern_expr.rs:111), shows both parsers take the read form. expr.rs:1354 then wraps any minusExpr followed by `<-` in ASSIGN_EXPR. normalise_assign's DotGet arm and its App(DotGet) arm both use `inner.idents().map(segment)`. `LongIdent::idents` yields only IDENT_TOK and NEW_TOK, so the active pattern segment is dropped. On FCS's side, atomicExprQualification -> identOrOp -> opName gives HasParenthesis trivia, mkSynAssign keeps the path in DotSet / DotNamedIndexedPropertySet, and fcs_segment gives Notation("|Bar|_|"). So the two sides differ, and on our side `(id 1).M.(|Bar|_|) <- 2` equals `(id 1).M <- 2`. The commit message names active pattern names and `DotGet`/`DotSet` member paths inside its claim, and its left-out list doesn't mention this. No grid cell is an assignment. The drop predates the commit, but the claim is false here. I relabelled it R3 because it is test support that checks less than it claims: the product tree is right, and the input is contrived. Not run; running `assert_asts_match("(id 1).(|Bar|_|) <- 2\n")` would confirm it.

## 2. `segment` reads the parenthesised operator `(or)` as a name, so `M.(or)` equals M.``or`` on our side

R4: tidiness. In `19dec1ccd`, at `crates/cst/tests/all/common/normalised_ast/from_cst.rs:4231`.

**What goes wrong.** Input: `let x = M.(or)` against ``let x = M.``or`` ``. Our parser accepts `(or)` as an operator name on purpose and stores it as an IDENT_TOK `or`. `segment` finds no backticks, no `global` or `mod`, and a leading letter, so it returns Name("or"), the same as for the backticked name. Both normalise to LongIdent(["M", "or"]). The claim says an operator in parentheses and a backticked name differ on our side for every segment. FCS rejects `(or)`, so no differential against FCS sees this. It affects only comparisons of our own trees and the stated rule.

**Evidence.** The comment at from_cst.rs:4223-4230 says `mod` is the one operator spelled as a keyword and that "A keyword is a name only in backticks, so the text alone decides." The code special-cases only `global` and `mod`. crates/cst/src/parser/classify.rs:734 admits `Token::Or` in `is_paren_operator_name`, and the parser test `paren_or_operator_value_expr` (parser/tests/patterns.rs) pins `let x = (or)` parsing cleanly with an `or` IDENT_TOK. The quoted sentence is also untrue of `new` and `base`, which are bare keywords read as names (correctly, since FCS gives them no trivia).

**Suggested fix.** Narrow the comment and the claim: `(or)`, which our parser takes and FCS rejects, reads as a name, and so do `new` and `base`. Adding `|| text == "or"` to the Notation arm would also do it.

**Second reader.** The mechanism is as reported. is_paren_operator_name admits Token::Or, at_dot_paren_op_value uses it for `M.(or)`, and the operator is stored as an IDENT_TOK `or`. `segment` special-cases only `global` and `mod`, so `or` falls to the leading-letter arm and becomes Name("or"), the same as ``or`` in backticks. That contradicts the doc on `segment` ("A keyword is a name only in backticks, so the text alone decides") and the claim's "on ours, for every segment". The doc sentence is also untrue of a bare `new`, which is read as a name. It has no effect on any result, though. FCS's operatorName has no OR production, so FCS rejects `(or)`, and docs/fcs-divergences.md records this as a deliberate divergence with no differential coverage. The print round trip also has FCS judge every text. No comparison the project makes can come out wrong, so this is an overstated comment and claim: R4, not R2.

## 3. Comments that are wrong after this change, or that describe the change

R4: tidiness. In `19dec1ccd`, at `crates/cst/tests/all/common/normalised_ast/model.rs:2349`.

**What goes wrong.** No input gives a wrong result from these. (1) The doc on `impl Debug for Segment` says a manifest "reads as it did when a segment was a bare `String`", which is history that AGENTS.md rules out of comments. (2) parser_diff_types.rs:1294-1295 says the normaliser "strips a single surrounding backtick pair per segment" for `global` type paths. This commit deleted that strip from `fcs_syn_long_ident_segments`, and `global` now comes from its OriginalNotation trivia as a Notation. (3) from_fcs.rs:1687-1688 calls `fcs_syn_ident_name` the analogue of `fcs_syn_long_ident_segments`' per-segment rule. The two rules now differ: one strips backticks and drops the kind, the other keeps the kind and reads HasParenthesis. (4) The doc on `name_path` in print_roundtrip/lower.rs says a module's or attribute's path is an `Ident list`. An attribute's TypeName is a `SynLongIdent` with trivia, so `[<global.System.Obsolete>]` does carry OriginalNotation "global", and it lowers as the name `global` instead of declining.

**Evidence.** model.rs:2349-2350, "so a manifest that pins a path of names reads as it did when a segment was a bare `String`". The diff of from_fcs.rs removes the `strip_prefix('`')` block from `fcs_syn_long_ident_segments`; `fcs_segment` has no strip. The doc on `fcs_attribute` in from_fcs.rs says "`TypeName` is a `SynLongIdent`". lower.rs:746 lowers it with `name_path(&a.type_name)`, whose doc reads "A module's or attribute's path, an `Ident list` the normalised tree spells as text."

**Suggested fix.** Reword (1) to the present reason: a name prints as its bare text to keep manifests short. Delete the last sentence of the parser_diff_types.rs comment. Drop the "analogue" sentence in from_fcs.rs. In `name_path`, say that attribute names are held as text and so do not tell `global` from ``global``.

**Second reader.** All four comments check out. (1) model.rs:2349-2350 says a manifest "reads as it did when a segment was a bare `String`", which is a delta from an earlier version and AGENTS.md rules that out. (2) parser_diff_types.rs:1294-1295 says the normaliser strips a single backtick pair per segment. The commit removed that strip from fcs_syn_long_ident_segments, and `global` in a type path now comes from its OriginalNotation trivia as a Notation. (3) from_fcs.rs calls fcs_syn_ident_name the analogue of fcs_syn_long_ident_segments' per-segment rule. The two now differ: the first strips backticks, ignores HasParenthesis and returns a plain String, while fcs_segment keeps the kind and does not strip. (4) name_path's doc, new in this commit, calls an attribute's path an `Ident list`. fcs_attribute's own doc says TypeName is a SynLongIdent, and pars.fsy `path` gives `global` OriginalNotation trivia. The commit message does leave attribute names out of the claim, so only the comment is wrong, not the behaviour against the claim. This is hygiene only.

