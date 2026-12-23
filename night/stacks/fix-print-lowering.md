# Fix what the review found in `print-lowering`

Stack `fix-print-lowering`. Branch: `claude/night/fix-print-lowering`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/print-lowering.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/print-lowering` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/print-lowering
    git switch -c claude/night/fix-print-lowering FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of print-lowering`, so the coordinator knows you have finished.

## 1. The keyword-in-every-name-position table omits the position this commit adds, the head of a postfix type application

R3: a test checks less than it claims. In `0c89b083c`, at `crates/cst/tests/all/print_roundtrip/names.rs:130`.

**What goes wrong.** Take a printer whose new `TypeArgs::Postfix` arm writes the head's raw text instead of calling `long_ident`. `Type::App { head: `type`, args: Postfix(int) }` would then print `((int) type)`, which does not parse. `every_keyword_round_trips_in_every_name_position` would still pass, because `name_positions` builds only the `TypeArgs::Angle` form. Its doc says the file uses `id` "in every position a name takes". After this commit a type application's head has two printed positions, and only the angle one is tabled. The postfix head is graded only by generate.rs's random draws, not exhaustively. The table also has no computation builder, accessor path or `use` name, so the claim was already too wide before this commit.

**Evidence.** names.rs, doc of `name_positions`: "A file using `id` in every position a name takes." Its only applied type is `Type::App { head: single(id), args: TypeArgs::Angle(Vec1::new(Type::Name(path.clone()), Vec::new())) }`, a line this commit edited. print.rs `ty` gained a separate `TypeArgs::Postfix(arg)` arm that writes the head itself: `self.ty(arg); self.out.push(' '); self.long_ident(head);`. A grep of names.rs for Computation, DotLambda, UseName and AsAlias finds nothing.

**Suggested fix.** Make the table's `ty` nest one form in the other, for example an Angle application whose argument is `Type::App { head: single(id), args: TypeArgs::Postfix(Box::new(Type::Name(path.clone()))) }`. Alternatively, narrow the doc and test name to the positions listed.

**Second reader.** I could not refute it. names.rs's module doc says "every keyword in every position a name can take", and the `name_positions` doc says "every position a name takes". crates/print/AGENTS.md also lists the "exhaustive tables of keywords" as part of what holds the printer. The only `Type::App` in the table is `TypeArgs::Angle` (names.rs:130-133), a line this commit edited. print.rs `ty` has a separate `TypeArgs::Postfix` arm with its own `self.long_ident(head)` call, so a defect there would leave `every_keyword_round_trips_in_every_name_position` green. `Postfix` appears elsewhere in the tests only in generate.rs's random `ty` and in one print.rs unit test, whose head is `list`. Mitigation: today's code is right, since the arm calls `long_ident`. generate.rs also draws heads from WORDS, which includes `type`, `let` and other keywords, so a crude quoting bug would probably be caught at random. The gap is therefore in the exhaustive claim, not a live wrong answer. The missing computation-builder, accessor and `use` positions predate this commit.

## 2. The doc of `NormalisedBinding::return_type` says the opposite of what FCS does

R4: tidiness. In `4fef564cb`, at `crates/cst/tests/all/common/normalised_ast/model.rs:923`.

**What goes wrong.** A reader, or whoever does #1568 and fills this field for other keywords, reads: "For `let!`, `use!` and `and!` it is the only record of the type, as FCS wraps no other binding's body in it". For `let x : int = 1`, FCS does wrap the body (`SynExpr.Typed(rhs, ty)`). The bindings it does not wrap are exactly the bang ones. As written, the reason is false, and it contradicts the second half of the same sentence.

**Evidence.** model.rs:923-926: "For `let!`, `use!` and `and!` it is the only record of the type, as FCS wraps no other binding's body in it; every other keyword's return type is the [`NormalisedExpr::Typed`] round `expr`". The same commit's comment in from_fcs.rs says the reverse: "whose type (its field 0) FCS wraps round every binding's body but a bang binder's". FCS's `mkSynBindingRhs` (SyntaxTreeOps.fs:798) builds `SynExpr.Typed(rhsExpr, ty, ...)` for an ordinary binding. `ceBindingCore` (pars.fsy:3599-3614) only sets `returnInfo`.

**Suggested fix.** Change the clause to "as FCS does not wrap a bang binding's body in it".

**Second reader.** I could not refute this. The doc at model.rs (`NormalisedBinding::return_type`, added by 4fef564cb) says that for `let!`, `use!` and `and!` the field is the only record of the type, "as FCS wraps no other binding's body in it". Read literally, that says FCS wraps no non-bang binding's body in its type. FCS does the reverse: `mkSynBindingRhs` (SyntaxTreeOps.fs) returns `SynExpr.Typed(rhsExpr, ty, ...)` whenever an ordinary binding has return info, while `ceBindingCore` (pars.fsy:3599-3614) only builds `returnInfo` and leaves the body bare. The next clause of the same sentence says every other keyword's type is the `Typed` round `expr`, so the sentence contradicts itself. The same commit's comments in from_fcs.rs ("wraps round every binding's body but a bang binder's") and from_cst.rs state it correctly. I found no reading that makes the clause true. The effect is documentation only: the code on both sides (`is_bang` in from_cst.rs and from_fcs.rs) is right, and no test or manifest is affected. The suggested rewording is correct.

## 3. The corpus module's docs still define `dropped` and "lowers whole" by declarations alone, which warn directives now break

R4: tidiness. In `6d1148437`, at `crates/cst/tests/all/print_roundtrip/corpus.rs:13`.

**What goes wrong.** `#nowarn "44"` followed by `let y = 1`. Every declaration lowers and none is dropped, so by the module doc the file is `dropped=0` and in the check-level population. The code gives `kept=1 dropped=1` and no check-level line. A reader of the manifest line `buildtools/fsyacc/fsyaccpars.fs kept=28 dropped=1` is told that a declaration was not modelled, when all 28 were.

**Evidence.** corpus.rs:13-14 defines `kept=K dropped=D` as "(declarations, counting a nested module's own declarations rather than the module)". Lines 20-21 define the population as files that lower whole, "no declaration dropped and at least one kept". The docs of `lower_whole` (line 116) and `whole_tree` (line 122) say the same. The commit's `lower_parse` now extends `tally.dropped` with one `WARN_DIRECTIVE` per directive token, and `whole_tree` tests `tally.dropped.is_empty()`. Only the docs of `WARN_DIRECTIVE` and `lower_parse` mention directives.

**Suggested fix.** In the module doc, say that D also counts each `#nowarn` or `#warnon` directive the parser read, and that a file holding one does not lower whole. Have the docs of `lower_whole` and `whole_tree` say "nothing dropped" instead of "no declaration dropped".

**Second reader.** I could not refute this. In corpus.rs at HEAD, `lower_parse` extends `tally.dropped` with one `WARN_DIRECTIVE` per directive token, `whole_tree` requires `tally.dropped.is_empty()`, and `every_corpus_tree_round_trips` prints `dropped.len()`. So `#nowarn "44"` then `let y = 1` gives `kept=1 dropped=1` and no check-level line; the commit's own test `a_warn_directive_is_dropped` asserts that `lower_whole` is None. The module doc still defines `kept=K dropped=D` as "declarations" and the population as files with "no declaration dropped and at least one kept". The docs of `lower_whole` and `whole_tree` repeat that condition, and by it this file would be in the population. The manifest does read `buildtools/fsyacc/fsyaccpars.fs kept=28 dropped=1`, and it was `dropped=0` before the commit. The behaviour is what the ticket asked for, and the ticket and commit message do call each directive "one dropped declaration". But that convention appears only in the docs of `WARN_DIRECTIVE` and `lower_parse`, and the `WARN_DIRECTIVE` doc itself says a directive "sits in no declaration", so the module doc is not saved by it. The effect is documentation only. A complete fix would also cover `Tally::dropped` in lower.rs ("Why each dropped declaration was dropped") and the census heading "dropped declarations by reason:", which have the same gap.

## 4. The stated reason for the bare lambda is false for a parameter that is a plain name

R4: tidiness. In `829a94520`, at `crates/print/src/print.rs:268`.

**What goes wrong.** `let x = (fun y -> y + 1)`. The comments say that F# names the compiled parameters after the lambda's only when the lambda is bare, and that otherwise the parameter is a generated `_arg1`. In fact F# names the parameter `y` in both spellings. The spellings differ only for a parameter that is not a plain name. In the motivating case, `fun (1.0 | 2.0) -> 1`, the bare lambda's parameter has no name and the parenthesised one's is `_arg1`. The same claim is made in crates/print/AGENTS.md:46, in the module doc at crates/cst/tests/all/print_roundtrip/lower.rs:17, and in the unit test's doc at print.rs:1669.

**Evidence.** print.rs: "F#'s checker reads a function's parameters off a lambda only when the lambda is the binding's body itself, not in parentheses; otherwise the compiled function's parameter is one it generates (`_arg1`)." AGENTS.md: "F#'s checker names the function's compiled parameters after the lambda's only when it is bare". FCS's `CombineSyntacticAndInferredValReprInfo` (CheckExpressions.fs:1752-1758) uses the arguments inferred from the checked expression when the syntax gives none (`| [], ais | ais, [] -> ais`). `InferValReprInfoOfExpr` names those from the lambda's own variables (`vs |> List.map (fun v -> Some v.Id)`). Issue 1570 says: "Only a parameter that is not a plain name shows it: `let x = fun y -> y + 1` and `let x = (fun y -> y + 1)` both name the parameter `y`." The manifest agrees: the three `let-bound fun | () (x: int)` lines read `the printing against (): same` before this commit, when the printer still wrote parentheses.

**Suggested fix.** Narrow the four sentences to the case that differs, for example: "a parameter that is not a plain name (`1.0 | 2.0`, `_`) compiles with no name under a bare lambda and with a generated one (`_arg1`) under a lambda in parentheses".

**Second reader.** FCS contradicts the comment. `InferLambdaArgs` (SyntaxTreeOps.fs:700) does read syntactic argument info only off a bare `SynExpr.Lambda`. But when that gives none, `CombineSyntacticAndInferredValReprInfo` uses the arguments inferred from the checked expression (`| [], ais | ais, [] -> ais`), and `InferValReprInfoOfExpr` names them from the lambda's own variables (`Some v.Id`). So `let x = (fun y -> y + 1)` still names its parameter `y`, not `_arg1`. Issue 1570 says so outright. The manifest agrees: the three `let-bound fun | () (x: int)` lines already read `the printing against (): same` in the parent commit, when the printer still wrote parentheses. That makes print.rs:268-271 ("otherwise the compiled function's parameter is one it generates (`_arg1`)") and AGENTS.md ("only when it is bare") false for plain names, and lower.rs:17-19 makes the same "only when it is bare" claim. The unit test's doc at print.rs:1669 is weaker: it says F# names the parameters after a bare lambda and does not say "only", so it is misleading at most. The behaviour is correct; only the stated reason is wrong.

## 5. `binding_value`'s doc says a return type is the only unparenthesised annotation after a binding's `=`, which F#'s grammar contradicts

R4: tidiness. In `829a94520`, at `crates/cst/tests/all/print_roundtrip/lower.rs:719`.

**What goes wrong.** `let foo = a : int` has an annotation with no parentheses between it and the `=`, and it is not a return type. It normalises to the same `Typed` body as `let foo : int = a`. So a `Typed` body with no `Paren` does not show that the source wrote a return type, which is what the comment gives as the reason the match below it is right. The code itself only declines more because of this, so no wrong answer follows. The stated invariant is wrong for anyone who builds on it.

**Evidence.** The comment: "The normalised AST holds a return type as an annotation of the body, which is the only annotation with no parentheses between it and the binding's `=`." FCS's pars.fsy: a binding's right side is `typedExprWithStaticOptimizationsBlock`, which reaches `typedSequentialExpr: sequentialExpr COLON typeWithTypeConstraints { SynExpr.Typed(...) }`. The repo's own differential holds this shape: crates/cst/tests/all/parser_diff_let_bindings.rs:1730, `assert_asts_match("let foo = a : int\n")`.

**Suggested fix.** Delete the clause from "which is the only annotation" on. If a reason is wanted, say that an unparenthesised annotation written after the `=` normalises alike and is declined too.

**Second reader.** The sentence is false as written. In pars.fsy a binding's right side reaches `typedSequentialExpr: sequentialExpr COLON typeWithTypeConstraints`, which gives `SynExpr.Typed` with no `Paren`. The repo's own `diff_ast_let_rhs_type_annotation` (parser_diff_let_bindings.rs) holds `let foo = a : int` to that shape and says so in its doc. So an unparenthesised `Typed` body in the normalised AST can come from an annotation after the `=` as well as from a return type. One mitigation: in the common one-line form `let x = fun y -> y : T`, the lambda's own body takes the annotation, so the sentence is nearly true for the lambda case that the match tests. But it is stated for annotations in general. The only effect on the code would be an extra decline, so this is a wrong comment and not a wrong answer.

## 6. A test comment narrates the change instead of describing the code

R4: tidiness. In `dfa02919f`, at `crates/cst/tests/all/print_roundtrip/check_level.rs:1048`.

**What goes wrong.** The comment on the `a[0]` row says what happened before this commit. AGENTS.md ("Comments") asks for the present state, not a delta from an earlier version. After the merge, "already" refers to nothing in the file.

**Evidence.** `// An atomic indexer was declined already.` above `("let r (a: int list) = a[0]\n", false),`

**Suggested fix.** Write `// An atomic indexer is declined by its own mark (`bracket_indexer`).`, or delete the comment.

**Second reader.** The comment is there as quoted: `// An atomic indexer was declined already.` above the `a[0]` row in `the_lowering_declines_an_index_on_a_receiver_that_is_not_atomic`, and dfa02919f added it. "Was declined already" describes the state before the commit. AGENTS.md ("Comments") and the night brief ("Comments in the code describe the code as it is now, not what changed") both forbid that. No ruling exempts test comments. It is trivial, with no effect on behaviour. The present-tense fact is that the atomic form is declined by its own mark, `bracket_indexer`.

