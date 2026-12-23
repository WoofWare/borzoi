# Fix what the review found in `cst-recovery-units`

Stack `fix-cst-recovery-units`. Branch: `claude/night/fix-cst-recovery-units`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/cst-recovery-units.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/cst-recovery-units` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/cst-recovery-units
    git switch -c claude/night/fix-cst-recovery-units FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of cst-recovery-units`, so the coordinator knows you have finished.

## 1. The new error also fires on a `let` with no body, anchored on a token outside the enclosing paren

R2: wrong on contrived input. In `3a76a3b31`, at `crates/cst/src/parser/expr_atom.rs:1393`.

**What goes wrong.** `let a = f (e, let x = 1) y`. The `let` is a tuple element, so it is a non-block `let`, and the `)` closes it with no ODECLEND. The lex filter swallows the `)`, and the paren's own block adds no BlockEnd. So after the binding's BlockEnd the next filtered token is the outer argument `y`. `terminated` is false and `peek_is_expr_start()` is true, so we report "expected `in` or a new line at the `let`'s column before its body" at `y`. That `let` has no body, and `y` belongs to the application outside the parens. The commit claims the error is reported when the `let` "has a body", "at the body's first token". Here there should be no such error: the drain of the `)` already reports one at the right place, and did before this commit. FCS rejects the file too, so only the extra, misplaced diagnostic is wrong. A `}` closer behaves the same way.

**Evidence.** expr_atom.rs:1392-1403: `let terminated = self.close_binder_binding(); if !terminated && self.peek_is_expr_start() { ... push_in_place_recovery_error(...) }`, with no check for a swallowed closer. expr.rs:640-659 documents `at_swallowed_seq_closer`: the `)`/`}` is removed from the filtered stream, so `peek()` cannot see it. The sibling sites guard for this: `parse_assign_rhs` (expr.rs:235), the `:=` right-hand side (expr.rs:806), `parse_open_lower_range` (expr.rs:990) and `peek_starts_range_bound` (expr.rs:1027) all test `self.peek_is_expr_start() && !self.at_swallowed_seq_closer()`. The comment at expr.rs:238-242 says a bare `peek_is_expr_start` "would see the token *past* the closer". In LexFilter.fs:2285-2292, LPAREN pushes its CtxtSeqBlock with NoAddBlockEnd. In `endTokenForACtxt`, only `CtxtLetDecl (true, _)` yields an ODECLEND. `drain_raw_up_to` (cursor.rs) already pushes "unsupported token RParen" when the body parse crosses the `)`.

**Suggested fix.** Make the condition `!terminated && self.peek_is_expr_start() && !self.at_swallowed_seq_closer()`.

**Second reader.** I could not refute this by reading. After `e` the lex-filter head is CtxtVanilla, so the tuple-element `let` has block_let=false. The `)` pops the RHS block (BlockEnd) and the LetDecl (no DeclEnd), and the `)` itself is swallowed. parse_let_equals_rhs stops at that BlockEnd and close_binder_binding eats it. claim_swallowed_in sees a raw `)`, not `in`, so `terminated` is false. peek() is then the outer `y`, and expr_start_at only looks at the filtered stream, so the new error is pushed at `y`. No guard intervenes: at_swallowed_seq_closer is not consulted here, though the sibling sites (`<-`, `:=`, open range) do consult it for this reason. The body parse then drains the `)` and reports it, as it did before the commit. In FCS the parser meets the paren's closer where it wants IN, so its error belongs at `)`, not `y`. One mitigation: our tree already took `y` as the body before this commit, and both parsers reject the file. So only an extra, misplaced and misleading diagnostic is new, on contrived input. A unit test on `let a = f (e, let x = 1) y` listing the error spans would confirm it.

## 2. Re-keyed nested-module scopes no longer match `Layout`'s columns, so the beyond-FCS exemption fails

R2: wrong on contrived input. In `c2aca24bf`, at `crates/cst/tests/all/common/recovery.rs:948`.

**What goes wrong.** `public module M =\n    let a = 1\n    )\n    let c = 2\n`. FCS stops at the `)` and drops `let c`. Our `let c` sits on the module's column past FCS's reach, so it should count as `beyond-fcs:1`, as it does without `public`. Our nested module starts at `module` (7) and FCS's at `public` (0). The re-key moves our scope to Nested(0), but the column table still has Nested(7). `is_aligned` finds no column and returns false, so `let c` is reported as 'only ours has it clean' and the file as divergent.

**Evidence.** `key_alike_by_engine_units` rewrites `Scope::Nested(at)` in every unit's scope (recovery.rs:239-248). `nested_impl_columns` builds the table from raw starts, `Scope::Nested(impl_decl_ast_range(decl).start)` (line 1067). `is_aligned` does `let Some(&body) = self.columns.get(scope) else { return false }`. That our start is `module` and FCS's is the access modifier shows in the old line for E_orderingOfAccessibilityKeyword_module01.fs (`NestedModule@87`, `nested@80/Let@144`, `nested@87/Let@144`), where `public` is at 80 and `module` at 87. Replaying the checked-in tables on this input's terminals gives `OBLOCKBEGIN moduleDefnsOrExpr recover` holding only the first `let`. `body_columns_and_alignment_follow_the_generated_layout` uses raw keys, so it cannot catch this.

**Suggested fix.** Do not move NestedModule units or scopes at all. Restricting the re-key to `Expr` units that open with `BEGIN` removes the problem.

**Second reader.** Confirmed by reading. The re-key rewrites `Scope::Nested` in both sides' unit keys, but `Layout::new(parse, ...)` builds `columns` from raw `impl_decl_ast_range` starts, and `is_aligned` returns false when the scope is missing. For `public module M =` ours starts at `module` and FCS's at `public`; the old line for E_orderingOfAccessibilityKeyword_module01.fs (87 against 80) shows it. The engine's NestedModule starts at PUBLIC, so our scope moves to a key the column table lacks. Replaying the tables on this shape shows the engine keeping only the first `let` and discarding the second after the stray `)`. So `let c` is past FCS's reach but is not found aligned, and it is reported as an offender instead of counted as beyond-fcs. The layout test uses raw keys and can't see it. The file already diverged before the commit, because the nested scopes differed, so the harm is a wrong offender and a missed exemption on contrived input, not a newly divergent file. I inferred our own tree for the stray `)` from similar cases; grading the source would settle it.

## 3. `is_abbreviation` is not pars.fsy's rule: some module abbreviations come out as a nested module plus an expression

R2: wrong on contrived input. In `87d24c0cb`, at `crates/cst/src/parser/fsyacc/units.rs:309`.

**What goes wrong.** (1) `module M =\n    A.B\n    private\n`, a buffer in mid-edit. FCS reduces the block to `opt_attributes opt_access declExpr topSeparators moduleDefnsOrExpr`, where the last child is `opt_attributes error` with no attributes and so contributes `[]`. The declaration list is `[Expr A.B]` and FCS builds ModuleAbbrev. `units` returns NestedModule@0 plus an Expr inside it. (2) `module M = A.(+)\n`: `mkSynDot` makes a `SynExpr.LongIdent`, so FCS builds ModuleAbbrev. `units` again returns NestedModule plus Expr, because `LPAREN` is not IDENT, DOT or GLOBAL.

**Evidence.** `single_expr` accepts only the 3- and 4-child alternatives, and the last check is `matches!(t, "IDENT" | "DOT" | "GLOBAL")`. In pars.fsy (pin 142fe4e6), the action is `attrDecls @ mkSynExprDecl $3 :: $5`, `opt_attributes error` returns `[]` when `$1` is nil, and `namedModuleDefnBlock` matches `[ SynModuleDecl.Expr(LongOrSingleIdent(false, …), _) ]`. `identOrOp` includes `opName`, and `mkSynDot` on an Ident returns LongIdent. Replaying the checked-in tables on hand-written terminals for (1) gives production 163 over 133 [declExpr, topSeparators, 137 (empty attributes, error)] then `oblockend`; for (2) it gives 163 over 135. The doc comment says 'by pars.fsy's rule', and the module claims its kept units are FCS's. The commit says no grid holds an abbreviation, so only five hand-written cases grade this.

**Suggested fix.** Narrow the claim: say in the doc comment that only a lone path of names and dots with nothing recovered after it is recognised, and that an operator name or an empty recovered tail is not claimed. Alternatively, accept the 5-child form when its tail is `opt_attributes error` with no attributes.

**Second reader.** Confirmed against pars.fsy. (1) `opt_attributes error` returns [] with no attributes, so `declExpr topSeparators moduleDefnsOrExpr` yields exactly [Expr A.B], and `OBLOCKBEGIN moduleDefnsOrExpr oblockend` takes the abbreviation arm. Replaying the tables gives production 163 over 133 [.., topSeparators, 137 (empty, error)]. `is_abbreviation` accepts only the 3- and 4-child forms, so it returns false. That contradicts its own doc, which says exactly one Expr with no declaration after it. (2) `atomicExprQualification: identOrOp` calls `mkSynDot`, which makes a LongIdent with altId None, so `A.(+)` is an abbreviation in FCS. The terminal check rejects LPAREN. In both cases the engine says NestedModule plus an Expr. The best defence is that the commit's closed set is the grids and the rejected corpus files, which don't hold these inputs. But the code doesn't decline outside that set, and the doc comment says 'by pars.fsy's rule' with no such limit. Only contrived input reaches it, and narrowing the comment is enough.

## 4. verdict.rs has no entry for `operatorName: FUNKY_OPERATOR_NAME`, whose action reports FS0035, and the test meant to catch a missing entry passes

R3: a test checks less than it claims. In `691fc2053`, at `crates/cst/tests/all/fsyacc_engine.rs:156`.

**What goes wrong.** Source `module TestModule\nlet (.[,]) v1 v2 = v1 + v2\n`. FCS reduces production 1184, `operatorName: FUNKY_OPERATOR_NAME`. Its action calls `deprecatedOperator` for every spelling except `.[]`, `.()` and `.()<-`, so FCS reports FS0035 and rejects the file. The engine reduces the same production, finds no entry in REPORTING, and returns a run that is not rejected and does not list the production in `value_dependent`. `Run::value_dependent` and the pinned reason therefore omit the action that caused the rejection. `verdicts_are_pars_fsy_s` still passes, because the generator and the checked-in table share the same incomplete REPORTERS list. This contradicts the commit message ("a reporting action without an entry fails it") and the module doc ("an action that calls a reporting function has an entry").

**Evidence.** pars.fsy at the corpus pin 142fe4e6, lines 7111-7114: `| FUNKY_OPERATOR_NAME { if $1 <> ".[]" && $1 <> ".()" && $1 <> ".()<-" then deprecatedOperator (lhs parseState); $1 }`. DiagnosticsLogger.fs:614-615: `let deprecatedOperator m = deprecatedWithError (...) m`, and deprecatedWithError is `errorR (Deprecated(s, m))`. REPORTERS (fsyacc_engine.rs:156-175) lists `deprecatedWithError` but not `deprecatedOperator`. verdict.rs:378-379 goes from production 1165 straight to 1188, with no 1184. The miss is already visible in fsyacc_corpus.txt:73. E_productioncoverage03.fs consists of six `let (.[,]) ...`-style bindings and is pinned `unrejected fcs(FS0035) may-raise(false) value-dependent(implementationFile ... | fileModuleImpl ... | moduleDefn ... | hardwhiteLetBindings ...)`, with no `operatorName` among the reasons.

**Suggested fix.** Add `("deprecatedOperator", false, false)` to REPORTERS, then regenerate verdict.rs and the fsyacc_corpus.txt line. Also narrow the claim to "an action that calls a function listed in REPORTERS has an entry", since the list is maintained by hand.

**Second reader.** Confirmed by reading. At the corpus pin 142fe4e6, pars.fsy:7111-7114 `operatorName: FUNKY_OPERATOR_NAME` calls `deprecatedOperator` for every spelling except `.[]`, `.()` and `.()<-`. DiagnosticsLogger.fs:614-615 defines that as `deprecatedWithError`, which is `errorR`. REPORTERS has `deprecatedWithError` but not `deprecatedOperator`, and `classify` matches whole names in the action text, so it returns None. verdict.rs goes from 1165 to 1188 with no entry for this production. The engine's `reports()` therefore returns None, so nothing goes onto `rejections` or `value_dependent`. `verdicts_are_pars_fsy_s` only compares the file with `render()`, which uses the same incomplete list, so it passes. fsyacc_corpus.txt:73 shows the result: E_productioncoverage03.fs, whose expected errors are all FS0035 from these operators, is pinned with four reasons and none is `operatorName`. This contradicts the ticket (a test that 'fails if an action that calls a reporting function has no entry'), the module doc and the commit message. The engine makes no false rejection. The harm is an incomplete table and a pinned reason that names the wrong actions.

## 5. The "no unexplained non-rejection" assertion can never fail, because every accepted run reduces a value-dependent production

R3: a test checks less than it claims. In `691fc2053`, at `crates/cst/tests/all/fsyacc_engine.rs:133`.

**What goes wrong.** `grade` returns `Unexplained` only when the engine does not reject, FCS does, `value_dependent` is empty and `uncertain_from` is None. A run with no rejection must end by reducing production 117, `implementationFile: fileNamespaceImpls EOF`; the other two alternatives need an `error` shift, which already records a rejection. Production 117 is in the table as DependsOnValues because its action calls checkEndOfFileError, so `actions` is never empty and `Unexplained` is never constructed. Example: E_productioncoverage03.fs is rejected by FCS with FS0035 from a production that has no table entry (the previous finding). That is exactly the "defect of the engine or of its table" this variant describes, yet it is graded `Unrejected` and pinned. Deleting any other entry from verdict.rs would also never trip the assertion; only the manifest diff would show it, and BORZOI_UPDATE_MANIFESTS=1 accepts that. The commit message says this property is asserted ("no file FCS rejects that the engine does not without a value-dependent or may-raise reduction to name (both asserted)") and that the grids have "none unexplained".

**Evidence.** fsyacc_engine.rs:133: `if actions.is_empty() && run.uncertain_from.is_none() { Graded::Unexplained(why) }`. verdict.rs:54: `(117, Reports::DependsOnValues { may_raise: false }), // implementationFile: fileNamespaceImpls EOF`. engine.rs pushes every DependsOnValues production onto `value_dependent`. All 107 `unrejected` lines of fsyacc_corpus.txt contain `implementationFile: fileNamespaceImpls EOF`; a grep for lines without it returns 0.

**Suggested fix.** Delete the `Unexplained` variant and the "unexplained" wording in both gradings and in the message, leaving the manifest as the record of non-rejections. If the assertion is worth keeping, exclude production 117 from `actions` unless FCS's error numbers are the end-of-file ones that checkEndOfFileError reports.

**Second reader.** Confirmed by tracing engine.rs. A run without a rejection has to reach Accept, because every Err becomes `Rejection::Failed`. That needs a reduction to `implementationFile`. Its other two alternatives (`fileNamespaceImpls error EOF` and `error EOF`) need `error` shifted. Only `pop_until_error_shifted` does that, and all its callers run after a rejection has been recorded. So every unrejected run reduces production 117. verdict.rs lists 117 as DependsOnValues, so `value_dependent` is never empty and `Graded::Unexplained` in `grade` can't be constructed. No `unrejected` line in fsyacc_corpus.txt lacks `implementationFile: fileNamespaceImpls EOF`. Finding 0 is a live example: a real gap in the table was graded `Unrejected` instead of failing. The commit message says this property is 'asserted', and the assertion is vacuous. The exact manifest still pins each such file, and a hand deletion from verdict.rs would fail `verdicts_are_pars_fsy_s`, so the report slightly overstates that part. The assertion itself still checks nothing.

## 6. `every_name_is_a_terminal` checks only the names four short sources produce, not every name the adaptor writes

R3: a test checks less than it claims. In `5565b1b96`, at `crates/cst/src/parser/fsyacc/terminals.rs:530`.

**What goes wrong.** Misspell a name in an arm those sources don't reach, for example `TokenKind::FunkyOpName => "FUNKY_OP_NAME"` or `TokenKind::LBraceBar => "LBRACEBAR"`. The test, documented as "Every terminal name the adaptor writes is one of FCS's", still passes. The engine harness then panics (`{} is not a terminal`) on the first source that uses the token.

**Evidence.** The test loops over four literals: `let x = (1)`, a short sign/interpolation/if source, a `function | null` source with yield and return, and `type T = int` with `module M = begin end`. It asserts only on `names(source)`. `token_terminals`, `virtual_terminal` and `op_terminal` write about 185 distinct names, and most of those arms (FUNKY_OPERATOR_NAME, LBRACE_BAR, WHILE_BANG, the integer suffix kinds and so on) are not reached. I compared the literals with TERMINALS by script and all are currently valid, so this is a gap in the test, not a wrong name today.

**Suggested fix.** Narrow the name and doc to "the names these sources produce are terminals", or delete the test and rely on the stream comparisons.

**Second reader.** The test's doc says 'Every terminal name the adaptor writes is one of FCS's', but it only checks the names produced by four short sources. Those sources contain no FunkyOpName, LBraceBar, WhileBang, suffixed integer, quotation and so on, so a misspelling in those arms passes this test. The match returns plain `&'static str`, so the compiler doesn't check the names either. The severity is low. No name is wrong today. A misspelling on a token found in the lex-filter fixtures or the corpus would show as a stream divergence in `fsyacc_terminals`, and `engine::tag` panics loudly on an unknown name. Those guards cover only tokens that occur in the graded sources, and they don't make this test's claim true. Narrowing the name and doc is enough.

## 7. The re-key matches a declaration we invented to a different FCS declaration, which defeats the boundary check

R3: a test checks less than it claims. In `c2aca24bf`, at `crates/cst/tests/all/common/recovery.rs:193`.

**What goes wrong.** The sweep's own case in02.fs@590: `module B` / `    let a = 3 in a + 1 |> ignore` / `    a > 4`, with the `a` after `let` deleted. FCS has one declaration, Expr@586: the whole `let … in …`, with `a > 4` as the last statement of its body. We have two: Let@586 and a separate module-level Expr@618, which is only `a > 4`. That spill is what the boundary check exists to report. `key_alike_by_engine_units` sees one Expr on each side starting inside the engine's Expr unit, so it moves our Expr@618 to 586 and treats it as FCS's Expr@586. Expr@618 disappears from the offenders. The line still says `divergent` only because our extra Let is of another kind. If our parser had dropped the head and kept only the same-kind tail, the boundary check would have passed. The commit message says every moved line is 'one declaration … keyed at two raw starts', which is false for in02.fs and in02.fsx.

**Evidence.** recovery_sweep.txt changes from `divergent 1/1/2 at:module[0]/Expr@586,module[0]/Let@586,module[0]/Expr@618` to `divergent 1/1/2 at:module[0]/Let@586`. The FCS total of 2 is the module plus one declaration, so the two Expr keys are one on each side. I replayed the checked-in tables over a hand-written terminal stream for this source: production 633 gives a single declExpr covering OLET … IDENT GREATER INT32, so offset 618 is inside FCS's expression. `alone(held, h) && alone(other, h)` (recovery.rs:226-235) tests only the kind and containment. The module header (line 32) and docs/parser-recovery-oracle.md still promise that a unit with an undamaged start 'starts on both sides', to catch 'the remains of an abandoned construct parsed as declarations of their own'.

**Suggested fix.** Narrow the re-key to its purpose: move a pair only when the engine unit is an `Expr` whose first terminal is `BEGIN`. Delete the nested-module scope rewriting, and restore the manifest lines that moved for other reasons (attributes, `public module`, `match 3`, in02). The five debris_grid lines and the 844 unclosed-`begin` cells keep their benefit.

**Second reader.** Traced and confirmed. After the deletion, 586 is the `let` and 618 is the `a` of `a > 4`. The manifest line's total of 2 is the module plus one FCS declaration, so FCS has only Expr@586, while ours are Let@586 and Expr@618. Replaying the checked-in tables gives one declExpr (production 633) covering both offsets. `alone` tests only kind and containment, so our Expr@618 moves to 586 and matches FCS's Expr. The movement `Expr@586,Let@586,Expr@618` -> `Let@586` shows this. The spilled tail was an offender of the boundary check and no longer is. `compare_units` marks damage by key, so FCS's damaged Expr@586 also exempts our tail from the shape comparison. If we had only the tail, the check would pass. Nothing else guards against it. The commit's statement that every moved line is one declaration keyed at two raw starts is false for in02.fs and in02.fsx.

## 8. `grade` keys units by an engine run over a different token stream: no `#if` symbols, and always the implementation-file grammar

R3: a test checks less than it claims. In `c2aca24bf`, at `crates/cst/tests/all/common/recovery.rs:156`.

**What goes wrong.** parser_corpus_diff and recovery_sweep grade a `.fs` file under {COMPILED, EDITING}, a `.fsx` under {INTERACTIVE, EDITING}, and `.fsi` files too. Take `#if COMPILED\nbegin x\n#endif\n`. Both trees hold the declaration: FCS starts it at `x` (19), we start it at `begin` (13). The engine lexes with no symbols, so that text is inactive and there is no engine unit to join them. The keys differ, and the file grades as a boundary divergence. Before this commit `unclosed_begin_body_start` keyed both sides at `x` whatever the symbols, so this is a regression. In the other direction, an engine unit read from the `#else` branch, or from signature text parsed as an implementation file, can re-key units of a tree it does not describe.

**Evidence.** `grade(parse, symbols, json, source)` receives the symbols but calls `key_alike_by_engine_units(&mut ours, &mut fcs, source)` (line 755) without them. `engine_units` calls `terminals::terminals(source, LanguageVersion::DEFAULT)` and runs from `IMPLEMENTATION_FILE_START_STATE` (lines 156 and 162). `terminals` lexes with `&HashSet::new()` and is documented 'with no conditional-compilation symbols defined'. The callers pass `symbols_for(path)` (recovery_sweep.rs:569) and `compiled_symbols`/`script_symbols` (parser_corpus_diff.rs:225), and both also parse signatures. The function's doc says the engine 'is read off our terminal stream', which is untrue for these calls.

**Suggested fix.** Pass `symbols` through to the lexer in `terminals`, and skip the re-key when the parse root is a SIG_FILE.

**Second reader.** Confirmed by reading. `grade` receives `symbols` but calls `key_alike_by_engine_units(&mut ours, &mut fcs, source)` without them. `engine_units` calls `terminals::terminals`, which lexes with an empty symbol set, and always starts at IMPLEMENTATION_FILE_START_STATE. recovery_sweep and parser_corpus_diff pass COMPILED/EDITING or INTERACTIVE/EDITING, and both grade .fsi files. For `#if COMPILED / begin x / #endif` the engine sees no declaration, so ours stays at the `begin` (13) and FCS's at `x` (19). FCS reports the `begin` at 13..18, and our missing-`end` error sits at the next token, after `x`, so offset 19 is undamaged and the boundary check reports a divergence. The deleted `unclosed_begin_body_start` keyed this body at `x` whatever the symbols, so it is a regression. I found no corpus line that shows it today. Grading that one source would settle the exact verdict, but the mismatch of inputs is certain. The ticket's closed set was every declaration in a graded file, and the narrowed commit doesn't exclude `#if` or signature files.

## 9. The doc of `parse_let_or_use_expr` still describes the now-rejected shape as one it accepts

R4: tidiness. In `3a76a3b31`, at `crates/cst/src/parser/expr_atom.rs:1362`.

**What goes wrong.** A reader of the function's doc is told that a non-block `let` arrives either with an explicit `Raw(In)` "or, the offside-body form, the body directly after the binding-RHS `BlockEnd`", and that `close_binder_binding` "tolerates its absence". The second shape is exactly #951's `let a = e, let x = 1\n           x`, which this commit makes an error a few lines further down.

**Evidence.** expr_atom.rs:1362-1368 is unchanged by the commit: "surfaces instead as a *raw* `Token::Let` with an explicit `Raw(In)` (or, the offside-body form, the body directly after the binding-RHS `BlockEnd`) ... claims the explicit `in` (and tolerates its absence)". The new code at 1392-1403 reports an error for that stream. The new doc on `close_binder_binding` says FCS's grammar has no production for it.

**Suggested fix.** Delete the two parentheticals, or say that a body with no `in` is reported as an error.

**Second reader.** The doc at expr_atom.rs:1362-1368 is unchanged. It still calls a body directly after the binding's BlockEnd 'the offside-body form' of a non-block `let`, and says the missing `in` is 'tolerated'. The function now reports exactly that stream as an error about 20 lines below. In the doc's defence, that stream does still arrive, and close_binder_binding does still return normally without an `in`. But the doc presents the shape as a legitimate form and never mentions the error, so it is stale. Comment only.

## 10. The new error breaks the documented meaning of `in_place_recoveries`

R4: tidiness. In `3a76a3b31`, at `crates/cst/src/parser/mod.rs:1452`.

**What goes wrong.** The field's doc says it counts constructs that "FCS's parser reduces ... without entering an error state", and gives a closed list: an unfinished operator, a guardless `when`, a pattern path ending in a dot. The commit now counts #951's error there as well. For `let a = e, let x = 1\n           x`, FCS raises a yacc syntax error (FS0010) at the `x`, so it does enter an error state. The stated reason for treating the enclosing `let` as clean does not hold for this use, and the doc was not updated.

**Evidence.** mod.rs:1452-1457: "an unfinished operator, a guardless `when`, a pattern path ending in a dot. FCS's parser reduces those without entering an error state, so they leave a binding as clean as FCS's for what follows it." expr_atom.rs:1387-1398 calls the new case "FCS's FS0010 at the body's first token" and reports it through `push_in_place_recovery_error`. In pars.fsy, `hardwhiteDefnBindingsTerminator` is `ODECLEND | recover`, and `recover` is `error | EOF`, so the case is reached only through the `error` token.

**Suggested fix.** Add this case to the field's doc with its own reason: FCS does enter an error state, but shifts `recover` and re-reads the same token as the body, so nothing is discarded.

**Second reader.** The doc at mod.rs:1452-1457 lists three constructs and justifies them by saying FCS 'reduces those without entering an error state'. The new caller at expr_atom.rs:1398 reports a case its own comment calls FCS's FS0010, which is a syntax error. In pars.fsy a raw LET needs `defnBindings IN`, and OLET needs ODECLEND or `recover` (error or EOF), so an unterminated binding followed by a body is reached only through the parser's error handling. The ticket did ask for push_in_place_recovery_error, so the behaviour is intended. The field's list and its stated reason are nevertheless no longer true of every use. Comment only.

## 11. A new test comment narrates the change ("Same tree as before")

R4: tidiness. In `3a76a3b31`, at `crates/cst/src/parser/tests/expressions.rs:3364`.

**What goes wrong.** The doc on `let_tuple_element_with_a_next_line_body_is_an_error_with_the_same_tree` ends "Same tree as before." The comment in expr_atom.rs:1390-1391 ends "so the error is an in-place one and the tree is unchanged". Once merged there is no "before" for a reader to compare with. AGENTS.md asks for comments that describe the current state, not a delta from a previous version.

**Evidence.** expressions.rs:3363-3364: "/// #951: a `let` as a tuple element after a comma, its body on the next / line: FCS's FS0010 \"Expected 'in'\" at the body. Same tree as before." AGENTS.md, "Comments": "Avoid phrasing framed as a delta from a previous version".

**Suggested fix.** Say "The tree is the one FCS recovers" in the test doc, and drop "and the tree is unchanged" from expr_atom.rs.

**Second reader.** The test doc at expressions.rs:3363-3364 does end 'Same tree as before.' That is a comparison with a previous version, which AGENTS.md ('Comments') and the night brief both rule out. The second quote is weaker: 'the error is an in-place one and the tree is unchanged' in expr_atom.rs can be read as 'the error does not alter the tree', which describes current behaviour. The finding stands on the test doc alone.

## 12. The comment credits FS0010 to the `attributes recover` action, which only ever reports FS3158

R4: tidiness. In `2b0d9acea`, at `crates/cst/src/parser/decls.rs:1378`.

**What goes wrong.** The comment, and the commit message with it, says the action of `attributes recover` "reports \"Incomplete structured construct\" (FS0010) or, at file level, \"Cannot find code target for this attribute\" (FS3158)". The action does not choose between the two. It reports FS3158 unconditionally. The FS0010 for `module M =\n    let x = 1\n    [<Obsolete>]\nlet y = 2` is the parser's own syntax error at the OBLOCKEND, raised before `recover` is shifted. The doc of the new test `attributes_at_the_end_of_a_nested_body_are_an_error` (tests/structure.rs) repeats the claim.

**Evidence.** pars.fsy, `moduleDefn`: `| attributes recover { errorR(Error(FSComp.SR.parsAttributeOnIncompleteCode(), rhs parseState 1)); [ SynModuleDecl.Attributes($1, rhs parseState 1) ] }`. FSComp.txt:1318 has `3158,parsAttributeOnIncompleteCode`. "Incomplete structured construct at or before this point" is in FSStrings.resx (`BlockEndSentence`, `Parser.TOKEN.OBLOCKEND`), the text for a syntax error at an unexpected block end.

**Suggested fix.** Say that FCS's parser raises FS0010 at the OBLOCKEND or `end` (nothing at end of file), and that the `attributes recover` action then reports FS3158. Fix the test's doc the same way.

**Second reader.** pars.fsy:1387-1389 shows that the action of `attributes recover` only calls errorR with parsAttributeOnIncompleteCode, which is FS3158 (FSComp.txt:1318), and does so unconditionally. 'Incomplete structured construct' (FS0010) is the parser's own syntax error, raised before `recover` is shifted via `error`. At end of file `recover` is shifted via EOF, so there is no FS0010 there. The comment in decls.rs says the action 'reports' FS0010 or FS3158, which is wrong. The doc of attributes_at_the_end_of_a_nested_body_are_an_error repeats it. The behaviour is right; only the attribution is wrong.

## 13. `parser-tables` claims to check the terminals' order against the tables, and does not

R4: tidiness. In `26296ab5a`, at `tools/fcs-dump/Program.fs:10782`.

**What goes wrong.** The comment says the `tokenId` and `nonTerminalId` unions "list them in index order, which the two lookups below check against the tables themselves". The commit message says names are read "checking both orders against the tables". Only the nonterminals are checked. Terminal names are whatever `tokenTagToTokenId` returns for each tag. The union's order is never used for them, and nothing compares them with a table. A tag whose lookup throws is silently written `<none>`. Someone relying on the comment after a package bump would think the terminal numbering had been cross-checked.

**Evidence.** Program.fs: `terminals` is built with `tokenTagToTokenId.Invoke(null, [| box tag |])` and `with :? TargetInvocationException -> "<none>"`, with no comparison. `unionNames` is called once, for `prodIdxToNonTerminal`. `tagOf` is called once, in the `productionToNonTerminal |> Array.iteri` check, which covers nonterminals only. On the Rust side, `productions_are_pars_fsy_s` compares only production lengths and left-hand sides, so it does not check terminal names either.

**Suggested fix.** Narrow the comment to nonterminals (union order, checked against `productionToNonTerminalTable`), and say that terminal names come from FsYacc's own `tokenTagToTokenId`, unchecked.

**Second reader.** The comment at Program.fs:10782-10784 says both unions' index order is checked against the tables by 'the two lookups below'. Only prodIdxToNonTerminal is compared, with productionToNonTerminalTable. tokenTagToTokenId is only read for names, is compared with nothing, and a throwing lookup becomes `<none>`. On the Rust side, checked_in_tables_are_fcs_s compares terminal names only with this same dump, and productions_are_pars_fsy_s checks only lengths and left-hand sides. So the claimed terminal check does not exist, in the comment or the commit message. It stays R4 rather than R3: the names come straight from FsYacc's own tag-to-token function and the `tokenId` union's order is never used, so no wrong ordering of that union could slip through. Only the wording needs correcting.

## 14. The new function was inserted between `filtered_stream_divergence` and its doc comment, so the doc now describes the wrong function

R4: tidiness. In `5565b1b96`, at `crates/cst/tests/all/common/mod.rs:2099`.

**What goes wrong.** `filtered_stream_divergence_start` returns `Option<usize>`, a byte offset, and ignores FS0058 differences. Its rustdoc now opens with "How our lex-filter's output ... first differs from FCS's: `stream@<i>` at the first differing token, else `fs0058` when the offside diagnostics differ, else `None`", which is false for it. `filtered_stream_divergence`, the function that text describes, has no doc.

**Evidence.** Lines 2099-2106 run the old paragraph ("... as [`assert_filtered_streams_match`] does.") straight into the new one ("The byte offset of our token where our lex-filter stream ...") above `pub fn filtered_stream_divergence_start` at line 2107. `pub fn filtered_stream_divergence` at line 2127 has no comment above it.

**Suggested fix.** Move the first paragraph (lines 2099-2103) back above `pub fn filtered_stream_divergence`.

**Second reader.** Confirmed at the head of the branch in crates/cst/tests/all/common/mod.rs. The paragraph describing `stream@<i>`, else `fs0058`, else `None` now runs straight into the new paragraph above `filtered_stream_divergence_start`. That function returns `Option<usize>`, a byte offset, and discards the offside diagnostics. `filtered_stream_divergence`, which the first paragraph describes, has no doc comment. Nothing behaves wrongly, so it is hygiene only.

## 15. Docs, comments and the triage tool still describe the old keys

R4: tidiness. In `c2aca24bf`, at `crates/cst/tests/all/parser_diff_unclosed_begin_grid.rs:345`.

**What goes wrong.** A reader of a divergent line looks up what a key means. The docs say it is the unit's own FCS-faithful start, but it can now be the engine unit's start. Running `explain_recovered_file` on QuotationRenderingTests.fs with that token deleted prints units under their raw keys (Let@3500), while the verdict printed below names Let@3456, which no printed unit has. The unclosed-`begin` test's comment says it checks only where 'the body's start is claimed' and that 'a declined body … makes no claim', but the claimed/declined mechanism was deleted and every cell with equal trees is now checked.

**Evidence.** parser_diff_unclosed_begin_grid.rs:315-316 and 345-346 keep the 'claimed body' and 'declined body' wording. recovery.rs:15-17 still says 'Both sides key by the FCS-faithful ranges the range audit already proves on clean files', and docs/parser-recovery-oracle.md:20-22 says the same; the commit does not touch that doc. `explain_recovered_file` (recovery_sweep.rs, near line 676) prints `fcs_units` and `our_units` without `key_alike_by_engine_units`, then prints `grade(…)`, which applies it.

**Suggested fix.** Delete the claimed/declined sentences, add one sentence on the re-key to the module header and the doc, and call `key_alike_by_engine_units` in `explain_recovered_file` before printing.

**Second reader.** All of it is in the text at the branch head. The test doc in parser_diff_unclosed_begin_grid.rs still says keys are compared 'wherever the body's start is claimed' and that 'a declined body ... makes no claim', and CLAIMED_PREFIXES still speaks of a claimed body. That mechanism was deleted, and `claimed_keys_agree_where_trees_do` now checks every cell with equal trees. The recovery.rs header and docs/parser-recovery-oracle.md still say both sides key by the FCS-faithful ranges, with no mention of the engine re-key that `grade` applies. `explain_recovered_file` prints raw `fcs_units` and `our_units` and then a `grade` verdict whose offenders carry re-keyed starts, so a key such as Let@3456 matches no printed unit. Documentation and triage output only.

