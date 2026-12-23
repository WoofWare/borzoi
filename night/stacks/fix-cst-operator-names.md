# Fix what the review found in `cst-operator-names`

Stack `fix-cst-operator-names`. Branch: `claude/night/fix-cst-operator-names`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/cst-operator-names.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/cst-operator-names` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/cst-operator-names
    git switch -c claude/night/fix-cst-operator-names FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of cst-operator-names`, so the coordinator knows you have finished.

## 1. FS1208 is silently dropped when the operand is an integer glued to `..`, so `[++1..3]` is accepted without error

R2: wrong on contrived input. In `41abc8a86`, at `crates/cst/src/parser/expr_op.rs:975`.

**What goes wrong.** Inputs: `let r = [++1..3]`, `let r = ++1..3`, `for i in .-0..n do ()`, `[~-1..3]`, and the spaced `++ 1..3`.

FCS splits `INT32_DOT_DOT` into `INT32 1` and `DOT_DOT`, reduces `PLUS_MINUS_OP minusExpr` (or `PREFIX_OP atomicExpr`) over `1`, and reports FS1208 at the `1`.

We build the prefix application inside the range and record no error, so the file counts as clean. Before this commit the `++` and `.-` forms were rejected, because those operators did not start an expression. This is therefore a new wrong accept. `[~-1..3]` was already accepted and is part of what #1639 set out to fix.

It contradicts the commit's claim that FS1208 is reported exactly when IsValidPrefixOperatorUse refuses the spelling. I traced this by reading and did not run it.

**Evidence.** - expr_op.rs:975-980 takes `end = self.prev_significant_raw_end().filter(|&end| end > operand_start)` and returns without an error when that is `None`.
- expr_app.rs:165 `prev_significant_raw_end` looks only at `raw_tokens.items(..self.raw_pos)`.
- lexfilter/predispatch.rs:128 splits the raw `IntDotDot` token (`1..`) into a filtered `Int` with span `start..end-2` and a `DotDot`.
- cursor.rs `bump_into` advances `raw_pos` only while `raw_tokens.span(raw_pos).end <= span.end`. Its doc says of a split token: "Don't advance until the final sub-piece". After the `1` is bumped, `raw_pos` still sits on `1..`.
- The last significant raw token before `raw_pos` is then the operator itself. Its end is <= `operand_start`, so the filter gives `None` and the function returns.
- Both callers (parse_minus_expr's prefix arm and parse_prefix_op_app) call it straight after parsing the operand, before the `..` is bumped.
- The grid's FORMS have `@1`, `@ 1` and `@1.0`, but no operand followed by `..`, so no cell sees this.

**Suggested fix.** Use `self.raw_consumed_end` as the span's end (the high-water mark of emitted source, which decls_repr.rs:491 already uses this way) and delete the early return. Both callers have already checked that an operand is present. Add `[++1..3]` and `[~-1..3]` to the unit table, or a `[@1..3]` form to the grid.

**Second reader.** Traced and could not refute. `1..` is one raw IntDotDot. predispatch.rs splits it into a filtered Int (span end-2) and a DotDot. bump_into advances raw_pos only while the raw token's end <= the filtered span's end, so after the `1` is bumped raw_pos still sits on `1..`. prev_significant_raw_end scans items(..raw_pos) and returns the operator's end, which is <= operand_start. The filter gives None, and push_invalid_prefix_operator_error returns silently. Both callers (the prefix arm of parse_minus_expr, and parse_prefix_op_app) call it before the `..` is bumped, and no later check adds the error. FCS does the same INT32_DOT_DOT split, folds a sign only for `+` and `-`, and reports FS1208 in the semantic action for `PLUS_MINUS_OP minusExpr` and for PREFIX_OP. `++`, `.-` and `~-` all fail IsValidPrefixOperatorUse. The parent's op_is_minus_expr_prefix did not admit `++` or `.-`, so accepting those is new. It contradicts the commit's claim that FS1208 is reported exactly when that function refuses the spelling. No grid form or unit case puts `..` after the operand. The FCS side is read from source, not run; `fcs-dump ast` on `let r = [++1..3]` would confirm it.

## 2. A raw `and! … in` followed by its body on a new line is accepted; FCS rejects it

R2: wrong on contrived input. In `f3ce54d46`, at `crates/cst/src/parser/expr_atom.rs:899`.

**What goes wrong.** Source: "let v =\n    a + let! x = m in and! y = n in\n    x\n". The operand's `let!` and `and!` are raw (the head context is the vanilla context of `a`). After the second raw `in`, `x` sits at the block's column, so LexFilter pops the vanilla context and inserts OBLOCKSEP before `x`. FCS then has `AND_BANG … IN . moreBinders` with lookahead OBLOCKSEP. That rule has no opt_OBLOCKSEP, and neither moreBinders nor typedSequentialExprBlock can start with OBLOCKSEP, so FCS reports a syntax error (inferred from pars.fsy and LexFilter.fs, not run). Our loop does `continue` after the raw `and!`, consumes the BlockSep at the top of the next iteration, parses `x` as the body and reports no error. Before this commit the input was rejected.

**Evidence.** pars.fsy:4209 `| AND_BANG ceBindingCore EQUALS typedSequentialExprBlock IN moreBinders` has no opt_OBLOCKSEP; the head rule at 4607 (`… IN opt_OBLOCKSEP moreBinders …`) and the OAND_BANG rule at 4222 both have one. LexFilter.fs:1872 pops CtxtVanilla when tokenStartCol <= its column, and 1916-1929 inserts OBLOCKSEP at the block column on a later line. parse_let_or_use_bang's loop starts with `if matches!(self.peek(), … Virtual::BlockSep) { self.bump_into(ERROR) }`, and the raw `AndBang` branch ends with `self.close_binder_binding(); continue;`. The commit's tests cover `and!` only with the body on the same line, or with no `in`.

**Suggested fix.** After a raw `and!` binding, do not consume a following `Virtual::BlockSep`: go straight to the check for another raw `and!`, then the body. `parse_bare_seq_body` then reports the missing body. Add the source above to `diff_non_block_bang_binders_rejected`.

**Second reader.** I could not refute this. LexFilter: `a` pushes CtxtVanilla at column 4, so `let!` and `and!` get blockLet=false and stay raw. Each `in` pops its CtxtLetDecl and is returned as IN. `x` at column 4 on a later line pops CtxtVanilla (tokenStartCol <= column). It then meets CtxtSeqBlock(NotFirst, col 4), and OBLOCKSEP is inserted. pars.fsy:4209 `AND_BANG ... IN moreBinders` has no opt_OBLOCKSEP, and the pinned grammar copy agrees. Neither moreBinders nor typedSequentialExprBlock can start with OBLOCKSEP, so FCS must report a syntax error. Our lexfilter mirrors these rules. In parse_let_or_use_bang the raw `and!` arm does `continue`, the loop top consumes Virtual::BlockSep, and `x` parses as the body. require_raw_binder_in is satisfied, so no error is reported. Before the commit this was rejected. The commit's rejection tests only cover `and!` without `in`. The FCS side is read from the grammar, not run; one assert_parse_verdicts_match on the source would confirm it.

## 3. `decl_expr_keyword` gained only the raw `let!`/`use!`, so an offside one after a prefix operator is still accepted

R2: wrong on contrived input. In `f3ce54d46`, at `crates/cst/src/parser/expr.rs:1657`.

**What goes wrong.** Source: "let r =\n    -\n    let! x = a in x\n". `-` is infix for LexFilter and its operand is on the next line, so a SeqBlock is pushed and the `let!` arrives as `Virtual::Binder` (FCS's OBINDER). FCS's `MINUS minusExpr` cannot start with OBINDER, so it is a syntax error (inferred from source). Ours: `maybe_warn_keyword_after_prefix` asks `decl_expr_keyword(Virtual::Binder)`, gets None and reports nothing. `peek_is_expr_start` admits `Virtual::Binder`, and the expression parses cleanly. The wrong acceptance predates this commit, but the commit extends this very table so that bang binders are rejected after a prefix, and it covers only one of the two spellings.

**Evidence.** decl_expr_keyword has `Raw(Token::Let) | Virtual(Virtual::Let) => "let"`, and likewise both spellings for lazy and assert, but only `Raw(Token::LetBang) => "let!"` and `Raw(Token::UseBang) => "use!"`. expr_start_at has `Some((Ok(FilteredToken::Virtual(Virtual::Binder)), _)) => true`. LexFilter.fs:2335 pushes a CtxtSeqBlock after an infix token whose operand is on another line, and 2170-2174 emits OBINDER under a CtxtSeqBlock. pars.fsy's minusExpr has no BINDER or OBINDER alternative.

**Suggested fix.** Add a `FilteredToken::Virtual(Virtual::Binder)` arm to `decl_expr_keyword`, as `Virtual::Let` has, and add the source above to `diff_non_block_bang_binders_rejected`.

**Second reader.** I could not refute this. `-` is infix to LexFilter and its operand is on another line, so a CtxtSeqBlock(NoAddBlockEnd) is pushed and `let!` becomes OBINDER / Virtual::Binder. minusExpr has no OBINDER alternative, so FCS rejects it. Ours: decl_expr_keyword has no Virtual::Binder arm, so maybe_warn_keyword_after_prefix is silent. peek_is_expr_start admits Virtual::Binder, and parse_let_or_use_bang takes the non-raw path and parses cleanly. No other guard fires. The function's own comment says both spellings count "so neither slips through", and the commit says bang binders after a prefix operator stay rejected, as FCS has them. The leniency is not in the plan's list of known leniencies; only `do`/`do!` are noted as lenient in a code comment. The wrong acceptance predates the commit, as the report says. The FCS side is inferred from source; a parse-verdict differential on the source would confirm it.

## 4. A valid extra `interface` gets a false parse error when an undented closer in the value already closed the `with` block

R2: wrong on contrived input. In `316c578c5`, at `crates/cst/src/parser/expr_atom.rs:1873`.

**What goes wrong.** Input (derived by reading both lex filters; I ran nothing):

let x =
    { new T() with X = (1
      )
      interface I }

`with` is at column 14, so its CtxtWithAsLet is anchored there. The `)` at column 6 queues ODUMMY(RPAREN) at column 6. That pops the RHS block and then the WithAsLet (6+1 <= 14), so FCS inserts the `with` block's own OEND at the `)`. The `interface`, aligned with `new`, then gets an OBLOCKSEP. FCS's stream is `OWITH X = (1) OEND OBLOCKSEP OINTERFACE_MEMBER I`, the same tail as the accepted test `diff_ast_obj_expr_value_binding_then_offside_interface`, so FCS accepts it.

Our stream has the same virtuals, but the End's span is the `)`. `with_block_closed_before_interface` steps back over the BlockSep, finds the End before the keyword and not spelt `end`, and returns false. We then report "unexpected keyword `interface` in object expression". Before this commit the program parsed cleanly.

The member form fails the same way when the closer is left of `new`:

    { new T() with
        member _.M () = (1
    )
      interface I }

**Evidence.** The helper only counts closes with `span.start >= keyword.start` (line 1890) or an `End` whose source text is `end`. Its doc claims "A block that a layout boundary closes is closed at the offside token; a close placed earlier is an inner construct's".

FCS LexFilter.fs: 1701-1716 queues ODUMMY at a balancing closer. 2023-2026 pops CtxtWithAsLet and inserts OEND when `tokenStartCol + 1 <= offsidePos.Column` for ODUMMY of a closer. The `with` dispatch (about 2386-2408) anchors at `with` when the first binding is on the same line.

Our filter mirrors this: interp_parens.rs queues a Dummy with the closer's span, offside_pops.rs:683-690 emits `insert_token(Virtual::End, tt)`, and lexfilter/mod.rs:3008 gives the virtual `tt.span`.

The new grid's two offside `CLOSED_INSIDE` cells both close on the value's own line, so no cell has a closer on a line of its own.

**Suggested fix.** Drop the position test. Have `parse_obj_expr_value_bindings` return whether it consumed the block's own `Virtual::End`, and report only when it did not. Drop the check for member blocks, which the message says are already rejected without it. Add the two inputs above to the grid.

**Second reader.** I could not refute this. In FCS, the `with` at column 14 is followed by X on the same line, so CtxtWithAsLet is anchored at column 14. The `)` at column 6 balances its CtxtParen and queues ODUMMY(RPAREN). That pops the NoAddBlockEnd blocks and the Vanilla, then CtxtWithAsLet (6+1 <= 14), which inserts OEND at the `)`. The dummy adds no OBLOCKSEP, because RPAREN is a seq-block continuator. `interface` at column 6 then aligns with `new` and gets OBLOCKSEP. The tail is OEND OBLOCKSEP OINTERFACE_MEMBER, which `objExprBindings opt_OBLOCKSEP opt_objExprInterfaces` accepts, as in the existing offside-interface test. Our filter does the same: the Dummy carries the closer's span, and `insert_token(Virtual::End, tt)` copies it. In `with_block_closed_before_interface`, the End starts before the keyword and its text is `)`, not `end`. The walk goes past it to a raw token and returns false, so we report a false error. No other guard intervenes. This breaks the commit's own promise that an interface on its own offside line stays clean. The layout is contrived, so R2 is right. Adding the input as a grid cell and running it against FCS would confirm it.

## 5. A known-divergence cell now passes whatever goes wrong in it, though `grade_cell` says it is excused for one divergence only

R3: a test checks less than it claims. In `5a1778a05`, at `crates/cst/tests/all/parser_diff_brace_body_grid.rs:155`.

**What goes wrong.** The commit made `sweep` ignore every caught panic from a cell in `known`. For such a cell (35 of them at this commit, `let x = { A = 1; base = b }` at the head of the branch), the sweep would still pass if our parser panicked, rejected something FCS accepts, or swallowed the following `let after = 1`. `grade_cell`'s own doc says the last of these must fail even for a known cell.

**Evidence.** The `Err(_)` arm now reads `if !is_known { … failures.push(first_line); }`; before the commit it pushed unconditionally. The unchanged docs say `OnlyFcsRejects` is "the one divergence a known cell may show" (lines 44-45) and "whatever the verdicts, every declaration FCS keeps from [`AFTER`] on must be one of ours … the divergence a known cell is excused for is about its brace, not about the declaration after it" (lines 52-57).

**Suggested fix.** Have `grade_cell` return the tree divergence as an `Outcome` a known cell may show, and push every caught panic as a failure again. Otherwise, correct the two doc comments to say that nothing about a known cell is checked except that it still diverges.

**Second reader.** The commit changed the Err arm of `sweep` to push a failure only when `!is_known`. grade_cell signals every other problem by panicking: we reject what FCS accepts, `after` is lost, the trees diverge, or our parser panics. All of these are now ignored for a known cell. The docs left on Outcome::OnlyFcsRejects ("the one divergence a known cell may show") and on grade_cell ("panicking on a divergence no cell may show", and a known cell is excused for its brace, "not about the declaration after it") are contradicted. The commit did change sweep's own doc to say "in any way", so the loosening was deliberate, but the lost-`after` check no longer works for known cells. By my count the known list at the commit is 42 cells (6 contexts times 7 names), not 35, which does not change the finding. At the branch head only one cell is known, so the effect is small.

## 6. `FIRST_EXPRS` says it holds every form that can head a brace body, but leaves out several `atomicExpr` forms

R3: a test checks less than it claims. In `5a1778a05`, at `crates/cst/tests/all/parser_diff_brace_body_grid.rs:268`.

**What goes wrong.** The commit claims FS0609 for "every `appExpr` form that can head a brace body", and the grid that supports it is documented as "of every form that can head a body". It has no cell for a type-parameter head (`seq { 'T.M = b }`), a dynamic lookup (`seq { a?b = c }`), `struct (a, c)`, `null`, `begin a end` or an interpolated string. A regression that sent one of these heads back to the computation-expression path, as `_.M` and `?x` were before this commit, would leave the sweep green. I found no wrong answer for these forms by reading; only the coverage claim is wrong.

**Evidence.** FIRST_EXPRS lists 30 entries, none of them these. pars.fsy's atomicExpr has `QUOTE ident`, `atomicExpr QMARK dynamicArg` (5454) and `STRUCT LPAREN tupleExpr rparen`, and atomicExprAfterType has `interpolatedString`, `NULL` and `beginEndExpr`. All of them are appExprs that can precede `=` in `recdExprCore`.

**Suggested fix.** Change the comment to say the list is a sample of the forms, or add the six missing heads to the array.

**Second reader.** The FIRST_EXPRS doc says the non-long-identifier heads are "of every form that can head a body", and the only omissions it admits are `if`, `fun` and `lazy`. The array has no type-parameter head (`QUOTE ident`), dynamic lookup (`atomicExpr QMARK dynamicArg`), `struct (…)`, `null`, `begin … end` or interpolated string. pars.fsy has each as a separate atomicExpr or atomicExprAfterType alternative, so each can precede `=` in recdExprCore. The 7 operator names and the later-added `base` don't cover them, and a grep of the cst tests for several of these heads before `=` in a brace found none. The coverage claim is therefore false and a regression in one of those heads would leave this sweep green. I found no wrong answer for these forms, and the report claims none.

## 7. The near-miss test claims an empty-gap quotation pair stays an error, but never tests it, and it is a valid operator

R3: a test checks less than it claims. In `e68a3d119`, at `crates/cst/src/parser/tests/expressions.rs:2729`.

**What goes wrong.** `(<@@>)` is the pair with nothing between its markers. The test's doc says "a mismatched pair, an empty-gap pair, and a pair split by a comment or a line break stay errors". The source list has two mismatched pairs, a comment and a line break, and no empty-gap case. If one were added the assertion would fail: `<@@>` lexes as one custom operator, so `(<@@>)` parses cleanly as an operator name, in FCS too. `(<@@@@>)` is the same.

**Evidence.** The sources in `paren_operator_value_quotation_near_misses_are_errors` are `(<@ @@>)`, `(<@@ @>)`, `(<@ (* c *) @>)` and the line-break form.

lexer/mod.rs:713 `Op` regex `[.$?]?[!%&*+\-/<=>@^|~$][!$%&*+\-./<=>?@^|~:]*` matches all of `<@@>`, longer than the `<@@` token. classify.rs:747 `is_paren_operator_name` accepts any `Token::Op` but `*`.

FCS lex.fsl:981 lexes the same run as INFIX_COMPARE_OP, which `operatorName` takes.

**Suggested fix.** Delete "an empty-gap pair" from the doc comment.

**Second reader.** The doc comment says an empty-gap pair stays an error, but the source list has only two mismatched pairs, a comment and a line break. With nothing between the markers the text is `<@@>`. The `Op` regex matches all four characters, longer than the `<@@` token, and `is_paren_operator_name` accepts any `Token::Op` except `*`. So `(<@@>)` parses cleanly as an operator name. FCS's lex.fsl also reads the run as one INFIX_COMPARE_OP. The claim is both untested and false. The product code itself is right.

## 8. Four comments say a loop's `do` is never read as an expression, which this commit makes false; the new test's comment narrates the change

R4: tidiness. In `d3e97381c`, at `crates/cst/src/parser/expr_op.rs:142`.

**What goes wrong.** For `while a + do ()` and `for x in a + do ()`, the infix gate now returns `Rhs::Present` on `Virtual::Do`, and `parse_minus_expr` dispatches the loop's own `do` to `parse_do_expr`. A reader of the loop code is told this cannot happen.

**Evidence.** - expr_op.rs:142-144: "The `do` of a `while`/`for` loop never reaches this dispatch".
- expr.rs:1468-1472: the loop's `do` "never reaches this predicate ... (the `do` is no tuple/range/infix/app-arg continuation)".
- expr_control.rs:999-1000 and 1105-1106: "`parse_expr` stops at the `Virtual::Do` (no expr production consumes it)".
- The new arm in `is_expr_start_at` admits `Virtual::Do | Virtual::DoBang`.
- parser_diff_compexpr.rs:1155: "the infix gate now takes the loop's own `do` as the operand". AGENTS.md asks that comments describe the current state, not the change.

**Suggested fix.** Qualify the four comments with "unless the condition ends in an infix operator, whose operand the `do` then is", and drop "now" from the test's comment.

**Second reader.** For `while a + do ()` the token after `+` is Virtual::Do. is_expr_start_at now returns true for it, so peek_infix_continuation gives Rhs::Present, and parse_minus_expr dispatches the loop's own `do` to parse_do_expr. The commit message says the same. These comments are therefore false for such input: expr_op.rs ('The `do` of a `while`/`for` loop never reaches this dispatch'), expr.rs ('never reaches this predicate'), and both in expr_control.rs ('no expr production consumes it'). The commit edited a nearby comment in expr.rs but left these. The test comment's 'the infix gate now takes' is phrased as a change, which AGENTS.md asks comments to avoid. Comments only; no wrong answer.

## 9. The divergences doc and several comments still say invalid prefix operators are undiagnosed or not taken

R4: tidiness. In `41abc8a86`, at `docs/fcs-divergences.md:124`.

**What goes wrong.** `let x = ??+p` now reports FS1208 over FCS's tree, but the doc says we give no such diagnostic. `let x = -/ p` now takes the prefix branch, but the comment above that branch says `-/` is excluded.

**Evidence.** - docs/fcs-divergences.md:124-126: "Invalid prefix-operator shapes not diagnosed — shapes like `??+` parse via the normal grammar rule; FCS emits an \"invalid prefix operator\" diagnostic we don't model at the parser layer." The grid's class list includes `??+`, whose FS1208 cells moved to `both-reject(FS1208)`.
- expr_op.rs:397-400: "Only the exact eligible operator-text set ... `-_op`, `-/`, etc. are explicitly excluded by FCS's grammar carve-out". `op_text_is_minus_expr_prefix("-/")` is true, since its head byte is `-`.
- expr_op.rs:314: "with the op exactly `^`", directly above the arm guarded by `op_text_is_at_hat`, which also takes `@` and `^^`.
- classify.rs:414, the doc of `raw_starts_minus_expr`, still lists only `+`, `+.`, `-.`, `%` and `%%`.

**Suggested fix.** Delete the bullet in docs/fcs-divergences.md, the "Only the exact eligible ..." sentence and the "exactly `^`" qualifier. Replace the spelling list in the `raw_starts_minus_expr` doc with the class names.

**Second reader.** Each stale text is still at the head and is contradicted by the code. docs/fcs-divergences.md says shapes like `??+` are not diagnosed, but the grid manifest has `"??+p" both-reject(FS1208)`. The comment above the prefix arm says only an exact set qualifies and that `-/` is excluded by FCS's grammar. op_text_is_minus_expr_prefix("-/") is true because its head byte is `-`, and FCS's PLUS_MINUS_OP takes it too. The `^expr` comment says 'with the op exactly `^`' directly above an arm guarded by op_text_is_at_hat, which also takes `@` and `^^`. The raw_starts_minus_expr doc still lists only `+`, `+.`, `-.`, `%` and `%%`. Documentation only.

## 10. The member-signature gate says it mirrors the parser's operator-name test exactly, but it still admits `( & )`

R4: tidiness. In `ddc48c6b6`, at `crates/cst/src/parser/decls_sig.rs:846`.

**What goes wrong.** Input: `let inline f (x: ^T) = (^T : (static member ( & ) : ^T * ^T -> ^T) (x, x))`. The token-only gate returns true for `( & )`, while `peek_operator_head` now returns `None` for it, so `parse_member_sig` reports the error instead. The input is still rejected, so no answer is wrong. Only the stated invariant is false.

**Evidence.** - decls_sig.rs:845-851 says the gate "must mirror [`Parser::peek_operator_head`] / [`Parser::at_paren_op_value_pat`] ... *exactly* (same operator set ...)".
- The arm at line 879, `Some(t) if is_paren_operator_name(&t) || ...`, only checks that an `RParen` token follows, with no adjacency test for `&`.
- The comments there name exceptions only for the `.. ..` pair and the quotation pairs.
- The commit message acknowledges the over-admission, but the code does not.

**Suggested fix.** Add one sentence beside the operator-name arm: a `&` with trivia before its `)` is also admitted here and fails in `parse_member_sig`.

**Second reader.** The gate's comment says it must mirror peek_operator_head / at_paren_op_value_pat 'exactly' and warns against over-accepting. Its operator arm admits any is_paren_operator_name token followed by RParen, and that includes Token::Amp with trivia before the `)`. paren_op_value_len_at now returns None for `( & )`. The comments beside the arms note exceptions only for `.. ..` and the quotation pairs. The commit message admits the over-admission, but the code comment does not. The input is still rejected in parse_member_sig, so only the stated invariant is false.

## 11. The claim covers any infix right operand with an explicit `in`, but one on the line after the operator is still rejected

R4: tidiness. In `f3ce54d46`, at `crates/cst/src/parser/expr_op.rs:1511`.

**What goes wrong.** Source: "let v =\n    a +\n    let! x = m in x\n". This is a `let!` with an explicit `in` as an infix operator's right operand, which the commit message says parses to FCS's tree. LexFilter opens a block after a trailing infix operator, so the binder is `Virtual::Binder`. `is_expr_start_at` has no arm for that, and `is_operand_terminator_at` does not list it, so `peek_infix_continuation` returns None. The `+` is left for recovery and we report a parse error. FCS accepts it through `OBINDER …` as a declExpr operand (inferred from source).

**Evidence.** The commit message says: "A `let!` or `use!` binder with an explicit `in` … parses to FCS's tree as an infix operator's right operand" and "As an infix operand or a guard, the keyword, its `in` and each `and!` stay raw". is_expr_start_at has arms for `Raw(LetBang | UseBang)`, `Virtual::Let` (whose comment describes exactly this `&&`-at-end-of-line layout), `Virtual::Lazy | Assert` and `Virtual::Do | DoBang`, then `_ => false`. The new arm's comment says it is "kept symmetric with `peek_is_expr_start`'s arm", but that function also admits `Virtual::Binder`.

**Suggested fix.** Narrow the claim in the commit message and in docs/parser-plan.md to an operand on the operator's own line, and leave the offside form to #1395.

**Second reader.** The behaviour is as described. After a trailing `+`, LexFilter pushes a block, so the binder is Virtual::Binder. is_expr_start_at has arms for Virtual::Let, Lazy, Assert, Do and DoBang but not Binder. The next token is not BlockBegin, and is_operand_terminator_at does not list Binder, so peek_infix_continuation returns None and the `+` is left as an error. FCS accepts it through OBINDER as the right declExpr. The rejection alone would only be a decline. What fails is the commit's unqualified claim that a `let!`/`use!` with an explicit `in` parses "as an infix operator's right operand", and its statement that as an infix operand the keyword stays raw. The form is not listed under "Outside the claim". So this is an overstated claim, not a wrong answer. The new code comment calling the arm symmetric with peek_is_expr_start is also only true of the raw spelling.

## 12. docs/fcs-divergences.md still lists `let!`/`use!` operands as unsupported and cites a test this commit renamed

R4: tidiness. In `f3ce54d46`, at `docs/fcs-divergences.md:127`.

**What goes wrong.** A reader checking whether `a + let! x = m in x` parses finds it in the divergence catalogue as an unsupported form, pinned by a test that no longer exists. The commit updated the matching entry in docs/parser-plan.md but not this one.

**Evidence.** Lines 127-138: "Non-block inline `use … in` and `let!`/`use!` operands are unsupported … (2) The bang binders `let!`/`use!` surface as a raw `Token::LetBang`/`UseBang` and are not dispatched (`non_block_bang_binders_reject_without_panicking`); they need the raw-`BINDER … IN` production with `and!` grouping." The commit dispatches them in `parse_minus_expr` and renames that test to `non_block_bang_binders_parse_with_in`.

**Suggested fix.** Delete case (2) and drop `let!`/`use!` from the entry's title, leaving only the `use … in` case.

**Second reader.** At the head of the branch docs/fcs-divergences.md:127-138 still titles the entry "Non-block inline `use … in` and `let!`/`use!` operands are unsupported". It says the bang binders "are not dispatched" and cites `non_block_bang_binders_reject_without_panicking`. parse_minus_expr now dispatches raw LetBang/UseBang, and that test was renamed to non_block_bang_binders_parse_with_in. git grep finds the old name only in this doc and in one stale comment. The commit updated docs/parser-plan.md but not this file.

## 13. Four parser comments still say raw bang binders are not parsed

R4: tidiness. In `f3ce54d46`, at `crates/cst/src/parser/expr_op.rs:212`.

**What goes wrong.** The comments contradict the code beside them. (a) expr_op.rs:212-214 says the bang forms are "likewise not dispatched (deferred reject-without-panic, `non_block_bang_binders_reject_without_panicking`)", about 40 lines below the arm that dispatches them, and names a test that no longer exists. (b) expr.rs:1477-1479 says the raw BINDER form "is not an expr starter here (it isn't parsed yet)", a few arms above the new arm that returns true for it. (c) expr_atom.rs:2374-2378 says a `(` opening `{ (let! …) }` "is *not* routed" to the appExpr path. (d) The doc of `parse_let_or_use_bang` says "Caller must have verified `peek()` is `Virtual::Binder`", but `parse_minus_expr` now also calls it on a raw keyword.

**Evidence.** `parse_minus_expr` matches `Virtual(Virtual::Binder) | Raw(Token::LetBang | Token::UseBang)` and calls `parse_let_or_use_bang`. `expr_start_at` has `Raw(Token::LetBang | Token::UseBang) => true`. `raw_after_lparen_starts_expr` now lists `Token::LetBang | Token::UseBang`, so `is_expr_start_at` is true for `(let!` and `classify_brace_body` returns `AppExprHead` for `{ (let! x = m in x) }`.

**Suggested fix.** Delete the sentences in (a) and (b), drop the `{ (let! …) }` example in (c), and add the raw keywords to the precondition in (d).

**Second reader.** All four comments are stale at the head. (a) expr_op.rs:212-214 says the bang forms are "likewise not dispatched" and names a test that no longer exists, while the arm above it dispatches them. (b) The Virtual::Binder comment in expr.rs says the raw form "is not an expr starter here (it isn't parsed yet)", while a later arm in the same match returns true for it. (c) The classify_brace_body comment says `{ (let! …) }` is not routed, but raw_after_lparen_starts_expr now lists LetBang/UseBang. is_expr_start_at is therefore true and the head is AppExprHead. (d) parse_let_or_use_bang's doc still requires `peek()` to be Virtual::Binder, though it now handles and receives raw keywords. These only affect comments.

## 14. The comment says FCS rejects a line break inside the parentheses; for the quotation pair it accepts one

R4: tidiness. In `e68a3d119`, at `crates/cst/src/parser/expr_atom.rs:4497`.

**What goes wrong.** Input: `let x =\n    (<@\n      @>)\n`. We report an error, which is a sound decline. The doc on `two_token_op_name_at` now covers the quotation pairs and says "a line break inside the parentheses it rejects". Reading LexFilter, FCS passes `LPAREN LQUOTE RQUOTE` with no virtual between them and accepts the name. The divergence is therefore unrecorded: docs/fcs-divergences.md, the commit's "Left out" list and `quotation_name_near_misses_are_our_errors` name only the comment and the mismatched pair.

**Evidence.** FCS LexFilter.fs: 196 puts RQUOTE in TokenRExprParen. 1556-1574 and 1652-1662 make RQUOTE force-close the CtxtSeqBlock pushed after LQUOTE, which is NoAddBlockEnd, so nothing is inserted. 1701-1716 then balance it with the CtxtParen and return RQUOTE. The rule that could insert OBLOCKSEP is never reached, unlike for a second `..`, which is not a closer.

pars.fsy `operatorName: LQUOTE RQUOTE` then applies. No test asks FCS about the line-break form.

**Suggested fix.** Limit the line-break sentence to the range-step name, and add "or a line break" to the quotation pair's entry in docs/fcs-divergences.md.

**Second reader.** The comment is wrong for the quotation pair. In FCS, LQUOTE pushes CtxtParen and a NoAddBlockEnd block. RQUOTE is in TokenRExprParen, so it force-closes that block with nothing inserted and then balances the CtxtParen. RQUOTE is returned with no virtual token before it, even on a new line, and `opName: LPAREN operatorName rparen` with `LQUOTE RQUOTE` applies. The `two_token_op_name_at` doc now covers the quotation pairs and still says FCS rejects a line break inside the parentheses. One part of the report is overstated: docs/fcs-divergences.md already says FCS reads the two tokens 'through any trivia' and that 'any other separator' is our parse error, which loosely covers a line break. Our rejection is a sound decline, so only the comment needs fixing. Running fcs-dump on the line-break form would confirm it.

## 15. `parse_app_head_brace` still says `(+)` and `base.X` before `=` reach it and stay a computation expression

R4: tidiness. In `f0d0fe99c`, at `crates/cst/src/parser/expr_atom.rs:2898`.

**What goes wrong.** For `{ (+) = b }` or `{ base.X = b }` the doc comment tells the reader the record parser does not model the name and the brace stays a computation expression. This commit makes both records, and they no longer reach the function. Of the grid's heads, only a bare `base` still gets there as a long identifier before `=`.

**Evidence.** Lines 2898-2900: "A long identifier before the `=` reaches here only as a name the record parser does not model (`(+)`, `base.X`), and stays a computation expression."

`classify_brace_body` now returns `BraceBody::Record(RecordHead::FieldsNamedByOperator)` whenever `operator_field_name_end` is Some, before any route to `AppExprHead`. That function returns None for a lone `base`. The commit's diff does not touch this comment.

**Suggested fix.** Replace the sentence with one that names only the bare `base`, which has already reported its own error.

**Second reader.** At the branch head the doc on `parse_app_head_brace` still says `(+)` and `base.X` before `=` reach it and stay a computation expression. `classify_brace_body` calls `operator_field_name_end` before any AppExprHead route. That returns Some for `(+) =` and `base.X =`, because `unreadable` is true and `base_alone` is false, so both become `Record(FieldsNamedByOperator)`. Only a lone `base` returns None. The comment contradicts the code that f0d0fe99c added.

## 16. The recorded leniency covers fewer inputs than the code still wrongly accepts

R4: tidiness. In `316c578c5`, at `docs/parser-plan.md:280`.

**What goes wrong.** The entry, like the commit's "Left out", limits the value-block leniency to a right-hand side that "starts on its own line" and an `interface` aligned with the bindings. Two inputs outside that are also accepted while FCS rejects them:

(a) a right-hand side on the same line that starts with `if`, `match`, `let`, `try`, `for` or `while`:
    { new T() with
        X = if p then 1 else 2
        interface I }

(b) an `interface` at any column right of `new`, not only at `X`'s:
    { new T() with
        X =
            1
       interface I }

In both, the inner block closes at the `interface`, so the helper returns true, but the WithAsLet anchored at `new` stays open and FCS has no OEND.

**Evidence.** FCS LexFilter.fs 1323-1330 and 2264-2267 push the RHS block with AddBlockEnd when the next token is control flow or on another line. 2023-2026 close CtxtWithAsLet only at a column <= its anchor, which is `new`'s when the bindings start on the next line. pars.fsy `objExprBindings` needs `OWITH localBindings OEND`.

Our pushes.rs mirrors this with `is_control_flow_or_not_same_line`. `with_block_closed_before_interface` returns true on any `BlockEnd` at the keyword (expr_atom.rs:1887-1890).

**Suggested fix.** Reword the entry: for a value block, any `interface` right of `new` after a binding whose right-hand side opened a block. If the check is changed to use the block's own `End`, as suggested in the first finding, delete the value-binding half instead.

**Second reader.** Both extra inputs are accepted by the same mechanism, and the entry's wording excludes them. (a) For `X = if ...` on one line, `is_control_flow_or_not_same_line` pushes the right-hand side with AddBlockEnd. An `interface` at X's column then closes it with a BlockEnd at the keyword, and the helper returns true. (b) At column 7 the right-hand side's BlockEnd is also placed at the keyword. In both, CtxtWithAsLet is anchored at `new` (column 6), because the bindings start on the next line, and it stays open. FCS therefore has no OEND before the interface, and `OWITH localBindings OEND` fails. The entry and the commit's 'Left out' cover only a right-hand side that starts on its own line and an `interface` aligned with the bindings. The leniency is declared, just described too narrowly, so this is a documentation fix.

## 17. Comments still point at the leniency entries this commit deleted

R4: tidiness. In `316c578c5`, at `crates/cst/src/parser/expr_op.rs:416`.

**What goes wrong.** The commit removes the "Repeated sequence separators" and "Bare head `*` wildcard" entries from docs/parser-plan.md because both now report errors, and corrects the matching comment on `expr_start_at`. Its siblings still describe those inputs as accepted, and two of them send the reader to an entry that no longer exists.

**Evidence.** expr_op.rs:414-416: `- *` is "a lenient divergence (see the plan)". expr_op.rs:462 says "lenient on the FCS-offside-rejected `& *`", and 531-532 says the same of `upcast *`. `bare_head_wildcard_flags_offside_at_eof` in parser_diff_ranges.rs pins an error for `let x = - *`, `& *` and `upcast *`.

parser/tests/structure.rs:567-568: "the same already-documented \"Repeated sequence separators\" leniency that accepts `let x = a; ; b`". expr.rs:355-356 says a run `a; ; b` is reported.

tests/all/parser_diff_sig_files.rs:534 also cites the "existing repeated-separator tolerance".

**Suggested fix.** Delete the "lenient" clauses at those five places. In structure.rs, point to the remaining `val x : int = 1; val y : int` entry.

**Second reader.** The commit deletes the 'Repeated sequence separators' and 'Bare head `*` wildcard' entries from docs/parser-plan.md. expr_op.rs:416 still says `- *` is 'a lenient divergence (see the plan)', and lines 462 and 531-532 still call `& *` and `upcast *` lenient. `bare_head_wildcard_flags_offside_at_eof` pins an offside error for all three. tests/structure.rs:567-568 still cites the 'already-documented "Repeated sequence separators" leniency that accepts `let x = a; ; b`', while expr.rs says such a run is reported. The parser_diff_sig_files.rs mention is the weakest of the five, since a single trailing `;` is still absorbed, but the others are plainly stale.

## 18. The commit message says "Suites: running", so the ticket's suites have no recorded result

R4: tidiness. In `e68a3d119`, at `commit message of e68a3d119`.

**What goes wrong.** The ticket names the cst, assembly, sema and lsp suites. The message records no result for any of them, and does not list them under "Not run". Someone landing it would read the ticket as finished when nothing shows the suites passed on this commit.

**Evidence.** The message reads "Suites: running" and then "Not run: the ignored corpus sweeps and the corpus gate (per tonight's brief), and codex review." night/brief.md asks for "which test groups you ran and their results. Say plainly if something wasn't run." The other two commits give counts.

**Suggested fix.** Run the four suites on this commit and put the results in the message, or say there that they were not run.

**Second reader.** The message of e68a3d119, the branch head, reads 'Suites: running'. Its 'Not run' list names only the corpus sweeps, the corpus gate and codex review. The ticket names the cst, assembly, sema and lsp suites. The brief requires the commit body to give the test groups run and their results, and to say plainly if something wasn't run. The other two commits give counts. This is a gap in the record, not evidence that a suite fails.

