# Fix what the review found in `cst-braces`

Stack `fix-cst-braces`. Branch: `claude/night/fix-cst-braces`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/cst-braces.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/cst-braces` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/cst-braces
    git switch -c claude/night/fix-cst-braces FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of cst-braces`, so the coordinator knows you have finished.

## 1. Valid object expression now gets a parse error when a closing bracket left of the `with` has already closed the value block

R2: wrong on contrived input. In `1756409bc`, at `crates/cst/src/parser/expr_atom.rs:1844`.

**What goes wrong.** Input (`{` col 4, `new` col 6, `with` col 14, `]` col 6, `interface` col 6):

let x =
    { new T() with X = [
                       1
      ]
      interface I }

This is valid F#. The same happens with `)`, `}` or `|]` as the closer, for example `with M () = async {` ... `}`, whenever the closer sits left of the `with`.

FCS: `with X` on one line anchors CtxtWithAsLet at the `with` (col 14). After `]`, FCS queues ODUMMY(RBRACK) at col 6. That pops the RHS and field seq blocks silently, then pops CtxtWithAsLet because 6+1 <= 14, and inserts OEND at the `]`. The `interface` line then gives only OBLOCKSEP and OINTERFACE_MEMBER. The parser sees `OWITH localBindings OEND OBLOCKSEP objExprInterfaces`, which pars.fsy:6047 accepts.

borzoi: the filtered stream is `]`, End (span of `]`), BlockSep, InterfaceMember. `parse_obj_expr_value_bindings` consumes that End as the block's own close. `with_block_closed_before_interface` then walks back past BlockSep. It ignores the End because its span starts before the `interface` and its text is `]`, not `end`. It reaches raw `]` and returns false, so we report INTERFACE_AFTER_OPEN_WITH_BLOCK. Before this commit the loop drained the BlockSep and parsed the interface with no error, so this is a new false rejection.

Value-binding object expressions with an extra interface are rare, but this program is legal. Traced by reading both lex filters; not run.

**Evidence.** expr_atom.rs:1840-1860 accepts a close only if `span.start >= keyword.start`, or if it is an `End` whose text is "end". Its doc comment (1823-1826) says "a close placed earlier is an inner construct's", which is false here.

lexfilter/interp_parens.rs:197-221 queues a Dummy with the closer's span. lexfilter/offside_pops.rs:683-689 pops WithAsLet on it through `is_offside_of` and emits `insert_token(Virtual::End, tt)`. lexfilter/mod.rs:3008 gives that End `span: tt.span`, which is the bracket's span.

FCS does the same: LexFilter.fs:1702-1719 (closer queues ODUMMY), 2023-2027 (CtxtWithAsLet offside, insertToken OEND), and 2378-2391 (anchor is the `with` when the binding is on its line).

decls_type.rs:2025-2031 is where the block's real OEND is consumed.

The grid misses it. Every value in `OFFSIDE_ITEMS` and `CLOSED_INSIDE` fits on one line, so no cell has a closer on its own line. The message's claim that an interface which "starts on its own offside line" stays clean does not hold.

**Suggested fix.** Delete `with_block_closed_before_interface`. Have `parse_obj_expr_value_bindings` return whether it consumed its own closing `Virtual::End` (the `if` at decls_type.rs:2025), and report the error only when it did not. That is the grammar's own condition (`OWITH localBindings OEND`). Drop the check after member blocks and interfaces, since the message says those cases are already rejected without it. Add the input above, and a `)` variant, to the grid.

**Second reader.** I could not break this; the trace checks out in both lex filters. Read, not run.

FCS: `X` is on the `with` line, so CtxtWithAsLet is anchored at the `with` (col 14), with a NoAddBlockEnd field block at `X` and a NoAddBlockEnd right-hand-side block at `[`. `]` queues ODUMMY(RBRACK) at col 6. That silently pops the right-hand-side block, CtxtVanilla and the field block, then pops CtxtWithAsLet (7 <= 14, and 6 <= 14 without the relaxation) and inserts OEND there. The dummy adds no OBLOCKSEP, because RBRACK is a continuator. `interface` at col 6 then gives OBLOCKSEP and OINTERFACE_MEMBER. `objExprBindings opt_OBLOCKSEP opt_objExprInterfaces` in pars.fsy accepts that. The commit's own offside cell `with⏎ X = 1⏎ interface I0` already relies on the same OEND OBLOCKSEP OINTERFACE_MEMBER sequence being clean.

borzoi: the lex filter does the same (interp_parens.rs queues the Dummy with the closer's span; clause_offside_pops emits `Virtual::End` through insert_token with that span). parse_obj_expr_value_bindings consumes that End. peek_obj_expr_interface_follows then sees BlockSep, InterfaceMember and returns true. with_block_closed_before_interface walks back over BlockSep. It skips the End, whose start is before the keyword and whose text is `]`, not `end`. It then meets raw `]` and returns false, so INTERFACE_AFTER_OPEN_WITH_BLOCK is pushed. No other guard intervenes. The parent commit had no check there, so this is a new false error on input FCS's parser accepts. It contradicts the message's claim that an interface on its own offside line stays clean. No grid cell has a multi-line value whose closer sits left of the `with`.

The check also runs after member blocks. By the same reading, a closer left of the `new` column pops CtxtWithAsAugment at the closer and should give the same false error there.

Label changed from R1 to R2. It needs the old `with X = ...` binding form (FCS's own comment calls it deprecated), plus an extra interface, plus a dedented closer. The ticket itself rates this area `wrong answer contrived`. Running the input through the grid's `sweep` would confirm it.

## 2. The brace-body sweep now excuses a known cell from every failure, including a parser panic or losing the next declaration

R3: a test checks less than it claims. In `1a57c9f82`, at `crates/cst/tests/all/parser_diff_brace_body_grid.rs:155`.

**What goes wrong.** The only known cell at the head of the branch is `let x = { A = 1; base = b }` (LATER_BASE_BINDING, line 341). Its comment says both parsers reject it and only the recovered trees differ, and #1055's message says a later binding with one of these names stays rejected. Suppose a later change makes borzoi accept that input with no error, panic on it, or drop the following `let after = 1`. The first gives `Ok(OnlyFcsRejects)` and the other two give `Err(_)`. All three are discarded because the cell is known, so the sweep stays green. It should fail, because none of those is the recorded divergence. The unit test for later fields (`record_later_field_named_by_operator_is_an_error`) covers only `(+)`, not `base`.

**Evidence.** Before this commit the `Err(_)` arm always pushed a failure, and the doc said known cells diverge "as [`Outcome::OnlyFcsRejects`] and in no other way". The commit wrapped the push in `if !is_known { ... }` (line 155) and changed the doc to "in any way" (line 123). `grade_cell` runs under `catch_unwind_silent`, so `Err(_)` covers a parser panic, "we reject, FCS accepts", and the "we lose `let after`" assertion. Two comments in the same file still promise the old behaviour. Lines 44-45 say `OnlyFcsRejects` is "the one divergence a known cell may show". Lines 56-57 say "the divergence a known cell is excused for is about its brace, not about the declaration after it".

**Suggested fix.** Take the `base` head out of the `{ A = 1; @ = b }` context, delete LATER_BASE_BINDING, and drop the `known` parameter, since every other caller passes `&[]`. If the cell should stay recorded, assert in the `Err` arm that a known cell's failure is the "recovered trees diverge" one, and correct the two comments.

**Second reader.** I could not refute this. In `sweep`, `Ok(OnlyFcsRejects)` is ignored for a known cell, and so is every `Err(_)`, since `if !is_known` guards the push. `grade_cell` runs under `catch_unwind_silent`, so `Err(_)` covers a parser panic, the "we reject, FCS accepts" assertion and the "we lose `let after`" assertion as well as the recorded recovered-tree divergence. The only check left on a known cell is that it does not become `Accepted` or `Rejected`. The diff of 1a57c9f82 shows this commit wrapped the push and changed the doc from "as `Outcome::OnlyFcsRejects` and in no other way" to "in any way".

Two comments in the file still promise the old behaviour. The doc on `OnlyFcsRejects` calls it "the one divergence a known cell may show". The doc on `grade_cell` says the excuse is about the brace, not the declaration after it.

No other test covers the exact input: `base = b` as a later binding appears only in this constant. The neighbouring cell `{ r with base = b }` is graded and not known. It would catch a change to the shared `peek_is_record_binding_start`, but not one confined to `parse_record_bindings_tail`, nor a panic or a lost declaration on this cell alone. `parser_diff_raw_keyword_grid` also ignores every failure of a known cell, but its doc does not promise otherwise. This is a gap in the test, not a wrong answer today.

## 3. FIRST_EXPRS says it holds appExprs "of every form that can head a body" but leaves out several

R3: a test checks less than it claims. In `1a57c9f82`, at `crates/cst/tests/all/parser_diff_brace_body_grid.rs:267`.

**What goes wrong.** `seq { struct (a, c) = b }`, `seq { begin a end = b }`, `seq { null = c }`, `seq { 'T = b }`, `seq { a?b = c }` and `seq { $"s" = b }` each have a first `appExpr` that is not a long identifier, so FCS raises FS0609 on them. None is in the grid or the unit tests. If one of these heads were routed back to a plain computation expression, borzoi would accept the input with no error and no test in this commit would fail. From reading the code, all of them are handled correctly today. The gap is in what the test proves.

**Evidence.** The doc at lines 267-269 reads "`appExpr`s that are not long identifiers (FS0609 before an `=`), of every form that can head a body", and the commit message claims "every `appExpr` form that can head a brace body". FCS's `atomicExpr` (pars.fsy:5383 onwards) also has `STRUCT LPAREN tupleExpr rparen`, `QUOTE ident` and `atomicExpr QMARK dynamicArg`. `atomicExprAfterType` (pars.fsy:5555) adds `interpolatedString`, `NULL` and `beginEndExpr`. The 30 entries of FIRST_EXPRS contain none of these.

**Suggested fix.** Change the doc to say the list is a selection of forms, or add the six missing heads to FIRST_EXPRS, one string each.

**Second reader.** The doc on FIRST_EXPRS says it holds `appExpr`s that are not long identifiers "of every form that can head a body", and the list does not. In pars.fsy, `atomicExpr` also has `STRUCT LPAREN tupleExpr rparen`, `QUOTE ident` and `atomicExpr QMARK dynamicArg`. `atomicExprAfterType` also has `interpolatedString`, `NULL` and `beginEndExpr`. None of the 31 entries at the head is one of these. The doc names only `if a then c`, `fun x -> x` and `lazy a` as left out, so a reader would take the list as complete. I found none of these heads before an `=` in the brace grid or in `control_flow.rs`.

I found no wrong answer behind it. `raw_starts_atomic_expr` admits at least `struct`, `null` and the typar quote, so those heads route to `AppExprHead`, and the `=` check there does not depend on the form. An identifier head followed by `?` also falls through to `AppExprHead`. The defect is only that the test covers less than it says, so either the doc or the list needs changing. It is minor.

## 4. The doc on parse_app_head_brace still says `(+)` and `base.X` before `=` are unmodelled and stay computation expressions

R4: tidiness. In `6677f75c3`, at `crates/cst/src/parser/expr_atom.rs:2852`.

**What goes wrong.** For `{ (+) = b }` or `{ base.X = b }` the comment says the brace reaches `parse_app_head_brace` and stays a computation expression. Since this commit, `classify_brace_body` finds both with `operator_field_name_end` and returns `BraceBody::Record(RecordHead::FieldsNamedByOperator)`. They never reach this function, and they come out as records.

**Evidence.** Lines 2852-2854: "A long identifier before the `=` reaches here only as a name the record parser does not model (`(+)`, `base.X`), and stays a computation expression." The commit's own test `record_first_field_named_by_operator_or_base` asserts `Expr::Record` for both inputs. The doc on `is_long_ident_head` (line 2740) gives the same names as its reason for existing. The long-identifier heads I can still see reaching that check before an `=` are ones that have already reported an error, such as a bare `base` (`parse_base_expr` pushes "expected `.` and a member after `base`") or a dangling `a.`.

**Suggested fix.** Replace the sentence with what is true now: a long identifier followed by `=` reaches here only when it is malformed and has already reported its own error (a bare `base`, a trailing dot). Drop the operator and `base` path examples from `is_long_ident_head`.

**Second reader.** The comment is false at 6677f75c3 and at the head of the branch. `classify_brace_body` calls `operator_field_name_end` before it looks at the head token. For `{ (+) = b }` the segment closure returns an operator segment. For `{ base.X = b }` the `Token::Base` arm sets the flag and there are two segments. Both return `Some`, so the result is `BraceBody::Record(RecordHead::FieldsNamedByOperator)`, and `parse_app_head_brace` is never called for them. The commit's own test `record_first_field_named_by_operator_or_base` asserts `Expr::Record` for both.

The doc on `parse_app_head_brace` still says these two names reach it and stay computation expressions. That was true at 1a57c9f82, and 6677f75c3 left it unchanged. The doc on `is_long_ident_head` is not false, because such names do parse to those node kinds, but its examples no longer reach the call before an `=`. What does still reach it is a malformed head such as a bare `base`, for which `parse_base_expr` has already pushed an error.

## 5. The LATER_BASE_BINDING comment describes the order of changes, not the code

R4: tidiness. In `6677f75c3`, at `crates/cst/tests/all/parser_diff_brace_body_grid.rs:339`.

**What goes wrong.** A reader of the test is told that the bindings tail "predates the first-field name parsing this grid is about". That is history, and it doesn't say why the cell diverges. AGENTS.md ("Comments") and the brief both ask for comments that describe the current state only.

**Evidence.** Lines 339-340: "The tail predates the first-field name parsing this grid is about."

**Suggested fix.** Delete that sentence. The one before it already gives the present reason: the tail stops at the `base` where FCS's recovery keeps more. If the known cell is removed as suggested in the first finding, the comment goes with it.

**Second reader.** The sentence is there as quoted: "The tail predates the first-field name parsing this grid is about." It says which code was written first, which is history. AGENTS.md ("Comments") says comments describe the code's current state, "not the history of how it got there", and the brief says the same ("describe the code as it is now, not what changed"). The sentence may be meant to say the divergence is outside this grid's subject, but it says so by order of writing. The sentence before it already gives the present reason: the tail stops at the `base` where FCS's recovery keeps more. No ruling exempts it. It is trivial in weight, and deleting the sentence fixes it.

## 6. The new "Known leniencies" entry, and the message's "Left out", describe fewer accepted inputs than the code accepts

R4: tidiness. In `1756409bc`, at `docs/parser-plan.md:279`.

**What goes wrong.** The entry limits the leniency to an `interface` aligned with the bindings or members, after a value whose right-hand side starts on its own line, or after a member. The code accepts more, and FCS rejects these too.

(a) The right-hand side starts on the `=` line but opens a block:
let x =
    { new T() with
        X = if p then 1 else 2
        interface I }
`X = fun () -> 1` behaves the same way.

(b) The `interface` is not aligned with `X`, but sits at any column right of `new` and left of the value:
let x =
    { new T() with
        X =
            1
       interface I }

In both, CtxtWithAsLet is anchored at `new` (col 6) and stays open, so FCS reports FS0010. An inner block closes at the `interface`, so we report nothing. Traced by reading; not run.

**Evidence.** docs/parser-plan.md:279-285: "after a value binding whose right-hand side starts on its own line, or after a member, with the `interface` aligned with the bindings or members".

expr_atom.rs:1841-1844 returns true for any BlockEnd, DeclEnd or End placed at the `interface`, whichever context it came from.

LexFilter.fs:2264 pushes the RHS block with AddBlockEnd when `isControlFlowOrNotSameLine()`, and lines 1323-1328 include IF, MATCH, TRY, LET, FOR and WHILE on the same line. LexFilter.fs:2023-2024 pops CtxtWithAsLet only when the token's column is <= the `new` column.

**Suggested fix.** If finding 1 is fixed by testing whether the block's own OEND was consumed, the value-binding half of this leniency goes away, and the entry should keep only the member case. Otherwise reword it to: any `interface` right of the `with` block's anchor column at which some inner layout block closes.

**Second reader.** Both examples fall outside the documented wording and are still accepted. Read, not run.

(a) `X = if p then 1 else 2` starts its value on the `=` line, but isControlFlowOrNotSameLine makes the right-hand-side block AddBlockEnd. At an `interface` aligned with `X` (col 8) that block closes with a BlockEnd placed at the `interface`. CtxtWithAsLet is anchored at `new` (col 6), because `X` is on a later line and left of the end of `with`, so it stays open. FCS therefore has no OEND before OINTERFACE_MEMBER and rejects. with_block_closed_before_interface returns true on any BlockEnd, DeclEnd or End placed at the keyword, so we report nothing. `fun () -> 1` gets there through CtxtFun's OEND at the `interface`.

(b) With the `interface` at col 7, the right-hand-side block again closes there with a BlockEnd, and 7 > 6 keeps CtxtWithAsLet open. FCS rejects and we accept.

docs/parser-plan.md and the message's `Left out` both limit the gap to a value that starts on its own line, or a member, with the `interface` aligned with the bindings or members. Neither example fits. The leniency itself is older than this commit and is a declared omission, so only the description is wrong. R4 is right.

## 7. Comments still cite the two leniency entries this commit deletes from the plan

R4: tidiness. In `1756409bc`, at `crates/cst/src/parser/expr_op.rs:393`.

**What goes wrong.** The commit removes the "Repeated sequence separators" and "Bare head `*` wildcard" entries because both inputs now report errors. It corrects the matching comment in expr.rs. Other comments still describe those inputs as accepted and send the reader to entries that no longer exist.

**Evidence.** expr_op.rs:391-393: "FCS offside-rejects the top-level form, a lenient divergence (see the plan)". The plan no longer has that entry, and `bare_head_wildcard_flags_offside_at_eof` (parser_diff_ranges.rs:599) asserts that we report the error for `let x = - *`.

expr_op.rs:437 and 494-495 say "lenient on the FCS-offside-rejected" `& *` and `upcast *`. The same test asserts errors for both.

parser_diff_ranges.rs:690-691 says "a documented lenient divergence".

parser/tests/structure.rs:566-568 says "the same already-documented \"Repeated sequence separators\" leniency that accepts `let x = a; ; b`". This is the doc comment of the test that the rewritten plan entry names as its pin.

**Suggested fix.** Delete the leniency clauses in expr_op.rs (three places) and parser_diff_ranges.rs:691. In structure.rs, drop the reference to the removed entry and to `let x = a; ; b`.

**Second reader.** All the cited comments are there at the head of the branch and are stale. expr_op.rs:391-393 calls `- *` `a lenient divergence (see the plan)`, but this commit deletes that plan entry. The comments in parse_address_of and parse_inferred_cast call `& *` and `upcast *` lenient. parser_diff_ranges.rs:690-691 says `a documented lenient divergence`. Yet bare_head_wildcard_flags_offside_at_eof asserts exactly one offside error for `- *`, `& *` and `upcast *`. The doc comment in parser/tests/structure.rs:566-568 cites the `already-documented "Repeated sequence separators" leniency that accepts let x = a; ; b`. That entry is gone, and the commit message says repeated separators now report errors. That test, sig_val_literal_then_semi_sibling_is_lenient_lossless, is the one the rewritten plan entry names as its pin.

The wording was already out of date before this commit, and the ticket listed only the expr.rs and pat.rs comments to fix. But deleting the entries is what leaves these references dangling. No behaviour is affected, so R4 is right.

