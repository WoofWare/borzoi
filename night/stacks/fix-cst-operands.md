# Fix what the review found in `cst-operands`

Stack `fix-cst-operands`. Branch: `claude/night/fix-cst-operands`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/cst-operands.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/cst-operands` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/cst-operands
    git switch -c claude/night/fix-cst-operands FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of cst-operands`, so the coordinator knows you have finished.

## 1. A line break after a raw `and! … in` is accepted; FCS's grammar has no separator there

R2: wrong on contrived input. In `778c3491e`, at `crates/cst/src/parser/expr_atom.rs:867`.

**What goes wrong.** Input: `let v =\n    a + let! x = m in and! y = n in\n    x\n`. Both binders are raw, because the head context is the Vanilla block that `a` opened. The body `x` sits at the SeqBlock's column on a new line, so LexFilter pops the Vanilla block and inserts an OBLOCKSEP before `x`. FCS then sees `… AND_BANG y = OBLOCKBEGIN n OBLOCKEND IN OBLOCKSEP x`. `moreBinders: AND_BANG ceBindingCore EQUALS typedSequentialExprBlock IN moreBinders` allows no OBLOCKSEP after that IN, and no typedSequentialExprBlock starts with one, so FCS reports a syntax error. We parse the file with no errors and build a two-binding LET_OR_USE_EXPR. Before this commit the input was rejected. The FCS verdict is read from pars.fsy and LexFilter.fs; I did not run it. The same happens in a one-line-then-break CE body such as `foo (); let! x = a in and! y = b in⏎    return x`.

**Evidence.** expr_atom.rs:885-896: the raw `and!` arm runs `require_raw_binder_in`, then `close_binder_binding`, then `continue`. The top of the loop (868-873) then unconditionally consumes a `Virtual::BlockSep` with `bump_into(ERROR)`, which records no error, and `parse_bare_seq_body` takes `x`.
pars.fsy:4209 has `AND_BANG … IN moreBinders` with no `opt_OBLOCKSEP`. By contrast pars.fsy:4222 (`OAND_BANG … hardwhiteDefnBindingsTerminator opt_OBLOCKSEP moreBinders`) and pars.fsy:4607 (`BINDER … IN opt_OBLOCKSEP moreBinders …`) both have it.
LexFilter.fs:1916-1929 inserts OBLOCKSEP when a token aligns with a NotFirst SeqBlock on a later line; our port is lexfilter/offside_pops.rs:208-248.
The commit's rejects cover only a raw `and!` with no `in`.

**Suggested fix.** After a raw `and!` binding closes, report a `Virtual::BlockSep` at the cursor with `push_in_place_recovery_error` before the loop consumes it. Add the source above to `diff_non_block_bang_binders_rejected`.

**Second reader.** I could not refute this. In LexFilter, `let!` and `and!` both see a CtxtVanilla head, so both stay raw. The body `x` at column 4 on the next line pops the Vanilla block. It then matches the NotFirst SeqBlock rule, which inserts OBLOCKSEP; our port in offside_pops.rs does the same. pars.fsy:4209 (`AND_BANG ... IN moreBinders`) has no opt_OBLOCKSEP, and typedSequentialExprBlock cannot start with one. I replayed the token stream by hand through a dump of FCS's own parser tables (the cst-recovery-units checkout's tables.rs). It gives `ERROR at OBLOCKSEP`. The same-line `and!` control and the `let!`-only control with a newline body both parse cleanly. In our code, after the raw `and!` arm's `continue`, the top of the loop in parse_let_or_use_bang bumps the BlockSep with no error. parse_bare_seq_body then takes `x`, so we accept what FCS rejects. The commit claims `and! ... in` followers parse to FCS's tree, and no listed leniency covers this. The input is contrived, so R2 is right.

## 2. The loop-condition test passes with the new gate removed: every one of its sources is rejected either way

R3: a test checks less than it claims. In `7a49b978e`, at `crates/cst/tests/all/parser_diff_compexpr.rs:1116`.

**What goes wrong.** `diff_loop_condition_ending_in_operator_before_do` says it checks that the infix gate takes the loop's own `do` as the operand, held to FCS's verdict and to its tree where FCS accepts. None of the five sources can be accepted. In `while a + do ()` and the `for` and nested forms, the only `do` becomes the operand, so the loop has no `do`. In `while a + do () do ()` the second `do` is on the same line, so it lands inside the first `do`'s still-open block as `() ODO`, which is a syntax error. Remove the `Virtual::Do | Virtual::DoBang` arm from `is_expr_start_at` and we still reject all five, because `+` is then taken with a missing operand and an error. The test passes unchanged. It also cannot show whether `let after = 2` survives, which is why the ticket asked for a declaration after the loop.

**Evidence.** The body calls `assert_parse_verdicts_match(source)` and discards the returned bool. common/mod.rs:1433-1435 says a shared reject "says nothing about the tree" and compares structure only when FCS accepts.
Without the arm, `is_operand_terminator_at` (expr_op.rs:1423) lists `Virtual::Do`, so the operator is `Rhs::Missing`, and expr.rs:1195 calls `push_missing_rhs_error`.
LexFilter.fs:2328-2332 pushes CtxtDo and a SeqBlock for every `do`, and `tokenForcesHeadContextClosure` (1556-1576) does not list DO, so a same-line second `do` closes nothing.

**Suggested fix.** Use `assert_parse_verdicts_and_recovery_match`, or assert in a unit test that the DO_EXPR sits under the infix application and that `let after` is still a declaration. Otherwise narrow the doc comment to "both reject".

**Second reader.** I replayed all five sources, tokenised by hand from LexFilter's rules, through a dump of FCS's parser tables. Every one gives a syntax error, so assert_verdicts_match_on never reaches its tree comparison. Without the `Virtual::Do | Virtual::DoBang` arm, is_operand_terminator_at lists Virtual::Do. peek_infix_continuation then returns Rhs::Missing, and push_missing_rhs_error records an error, so we still reject all five and the test passes unchanged. The doc comment says the test holds the case to FCS's tree 'where it accepts, with a declaration after'. No source is accepted, and nothing checks that `after` survives. The gate itself is covered by diff_ast_do_and_do_bang_operands, so the gap is only in what this test claims about loops.

## 3. The FS1208 change moves six corpus files between buckets, but only prefix_operator_grid.txt was regenerated, so CI's corpus sweeps fail

R4: tidiness. In `df8ada929`, at `crates/cst/tests/manifests/parser_corpus_diff.txt:56`.

**What goes wrong.** Six files in the pinned corpus declare or apply operators FS1208 refuses. They are E_QuestionMark01.fs (`let (?!!) x y = ...`), E_QuestionMark02.fs, E_Tilde01.fs (`let (~!!) x y = ...`), E_Tilde02.fs, E_GreaterThanDotParen01.fs (`let ( ~>. ) x y = ...`) and tests/fsharp/typecheck/sigs/neg35.fs (`let (~++) x = x`, `id ~+2`). Before this commit our parser read them with no error. Now consume_paren_op_value and parse_prefix_op_app push FS1208 on each.

The exact, two-sided manifests should therefore move:
- parser_corpus.txt needs six new `errors` lines.
- parser_corpus_diff.txt changes `we-accept-fcs-rejects` to `both-reject` for all six.
- print_roundtrip_corpus.txt changes `kept=K dropped=D` to `parse errors` for all six.
- sema's attr_resolution_corpus.txt changes neg35.fs from `compared fcs-check-errors` to `our-parse-errors`.

None of them was touched, here or in any later commit on the branch. The CI steps parser-corpus, parser-corpus-diff, print-roundtrip and attr-resolution will go red.

**Evidence.** parser_corpus_diff.txt lines 56, 57, 58, 59, 175 and 290 still pin the six files as `we-accept-fcs-rejects exact ...`. parser_corpus.txt has no line for any of them, which means a clean parse. print_roundtrip_corpus.txt:1272-1275, 3900 and 5245 still say `kept=.. dropped=..`. crates/sema/tests/manifests/attr_resolution_corpus.txt:796 says `neg35.fs compared fcs-check-errors`.

The code that decides the buckets: parser_corpus_diff.rs:288 `let bucket = if ours.errors.is_empty() { WeAcceptFcsRejects } else { BothReject }`; print_roundtrip/corpus.rs:76 `if !parse.errors.is_empty() { return Err("parse errors") }`; attr_resolution_sweep.rs:348 pushes `our-parse-errors`.

`git log --stat 6d7b573a1..HEAD -- crates/*/tests/manifests` lists only prefix_operator_grid.txt. ci.yml:462 runs `corpus-sweeps.sh parser-corpus parser-corpus-diff feature-gates version-dependence print-roundtrip`, and ci.yml:1032 runs attr-resolution. I read the file contents from the local fsharp checkout and did not run the sweeps.

**Suggested fix.** Run `BORZOI_UPDATE_MANIFESTS=1 bash tools/ci/corpus-sweeps.sh cst sema lsp`, check that the moved lines are these files going to both-reject, and commit the manifests in this commit.

**Second reader.** I couldn't refute it. At the merge base all six files parse cleanly: none is listed in parser_corpus.txt, which lists every file with errors, and parser_corpus_diff.txt pins each as we-accept-fcs-rejects. The six sources, read from the local fsharp checkout, define `?!!`, `?!!!`, `~!!`, `~!!!`, `~>.`, `~<.`, `~!>.`, `~<<`, `~++`, `~!` and `~%%%%%%`. Each is a PREFIX_OP by is_prefix_op_text, and is_valid_prefix_operator_definition_name refuses each. consume_paren_op_value therefore now pushes FS1208, and `parse.errors` is not empty. The bucket code turns that into `both-reject`, an `errors` line, `parse errors` in print_roundtrip, and `our-parse-errors` for neg35.fs in the sema sweep. All four manifests are compared exactly and in both directions, and CI runs those steps (ci.yml:462 and 1032). The only manifest changed from 6d7b573a1 to HEAD is prefix_operator_grid.txt. The new verdicts agree with FCS, so only the records are stale and no answer is wrong: R4 fits. The brief limits the night's runs, but it doesn't excuse a moved manifest, and the commit below this one did run the cst sweeps. Running `corpus-sweeps.sh parser-corpus parser-corpus-diff print-roundtrip attr-resolution` would confirm the exact set of moved lines, which may be larger than these six files.

## 4. The divergences doc and several comments still say invalid prefix operators are undiagnosed or excluded

R4: tidiness. In `df8ada929`, at `docs/fcs-divergences.md:119`.

**What goes wrong.** A reader of docs/fcs-divergences.md is told that shapes like `??+` get no invalid-prefix-operator diagnostic from us. After this commit `let x = ??+p` reports FS1208.

A reader of parse_minus_expr_inner is told that `-/` and `-_op` do not take the prefix branch. `let x = -/ p` now does take it: op_text_is_minus_expr_prefix("-/") is true because the head character is `-`.

**Evidence.** docs/fcs-divergences.md:119-121: "Invalid prefix-operator shapes not diagnosed ... FCS emits an "invalid prefix operator" diagnostic we don't model at the parser layer."

expr_op.rs:397-400: "Only the exact eligible operator-text set listed in [`Parser::op_is_minus_expr_prefix`] qualifies — `-_op`, `-/`, etc. are explicitly excluded by FCS's grammar carve-out." The new predicate at classify.rs:1273 is `matches!(text, "%" | "%%") || head_after_ignored(text)` being `+` or `-`.

expr_op.rs:313-315 says "with the op exactly `^`" directly above the arm `Token::Op(text) if op_text_is_at_hat(text)`. The doc of raw_starts_minus_expr (classify.rs:412-414) and the doc of peek_is_expr_start (expr.rs:1373-1375) still list only the old spellings.

**Suggested fix.** Delete the bullet in docs/fcs-divergences.md. Delete the "Only the exact eligible ..." sentence and the "exactly `^`" qualifier in expr_op.rs. Replace the two spelling lists with the class names.

**Second reader.** docs/fcs-divergences.md:119-121 still says `??+` shapes get no diagnostic. The commit's own grid manifest pins `??+ p` as both-reject(FS1208) with the PrefixApp tree, so the bullet is false at HEAD. The comment above op_is_minus_expr_prefix in expr_op.rs still says only an exact eligible set qualifies and that `-/` is excluded. op_text_is_minus_expr_prefix("-/") is true, because its first character after the ignored run is `-`. The comment saying `with the op exactly ^` sits directly above the arm guarded by op_text_is_at_hat, which also takes `@` and `^^`. The spelling lists in the docs of raw_starts_minus_expr and peek_is_expr_start are incomplete too. One detail in the report is loose: `-_op` lexes as `-` followed by an identifier, so that half of the comment was already wrong before this commit. No behaviour is affected.

## 5. The member-signature gate says it mirrors the parser's operator-name test exactly, and it no longer does for `( & )`

R4: tidiness. In `8fe5c148a`, at `crates/cst/src/parser/decls_sig.rs:845`.

**What goes wrong.** Input: `let inline f (x: ^T) = (^T : (static member ( & ) : ^T * ^T -> ^T) (x, x))`. member_sig_body_is_supported sees only tokens, so it admits `( & )` through is_paren_operator_name. parse_member_sig then finds no operator head, because paren_op_value_len_at now requires the `)` to touch the `&`, and reports "expected a member name". The verdict is still a rejection, as FCS's is. The comment that states the gate's invariant is now false, and it names only the `.. ..` pair as an exception.

**Evidence.** decls_sig.rs:843-849: "This must mirror [`Parser::peek_operator_head`] / [`Parser::at_paren_op_value_pat`] / ... *exactly* (same operator set ...) so the gate and the parser stay in lockstep — an over-accept routes an unparseable form into `parse_member_sig`".

The arm at decls_sig.rs:869 is `Some(t) if is_paren_operator_name(&t) || ...  => matches!(sig.next(), Some(Token::RParen))`, with no adjacency test. The commit added the `&` adjacency test only in expr_atom.rs::paren_op_value_len_at.

**Suggested fix.** Add one sentence beside the existing `.. ..` exception: a `&` with trivia before its `)` is also admitted here and fails in parse_member_sig.

**Second reader.** member_sig_body_is_supported works on tokens with trivia removed. For `( & )` it accepts Token::Amp through is_paren_operator_name and then only asks for an RParen. Since this commit, paren_op_value_len_at returns None unless the byte after `&` is `)`. peek_operator_head is then None, and parse_member_sig falls through to `expected a member name`. So the gate admits a form the parser's operator test refuses. The comment there says the two must match `*exactly*`, and the only exception it names is a `.. ..` pair with a comment between. The input is still rejected, as in FCS, so this is only an out-of-date comment. The ticket foresaw the over-admission and relied on that comment to cover it, but the comment covers only the `..` pair.

## 6. The new test's doc comment narrates the change ("as before")

R4: tidiness. In `631781fb9`, at `crates/cst/src/parser/tests/control_flow.rs:3523`.

**What goes wrong.** The doc comment on assert_before_spaced_infix_operator_is_bare says that a rewritten token or an operator with no infix production "is shifted into `ASSERT declExpr` as before". AGENTS.md requires comments to describe the code's current state, not a difference from an earlier version.

**Evidence.** control_flow.rs:3520-3523: "A token LexFilter rewrites to `ADJACENT_PREFIX_OP` (`-y`), and an operator with no infix production (`&`, `!`, `~~~`), is shifted into `ASSERT declExpr` as before." AGENTS.md, section Comments: "Avoid phrasing framed as a delta from a previous version".

**Suggested fix.** Delete the words "as before".

**Second reader.** The phrase is there, at control_flow.rs:3553 at HEAD (the report's 3523 is the line in the original commit), and 631781fb9 added it. Nothing earlier in the comment describes a previous case that `as before` could point to, so it can only mean the behaviour before this change. AGENTS.md, section Comments, and the brief both rule that out. It is trivial, and deleting the two words fixes it.

## 7. Two of the three commits have placeholder messages, with no claim and no record of what was run

R4: tidiness. In `df8ada929`, at `crates/cst/src/parser/expr_op.rs:971`.

**What goes wrong.** If the branch merges as it stands, #1639's commit body is only "WIP" and #1640's whole message is "wip 1640". Neither states the claim, what it leaves out (a lone `~`, `a!p`), why 512 manifest lines moved, or which suites ran. The missing corpus-manifest updates reported above are the kind of gap that record would have shown.

**Evidence.** `git show -s df8ada929`: title, then "WIP". `git show -s 8fe5c148a`: "wip 1640". night/brief.md, "The commit", requires a title of the form `<crate>: <what is now true> (#<issue>)` and a body with the claim, the before and after answers, what is left out, and the test groups run. It also asks for what moved in a manifest and why.

**Suggested fix.** Reword both commits after running the cst suite and the corpus sweeps.

**Second reader.** The messages are as quoted: df8ada929 has the body `WIP`, and 8fe5c148a is only `wip 1640`. The brief requires a claim, the before and after answers, what is left out, the test groups run, and what moved in a manifest and why. df8ada929 rewrites 512 manifest lines with no explanation. The commits look like work in progress: the branch on GitHub still ends at the same head, whose two later commits are also titled `wip`, so the author may yet reword them. As they stand they don't meet the brief. The report's anchor, expr_op.rs:971, is irrelevant, because the defect is in the commit messages. Two later commits, 7a49b978e (`wip 1394`) and 778c3491e (`wip 6`), have the same problem, so four of the branch's five commits have placeholder messages.

## 8. Comments and docs still say raw `let!`/`use!` are not parsed, and cite the test this commit renamed

R4: tidiness. In `778c3491e`, at `crates/cst/src/parser/expr_op.rs:212`.

**What goes wrong.** A reader of `parse_minus_expr` is told at line 164 that raw `let!`/`use!` dispatch to `parse_let_or_use_bang`, and at line 212 that they are "likewise not dispatched". The second passage cites `non_block_bang_binders_reject_without_panicking`, which no longer exists. The same contradiction appears in `expr_start_at`, and the user-facing divergence list still records the forms as unsupported.

**Evidence.** expr_op.rs:212-214: "The bang forms (`let!`/`use!`) are likewise not dispatched (deferred reject-without-panic, `non_block_bang_binders_reject_without_panicking`)".
expr.rs:1478-1480: "The non-block raw-`BINDER` form is not an expr starter here (it isn't parsed yet …)", 28 lines above the new arm that admits it (1508).
expr_atom.rs:839: "Caller must have verified `peek()` is `Virtual::Binder`", although the function now also takes a raw keyword.
docs/fcs-divergences.md:122-133: "`let!`/`use!` operands are unsupported … (2) The bang binders … are not dispatched (`non_block_bang_binders_reject_without_panicking`)".
docs/ce-desugaring-plan.md:48-49: "non-block bang binders reject cleanly".

**Suggested fix.** Delete those sentences, and reduce the fcs-divergences entry to its `use … in` half.

**Second reader.** Every quoted passage is present at the head commit. expr_op.rs:212-214 says the bang forms are 'likewise not dispatched' and cites non_block_bang_binders_reject_without_panicking, which this commit renamed. The dispatch about 50 lines above it now admits raw LetBang/UseBang. In expr.rs, expr_start_at says the raw binder 'isn't parsed yet', just above the new arm that admits it. The parse_let_or_use_bang doc still requires Virtual::Binder. docs/fcs-divergences.md item (2) and docs/ce-desugaring-plan.md still say these forms are rejected. These are stale statements only, with no effect on behaviour.

## 9. Two comments still say a loop's `do` never reaches the expression dispatch, which this commit makes false

R4: tidiness. In `7a49b978e`, at `crates/cst/src/parser/expr_op.rs:142`.

**What goes wrong.** For `while a + do ()`, the new `Virtual::Do` arm in `is_expr_start_at` makes `+` take the loop's own `do` as its operand, so `parse_minus_expr` dispatches it to `parse_do_expr`. The comment at that dispatch says this cannot happen, while the commit's own new test says that it does.

**Evidence.** expr_op.rs:142-144: "The `do` of a `while`/`for` loop never reaches this dispatch — `parse_do_block_body` claims that `Virtual::Do` directly".
expr.rs:1469-1473: "The `do` of a `while`/`for` loop never reaches this predicate … (the `do` is no tuple/range/infix/app-arg continuation)".
parser_diff_compexpr.rs:1112-1113: "the infix gate now takes the loop's own `do` as the operand". The "now" there also narrates the change instead of describing the code.

**Suggested fix.** Qualify both comments with "unless the condition ends in an infix operator, whose operand it then is", and drop "now" from the test's doc comment.

**Second reader.** For `while a + do ()`, is_expr_start_at now returns true on Virtual::Do, so peek_infix_continuation gives Rhs::Present. parse_pratt_expr then reaches parse_minus_expr, which dispatches the loop's `do` to parse_do_expr. The comments in expr_op.rs ('never reaches this dispatch') and expr.rs ('the `do` is no tuple/range/infix/app-arg continuation') are therefore false. The new test's own doc comment says the infix gate takes the loop's own `do`. The word 'now' in that comment also breaks the AGENTS.md rule that comments describe current state. This is comment-only.

## 10. parser-plan.md says a module header's attribute argument is still deferred, but `let!`/`use!` there are now accepted, with no test

R4: tidiness. In `778c3491e`, at `docs/parser-plan.md:263`.

**What goes wrong.** Input: `module [<A(let! x = 1 in x)>] M\nlet x = 1\n`. The ticket puts this position outside the claim, and the doc says it stays a divergence. The code now parses it without an error: the `(` lookahead admits `LetBang`, the header's tokens arrive raw, and `expr_start_at` admits a raw `let!` in any position. The issue 1395 comment records that FCS accepts the form, so the verdict looks right. But the documentation is wrong, and nothing in the commit holds this newly answered position to FCS.

**Evidence.** docs/parser-plan.md:260-264: "The non-block `use … in` operand stays a rare deferred divergence … as does a module header's attribute argument, where LexFilter gives no block at all (issue 1395)".
lexfilter/head_transitions.rs, ModuleHead with `attrs`: every token except `>]`, `)` and `}` is emitted unchanged, so `let!`, `=` and `in` are raw and no BlockBegin is inserted.
The path is `parse_attribute`, `peek_starts_aftertype_arg`, `raw_after_lparen_starts_expr` (classify.rs:607-608), `parse_paren_expr`, `expr_start_at` (expr.rs:1508), then `parse_let_or_use_bang` with `raw` set. `parse_let_equals_rhs` accepts a right-hand side with no BlockBegin, and `require_raw_binder_in` finds the raw `in`.
No test in the diff contains `module [<`.

**Suggested fix.** Say in the doc that only `use … in` remains rejected in a module header, and add `[<A(let! x = 1 in x)>]` and the `use!` form to the `after_kw_attr_forms` differentials.

**Second reader.** I traced `module [<A(let! x = 1 in x)>] M`. The ModuleHead attrs arm emits every token raw except the closers, so `let!`, `=` and `in` are raw with no BlockBegin. peek_starts_aftertype_arg passes through raw_after_lparen_starts_expr, which now has LetBang. parse_paren_expr then passes expr_start_at's new raw arm and reaches parse_let_or_use_bang. parse_let_equals_rhs tolerates a missing BlockBegin, require_raw_binder_in finds the raw `in`, and the swallowed `)` closes the paren. No error is recorded. Issue 1395's last comment says FCS accepts the form, so the behaviour is right. But parser-plan.md still lists a module header's attribute argument as a deferred divergence, which is now true only of `use ... in`. No test in the commit covers the position.

## 11. The docs now say an infix right-hand `let! … in` parses, but it is still rejected when the operand starts on the next line

R4: tidiness. In `778c3491e`, at `crates/cst/src/parser/expr_op.rs:1511`.

**What goes wrong.** Input: `let v =\n    a +\n    let! x = m in x\n`. An infix token at the end of a line makes LexFilter push a SeqBlock at the next token, so `let!` arrives as `Virtual::Binder`, not as a raw keyword. `is_expr_start_at` has no arm for that, so `+` finds no operand and we report an error. FCS takes `declExpr PLUS_MINUS_OP declExpr` with the OBINDER production. This is a decline and not a wrong tree. The problem is that the ticket's claim (an infix operator's right operand) and the rewritten documentation cover it, and the entry that used to record the gap has been removed.

**Evidence.** expr_op.rs:1509-1511 admits only `Raw(LetBang | UseBang)`. The plain-`let` twin of this layout has its own `Virtual::Let` arm a few lines below, documented with the `a &&⏎    let y = x⏎    y` layout and tested at parser_diff_let_bindings.rs:1593.
LexFilter.fs:2335-2349 pushes a CtxtSeqBlock after an infix token that ends its line, and 2170-2174 returns OBINDER when the head context is a CtxtSeqBlock.
expr_op.rs:160-162 states that an infix right-hand side gets no block, and docs/parser-plan.md:257-259 lists "an infix RHS `e + let! … in …`" as parsing.
Every infix case in the new tests is on one line.

**Suggested fix.** Narrow both statements to an operand on the operator's own line. Alternatively add `Virtual::Binder` to that arm with this source in `diff_ast_non_block_bang_binders_with_in`.

**Second reader.** The behaviour is as reported. infix_rhs_pushes opens a SeqBlock when the operand is on the next line, so `let!` arrives as Virtual::Binder. is_expr_start_at has arms for Virtual::Let and raw LetBang/UseBang but none for Virtual::Binder, so `+` finds no operand and we report an error. FCS's parser tables accept the hand-tokenised stream (`... PLUS_MINUS_OP OBINDER ... ODECLEND IDENT`) with no error. This is more than a decline outside the claim. The ticket's closed set is a `let!`/`use!` with an explicit `in` 'as an infix operator's right operand', and this valid input is in it. The expr_op.rs comment also says an infix right-hand side gets no block, which is false for this layout. One detail in the report is wrong: the removed parser-plan entry covered only the raw-token forms, so it never recorded this gap. The effect is an over-broad claim and comment, not a wrong tree, so R4 is right.

