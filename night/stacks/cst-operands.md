# Prefix, infix and binder operands

Stack `cst-operands`. Branch: `claude/night/cst-operands`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** 1639 and 6 both edit parse_minus_expr_inner, and 1394 and 6 both edit is_expr_start_at and raw_after_lparen_starts_expr. 1500 depends on which operators can start an expression, which 1639 widens. 1639 and 1640 both change the parenthesised operator name and the prefix-operator grid's manifest.

**Watch out for:**

- cst-recovery-units (foundation 2), stage S1, the first commit of that stack, fixes 951: it makes close_binder_binding say whether it found a terminator, and reports from parse_let_or_use_expr. Don't edit either function here. 6 only calls close_binder_binding.
- Foundation 2's stage B1 would later pass over expr_atom.rs, expr_op.rs and cursor.rs to route direct token reads through a fence, and D2 would turn push_in_place_recovery_error into a plain push. Both wait for a decision by the maintainer, so neither is being written tonight. Both are mechanical and can be redone over this stack.
- cst-braces edits other functions of expr_atom.rs. 1055 there calls consume_paren_op_value and paren_op_value_len_at without changing them, so after both land, check `{ (~++) = b }` and `{ ( & ) = b }`. 11 there corrects one comment inside expr.rs::expr_start_at, which 1639 may edit: keep both.
- cst-lexical-diagnostics: 1059 moves other lines of prefix_operator_grid.txt. The manifest is keyed: regenerate it after the second one lands.
- docs/parser-plan.md: 6 here, 11 in cst-braces and 7 in cst-offside-patterns each edit a different entry.
- Issue 1372's unpushed branch edits decl_expr_keyword and maybe_warn_keyword_after_prefix. It is left out tonight, and whoever resumes it should rebase onto this stack.

## 1. A spaced infix operator after a bare assert is an infix

Issue: [1500](https://github.com/WoofWare/borzoi/issues/1500). Size S. Value: wrong answer contrived.

**Claim.** A same-line `assert` followed by a token that is both an infix operator and an expression start is a bare `assert` with one error at the `assert` keyword, and the operator is then read as infix. The set is `-`, any PLUS_MINUS_OP, `%`, `%%`, `&&`, `^` and other INFIX_AT_HAT_OPs, and `*`, when LexFilter does not rewrite the token to an adjacent prefix. `assert -y`, `assert & y`, `assert ! y`, `assert upcast y` and every `lazy` form stay as they are. An operand on a later line (OASSERT) is outside the claim.

**First test.** Pure Rust table in crates/cst/src/parser/tests/control_flow.rs. `let x = assert - y\n` must have an error whose span is the `assert` keyword (8..14). Today it parses with no errors. FCS reports FS0590 at `assert` (measured in the issue with `fcs-dump ast`). Use the issue's two columns as the table: the left column errors at `assert`; the right column (`-y`, `+y`, `& y`, `! y`, `~~~ y`, `upcast y`, `downcast y`) has no error. Then add an `assert` x prefix spelling x operand sweep through assert_parse_verdicts_match in tests/all/parser_diff_lazy.rs.

**Files.** `crates/cst/src/parser/expr_op.rs`, `crates/cst/src/parser/tests/control_flow.rs`, `crates/cst/tests/all/parser_diff_lazy.rs`

**Suites.** borzoi-cst

**Note.** op_is_adjacent_prefix already gives LexFilter's adjacency set. `?+` and `?-` are not in it, so `assert ?+y` should also be bare: check that against FCS.

The issue says the same holds for OASSERT. In LexFilter.fs an OASSERT always comes with a pushed block, so the grammar should shift. Measure `assert` followed by `- y` on the next line and record the answer; don't change the offside path here.

Report with push_in_place_recovery_error and check a following `let after = 2`, which main keeps today. Decide the set by operator class, not by today's list of prefix spellings, because 1639 next in this stack lets more spellings start an expression.

**What the first reader found on 1500.** `parse_lazy_or_assert` treats `assert` like `lazy`: if the next token starts an expression, it is parsed as the operand. `-`, `+`, `%`, `&&` and `^` all do, so `assert - y` is accepted as `assert (-y)`. In FCS the bare `ASSERT` production wins on those lookaheads and raises FS0590. Root cause: `crates/cst/src/parser/expr_op.rs::parse_lazy_or_assert`: the operand branch asks only `peek_is_expr_start()`. It has no arm for the lookaheads on which FCS reduces the bare `ASSERT`. `op_is_adjacent_prefix` already gives LexFilter's adjacency set. `?+` and `?-` are not in it, so `assert ?+y` should also be bare; check that against FCS.

The issue says the same holds for `OASSERT`. In LexFilter.fs, `OASSERT` always comes with a pushed block, so an `OBLOCKBEGIN` follows it and the grammar should shift. Measure `assert` followed by `- y` on the next line before changing the offside path.

Input like this keeps the next declaration on main today. Record the error so that it still does (`push_in_place_recovery_error`), and check a following `let after = 2`.

Do this before #1372: that change's keyword diagnostic is wrong for `assert - do f` until this lands.
- crates/cst/src/parser/expr_op.rs, `parse_lazy_or_assert`: `} else if self.peek_is_expr_start() {` then `self.parse_pratt_expr(u16::MAX)`, with no assert case
- fsharp/src/Compiler/pars.fsy:4429 `| ASSERT %prec expr_assert { raiseParseErrorAt ... parsAssertIsNotFirstClassValue }`
- fsharp/src/Compiler/pars.fsy:370 `%left expr_app expr_assert expr_lazy LAZY ASSERT`, above MINUS, PLUS_MINUS_OP, PERCENT_OP, AMP_AMP and INFIX_AT_HAT_OP

## 2. An invalid prefix operator reports FS1208 over FCS's tree

Issue: [1639](https://github.com/WoofWare/borzoi/issues/1639). Size M. Value: wrong answer contrived.

**Claim.** Every operator token FCS's grammar takes before an operand builds FCS's tree. FS1208 is reported exactly when `IsValidPrefixOperatorUse` refuses the spelling, or when a parenthesised PREFIX_OP name fails `IsValidPrefixOperatorDefinitionName`. The tokens are PLUS_MINUS_OP, PERCENT_OP, ADJACENT_PREFIX_OP, PREFIX_OP, and INFIX_AT_HAT_OP (which builds an index-from-end). Closed set: the operator classes of parser_diff_prefix_operator_grid. `( & )` (1640), a lone `~` (1321) and `a!p` (1059) stay outside.

**First test.** Pure Rust, in crates/cst/src/parser/tests/expressions.rs: `let x = ~-p\n` must give an 'Invalid prefix operator' error at `p`. Today `errors` is empty. FCS reports FS1208 (recorded in prefix_operator_grid.txt) at the operand's range (read from pars.fsy: `reportParseErrorAt arg2.Range`). Add rows for `let f = (~++)\n` (FS1208, definition message; accepted today) and `let x = ++p\n` (today rejected with no prefix application; FCS builds PrefixApp `++` p). Then extend the grid to compare trees where FCS's only error is FS1208, and regenerate its manifest.

**Files.** `crates/cst/src/parser/expr_op.rs`, `crates/cst/src/parser/classify.rs`, `crates/cst/src/parser/expr.rs`, `crates/cst/src/parser/expr_atom.rs`, `crates/cst/src/parser/pat.rs`, `crates/cst/src/parser/decls_sig.rs`, `crates/cst/src/parser/tests/expressions.rs`, `crates/cst/tests/all/parser_diff_prefix_operator_grid.rs`, `crates/cst/tests/manifests/prefix_operator_grid.txt`

**Suites.** borzoi-cst

**Note.** FCS reports FS1208 in a semantic action and does not enter recovery, so push it with push_in_place_recovery_error. For INFIX_AT_HAT_OP the range is the operator, not the operand. Keep raw_starts_minus_expr and op_is_minus_expr_prefix in lockstep; the comment in classify.rs says why. `f ++p` must stay infix, as the manifest records.

Every position that names an operator (value, dotted segment, binding head, member name, signature val) goes through expr_atom.rs::consume_paren_op_value, so the definition check fits there once. Recheck 1500's table with the new spellings: `assert ++ y` and `assert @ y` must stay bare. raw_starts_minus_expr is also read by decls.rs (what may follow an attribute list) and types.rs, so check those callers.

**What the first reader found on 1639.** No FS1208 exists in the parser. A PREFIX_OP application and a parenthesised `~` name are built with no validity check, so `~-p`, `.!p` and `(~++)` are accepted. `++p`, `@p` and `^^p` are rejected for an unrelated reason, with another tree. The grid on main still pins 388 'we-accept-its-tree' and 124 'both-reject' cells. Root cause: There are three places. `crates/cst/src/parser/expr_op.rs::parse_prefix_op_app` has no validity check on the operator text. `expr_op.rs::op_is_minus_expr_prefix`, with its lockstep twin in `classify.rs::raw_starts_minus_expr`, lists only the valid PLUS_MINUS_OP spellings, and only `^` starts an index-from-end, so the other spellings never reach the prefix production. The parenthesised-operator path through `classify.rs::is_paren_operator_name` accepts any `Op` text as a definition name. Regenerating the grid manifest needs FCS.

FCS reports FS1208 in a semantic action and does not enter recovery. Push it with `push_in_place_recovery_error` (cursor.rs), not a plain `errors.push`. Otherwise `parse_module_let` treats the binding as unclean and may drop the next declaration (the #1486/#1494 class).

For INFIX_AT_HAT_OP the FS1208 range is the operator, not the operand.

Keep `raw_starts_minus_expr` and `op_is_minus_expr_prefix` in lockstep; the comment in classify.rs says why.

`f ++p` must stay infix, as the manifest records. `operatorName` is one FCS production, so binding heads, member names and signature vals named `(~++)` need the definition check too.
- crates/cst/src/parser/expr_op.rs:1579 `parse_prefix_op_app` emits the op and operand, no validity check
- crates/cst/src/parser/expr_op.rs:887 doc: 'emit an "invalid prefix operator" diagnostic in FCS, which we don't model'
- crates/cst/src/parser/expr_op.rs:895 `matches!(*text, "-" | "+" | "+." | "-." | "?+" | "?-" | "%" | "%%")`
- crates/cst/tests/manifests/prefix_operator_grid.txt: "f ~-p" fcs-rejects(FS1208) we-accept-its-tree; "++p" both-reject(FS1208)
- fsharp/src/Compiler/pars.fsy:5315, 5323-5331, 5374, 5430 parsInvalidPrefixOperator; 7051 parsInvalidPrefixOperatorDefinition

## 3. ( & ) is an operator name only when & touches the )

Issue: [1640](https://github.com/WoofWare/borzoi/issues/1640). Size S. Value: wrong answer contrived.

**Claim.** `( & )` names an operator only when the `&` touches the `)`, in every position that takes a parenthesised operator name: expression, dotted segment, binding or member head, and signature `val` or member. With any trivia between them we report an error. `(&)` and `( &)` are still accepted, and no other operator's spacing changes.

**First test.** Pure Rust, in crates/cst/src/parser/tests/expressions.rs: `parse("let x = ( & ) p\n")` should have an error; today it has none and reads `&` as an operator value applied to `p`. FCS gives FS0010, already pinned at prefix_operator_grid.txt:219. Controls that must stay clean: `(&) p`, `( &) p` (inferred from LexFilter's adjacency test) and `( && ) p`. Add `let ( & ) a b = a` and `(& ) p` as rejects.

**Files.** `crates/cst/src/parser/expr_atom.rs`, `crates/cst/src/parser/classify.rs`, `crates/cst/src/parser/tests/expressions.rs`, `crates/cst/src/parser/tests/patterns.rs`, `crates/cst/tests/all/parser_diff_prefix_operator_grid.rs`, `crates/cst/tests/manifests/prefix_operator_grid.txt`

**Suites.** borzoi-cst, borzoi-sema, borzoi

**Note.** In paren_op_value_len_at, when the operator is Token::Amp, also require the source byte at op_end to be `)`. The parser then falls through to its paren-expression or paren-pattern path: check that each position does report an error there. The signature-member lookahead in decls_sig.rs sees tokens without spans; its own comment says a form it over-admits fails later in parse_member_sig, so test `abstract ( & ) : int` in a signature. The one manifest line becomes `both-reject(FS0010)`, and the grid's module doc drops its `( & )` bullet.

**What the first reader found on 1640.** Our operator-name test admits `Token::Amp` whatever lies between the `&` and the `)`. FCS's `operatorName` has no AMP: the lex filter rewrites `&` to ADJACENT_PREFIX_OP only when the next token touches it. So we accept `( & ) p` with a tree of our own, where FCS reports FS0010. Root cause: `crates/cst/src/parser/expr_atom.rs::paren_op_value_len_at` accepts `Token::Amp` through `is_paren_operator_name` and finds the `)` with `next_non_trivia_raw_after`, without requiring the `)` to start at the `&`'s end as FCS's lex filter does. In `paren_op_value_len_at`, when the operator is `Token::Amp`, also require the source byte at `op_end` to be `)`. The parser then falls through to its paren-expression or paren-pattern path; check that each position does report an error there. The signature-member lookahead at decls_sig.rs:869 sees tokens without spans; its own comment says a form it over-admits fails later in `parse_member_sig`, so test `abstract ( & ) : int` in a signature. The one manifest line becomes `both-reject(FS0010)`, and the grid's module doc drops its `( & )` bullet. The printer is not affected: crates/print/src/names.rs:444 reserves `&`, so it never prints `( & )`. Independent of 1639, which edits the same grid manifest.
- crates/cst/src/parser/classify.rs:714 `| Token::Amp` in `is_paren_operator_name`
- crates/cst/src/parser/expr_atom.rs:4142 `matches!(self.next_non_trivia_raw_after(op_end), Some(Token::RParen)).then_some(op_len)` skips trivia before the `)`
- crates/cst/tests/manifests/prefix_operator_grid.txt:219 `"( & ) p"	fcs-rejects(FS0010) we-accept-another-tree`
- $BORZOI_CORPUS/src/Compiler/SyntaxTree/LexFilter.fs:2712 `nextTokenIsAdjacent tokenTup &&`, then `ADJACENT_PREFIX_OP tokenName`
- $BORZOI_CORPUS/src/Compiler/pars.fsy:7049 `operatorName:` lists AMP_AMP and ADJACENT_PREFIX_OP but no AMP

## 4. do and do! parse as an infix operand, do! in parentheses

Issue: [1394](https://github.com/WoofWare/borzoi/issues/1394). Size S. Value: missing answer.

**Claim.** `do e` and `do! e` parse to FCS's `Do`/`DoBang` as the right operand of an infix operator, and `do! e` parses inside parentheses, alone or as an argument. No other position changes.

**First test.** Pure Rust, in crates/cst/src/parser/tests/control_flow.rs: turn do_as_infix_operand_rejects_without_panicking round, so `let x = 1 + do f\n` has no errors and a DO_EXPR under the infix application. Today it has errors. Add `let v = f (do! x)\n` and `let v = (do! x)\n` with a DO_BANG_EXPR. FCS accepts these forms (issue text). Then assert_asts_match for `a + do x`, `a + do! x`, `f (do! x)` and `(do! x)` in parser_diff_compexpr.rs, which needs FCS.

**Files.** `crates/cst/src/parser/expr_op.rs`, `crates/cst/src/parser/classify.rs`, `crates/cst/src/parser/tests/control_flow.rs`, `crates/cst/tests/all/parser_diff_compexpr.rs`

**Suites.** borzoi-cst, borzoi-sema

**Note.** The productions exist: parse_minus_expr_inner already dispatches both virtuals, so only the two gates change. Check a loop whose condition ends in an operator, `while a + do ()` and `for x in a + do ()`: the gate will now take the loop's `do` as the operand. FCS's grammar should shift it the same way (inferred from pars.fsy, not measured), so hold both to FCS, with a declaration after them. Also cover `a + do x` followed by another line, since `do` opens its own block. The grid the issue names (parser_diff_prefix_keyword_grid) is only on an unpushed branch, so there is no list to edit.

**What the first reader found on 1394.** The infix right-operand gate does not admit `Virtual::Do` or `Virtual::DoBang`, and the after-`(` gate has `Token::Do` but not `Token::DoBang`. All three forms in the issue are therefore still rejected, and a unit test pins the rejection. The productions that parse them already exist. Root cause: `crates/cst/src/parser/expr_op.rs::is_expr_start_at` omits `Virtual::Do` and `Virtual::DoBang`, and `crates/cst/src/parser/classify.rs::raw_after_lparen_starts_expr` omits `Token::DoBang`. `parse_minus_expr_inner` already dispatches both virtuals. Independent of #1372, but if that lands first, its prefix_keyword_grid manifest loses the `do`/`do!` neighbour lines here and must be regenerated.

Check a loop whose condition ends in an operator, `while a + do ()` and `for x in a + do ()`. The gate will now take the loop's `do` as the operand. FCS's grammar should shift it the same way (inferred from pars.fsy, not measured), so hold both to FCS, with a declaration after them.

Also cover `a + do x` followed by another line, since `do` opens its own block.
- crates/cst/src/parser/expr_op.rs:1387 `is_expr_start_at` has arms for Virtual::Let, Lazy and Assert, none for Do/DoBang
- crates/cst/src/parser/classify.rs:600 `raw_after_lparen_starts_expr`: `| Token::Do` with no `Token::DoBang`
- crates/cst/src/parser/tests/control_flow.rs:649 `do_as_infix_operand_rejects_without_panicking`
- fsharp/src/Compiler/pars.fsy:4694 `| ODO_BANG typedSequentialExprBlock hardwhiteDefnBindingsTerminator %prec expr_let`
- branch claude/issue-1372-decl-expr-after-prefix, prefix_keyword_grid.txt: "let v = a + do x\n" and "let v = (do! x)\n" | FCS accepts, we reject

## 5. let! and use! with an explicit in parse as operands

Issue: [6](https://github.com/WoofWare/borzoi/issues/6). Size M. Value: missing answer.

**Claim.** A `let!` or `use!` binder with an explicit `in`, with any raw `and! … in` followers, parses to FCS's tree in three positions: as an infix operator's right operand, inside parentheses (alone or as an argument), and in a `when` guard. In those positions a raw bang binder without `in` stays rejected. After a prefix operator (`- let! x = y in x`) they stay rejected, as FCS has them. Outside the claim: a plain `use … in` operand, which stays rejected, and a module header's attribute argument. Both are 1395.

**First test.** Pure Rust, in crates/cst/src/parser/tests/control_flow.rs: turn non_block_bang_binders_reject_without_panicking round. Its four sources, among them `let r = m + let! y = m in y\n` and `match m with\n| _ when let! x = m in x -> 1\n`, must have no errors and one LET_OR_USE_EXPR headed by a BINDER_TOK. Today each has errors. Add `let r = m + let! x = a in and! y = b in x\n`, and as rejects `let r = m + let! x = a\n          x\n` and `let r = - let! x = a in x\n`. FCS accepts the first forms (issue 1395 records four of them); the `and!` form is read from pars.fsy:4209 and 4607 and must be checked. Then assert_asts_match on the four bang sources in issue 1395 (`a + let! …`, `a + use! …`, `f (let! …)`, `f (use! …)`) in parser_diff_compexpr.rs, which needs FCS.

**Files.** `crates/cst/src/parser/expr_op.rs`, `crates/cst/src/parser/expr.rs`, `crates/cst/src/parser/expr_atom.rs`, `crates/cst/src/parser/classify.rs`, `crates/cst/src/parser/tests/control_flow.rs`, `crates/cst/tests/all/parser_diff_compexpr.rs`, `docs/parser-plan.md`

**Suites.** borzoi-cst, borzoi-sema

**Note.** FCS's own tests write `if cond then (let! y = Task.FromResult 10 in y) else 0`.

Don't edit close_binder_binding or parse_let_or_use_expr. The first commit of the cst-recovery-units stack rewrites both tonight, for issue 951, and leaves `let!` and `use!` alone. You don't need to: close_binder_binding already consumes a raw `in`. To keep a raw binder without `in` rejected, test for it in parse_let_or_use_bang before that call, with next_token_past_rhs_close_is, and report with push_in_place_recovery_error. Do the same for each raw `and!`: FCS's grammar wants an `in` after every one.

This is also why the plain `use … in` form is left out. It goes through parse_let_or_use_expr, and until 951's fix is under it, dispatching a raw `use` would accept one with no `in`.

emit_binder_keyword expects a virtual in the filtered stream; the raw spelling needs a plain bump, as parse_let_head_and_bindings does for `let`. lexfilter/pushes.rs emits Virtual::Binder whenever the head context is a SeqBlock, and LexFilter opens one after `(`. So `(let! …)` probably needs only LetBang and UseBang in raw_after_lparen_starts_expr. Check the filtered stream first.

Once raw `let!` and `use!` are dispatched, add exactly those raw spellings to expr.rs::decl_expr_keyword in the same commit, so that maybe_warn_keyword_after_prefix keeps rejecting them after a prefix. Leave `use`, `do`, `do!` and `extern` there alone. The unpushed work on 1372 isn't needed.

Update the "Non-block CE binders" entry in docs/parser-plan.md: only the `use … in` half remains. Say in the commit that 1395 stays open for that half and for the module header's attribute, where LexFilter gives no block at all.

**What the first reader found on 6.** The parser still rejects let!/use! outside block position: `(let! x = m in x)`, a match guard, and an infix operand. A unit test pins that rejection. Issue 1395 asks for the same change with more detail: let!/use! with `in` as an infix operand, a parenthesised argument, a bare paren and a module-header attribute. It also covers the raw `use … in`, which this issue excludes. Keep 1395 and do not close both: if 1395 was triaged as a duplicate of 6, one of them must stay open.

Carry two things from 6 into 1395:
- `and!` followers in the raw form: pars.fsy:4209, `AND_BANG … IN moreBinders`.
- The match-guard position, `when let! …`.

The shape is real. FCS's own tests write `if cond then (let! y = Task.FromResult 10 in y) else 0` (tests/FSharp.Compiler.ComponentTests/Language/ComputationExpressionTests.fs:2880, :2898, :2919).

Check the filtered stream before believing the comments. expr_op.rs says LexFilter leaves these binders raw. But lexfilter/pushes.rs emits Virtual::Binder whenever the head context is a SeqBlock, and `(` pushes one in FCS's LexFilter. The parenthesised form may therefore only need raw_after_lparen_starts_expr to admit LetBang and UseBang. I inferred this from source and did not run it.

1395's done-when names a grid (parser_diff_prefix_keyword_grid) that exists only on the unmerged branch claude/issue-1372-decl-expr-after-prefix. On main, the test to flip is non_block_bang_binders_reject_without_panicking.
- crates/cst/src/parser/tests/control_flow.rs:599 fn non_block_bang_binders_reject_without_panicking
- crates/cst/src/parser/tests/control_flow.rs:605 "match m with\n| _ when let! x = m in x -> 1\n"
- crates/cst/src/parser/expr_op.rs:146 FCS accepts those (a raw `BINDER … IN …` production); we don't yet
- crates/cst/src/parser/classify.rs:600 raw_after_lparen_starts_expr lists Token::Let and Token::Use but no LetBang/UseBang
- $BORZOI_CORPUS/src/Compiler/pars.fsy:4607 BINDER ceBindingCore EQUALS typedSequentialExprBlock IN opt_OBLOCKSEP moreBinders typedSequentialExprBlock
- docs/parser-plan.md:257 Non-block CE binders … follow-up slice
