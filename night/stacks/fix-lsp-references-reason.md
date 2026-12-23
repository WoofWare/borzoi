# Fix what the review found in `lsp-references-reason`

Stack `fix-lsp-references-reason`. Branch: `claude/night/fix-lsp-references-reason`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/lsp-references-reason.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/lsp-references-reason` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/lsp-references-reason
    git switch -c claude/night/fix-lsp-references-reason FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of lsp-references-reason`, so the coordinator knows you have finished.

## 1. A named-argument label inside an accessor lambda (`_.M(x = …)`) is now listed as a use of the local `x`

R1: wrong on realistic code. In `89dbb904c`, at `crates/sema/src/resolve/exprs.rs:732`.

**What goes wrong.** A valid F# 8+ file:

module M
let startIndex = 1
let f (xs: string list) = xs |> List.map _.Substring(startIndex = startIndex)

Find-references on the binder `startIndex` now returns the label (left of `=`) as a use, and a cursor on the label is served the local's references. FCS rewrites `_.Substring(…)` to `fun a -> a.Substring(…)`, a method call, so the label is String.Substring's parameter `startIndex` and not the module value. Before this commit the deleted syntactic filter dropped that range, so find-references declined. It is a regression from a decline to a wrong answer. It also breaks the claim that the resolver records a label only where `callee_kind` proves the callee a function. The label should have no target.

**Evidence.** `resolve_dot_lambda_body` (exprs.rs:728-735) handles `Expr::App(e)` with `if let Some(a) = e.arg() { self.resolve_expr(&a); }`. It never calls `callee_kind` or `resolve_method_args`. The paren's inner `App[InfixApp[startIndex, =], value]` then goes through `resolve_app`, whose infix level uses `Callee::Function` and resolves the ident with `resolve_name_use`. `is_named_arg_label` only switches off the opened-type fallback there, so the module value is recorded.

The deleted `ambiguous_argument_label_ranges` iterated `root.descendants_of::<Expr>()`, so it covered this App.

FCS: CheckExpressions.fs:5999 desugars DotLambda with `pushUnaryArg`. SyntaxTreeOps.fs:68-77 turns `App(Atomic, Ident M, arg)` into `App(Atomic, LongIdent [_arg; M], arg)`. That is an ordinary method application, whose arguments go through `GetMethodArgs`, and `RecordNamedArgsOfMethodApplication` records the label as the parameter.

No test covers it: the heads in resolve_named_args_diff's `matrix_calls` have no `_.M`, and resolve_scoping.rs's `dot_lambda_*` tests pass only plain arguments.

**Suggested fix.** In the App arm of `resolve_dot_lambda_body`, call `self.resolve_method_args(&a, Callee::MaybeNamed)` instead of `self.resolve_expr(&a)`. The spine there is always a member access. Add a `_.M(«a» = ‹a›)` program to resolve_named_args_diff's CALLS.

**Second reader.** I could not refute this. `Expr::DotLambda` calls `resolve_dot_lambda_body`. Its App arm (exprs.rs:728-735) passes the argument to plain `resolve_expr` and never reaches `callee_kind` or `resolve_method_args`. The Paren's inner `App[InfixApp[startIndex, =], value]` then goes to `resolve_app`. Its infix level is `Callee::Function`, so the label is resolved by `resolve_name_use(&tok, !is_label)`. `is_label` only turns off the opened-type fallback, so a value in scope is still recorded. Inference can't correct it, because a resolver answer is served first. FCS desugars DotLambda with `pushUnaryArg` into `App(Atomic, LongIdent[_arg; Substring], arg)`. That is an ordinary method application read by `GetMethodArgs`, so the label is the parameter. The deleted `ambiguous_argument_label_ranges` visited every `Expr::App` descendant, including this one, so find-references used to drop the range. The program is valid F#, and the result contradicts the commit's claim that a label is recorded only where `callee_kind` proves a function. The resolver fault is older (hover and go-to-definition already served it), but the wrong references list is new. No test has an `_.M(label = value)` head. I read this from source; adding that call to `CALLS` in resolve_named_args_diff would confirm it.

## 2. False `[]` for a method or constructor parameter whose only use is a named argument in another file

R1: wrong on realistic code. In `03b3d6932`, at `crates/lsp/src/handlers/references.rs:474`.

**What goes wrong.** A project that folds, with two Compile items. A.fs: `module A` / `type C =` / `    static member M(used: int) = 1`. B.fs: `module B` / `let r = A.C.M(used = 2)`. The cursor is on `used` in A.fs, declaration left out. The parameter is `Resolution::Local`, so both `collect_locations` and `every_spelling_answered` look at A.fs only. The binder is the only `used` token there and it is answered, so the server sends `[]`. FCS reports `used` in B.fs as a use of that parameter. It should refuse, naming B.fs line 2. The same happens for an unused primary-constructor parameter set by name from another file (`C(timeout = 3)`).

**Evidence.** references.rs:473-476: `Resolution::Local(_) => decl_file..decl_file + 1`. Method parameters are Locals that record themselves: `resolve_member_binding` in sema resolve/types.rs:1522 calls `pattern_locals(l.args(), BinderRole::Param)`, and `pattern_binders` in exprs.rs does `Resolution::Local(id)` then `self.record(range, res)`. In FCS, `RecordNamedArgsOfMethodApplication` (CheckExpressions.fs, about line 3308) sinks `Item.OtherName (Some calledArgId, ..., calledArgId.idRange)` at the caller's label with ItemOccurrence.Use. `ItemsAreEffectivelyEqual` (NameResolution.fs:2245) equates `Item.OtherName (ident = Some id)` with `ValUse vref` when `id.idRange` equals `vref.DefinitionRange` and the names match.

**Suggested fix.** Don't treat a `DefKind::Parameter` as file-scoped here. Either scan every Compile item for it, or drop the `Resolution::Local` arm and always scan all items. Correct the doc sentence at line 442 to match.

**Second reader.** Traced and not refuted. `resolve_member_binding` runs `pattern_locals(l.args(), BinderRole::Param)`, which records `used` as `Resolution::Local`. `occurrence_key` leaves it Local because it is not a placed type. `collect_locations` therefore scans A.fs only, and so does references.rs:473-476. The binder is the only `used` token in A.fs and it is answered, so the server sends `[]`. FCS's `RecordNamedArgsOfMethodApplication` sinks `Item.OtherName` with the parameter's own idRange at the label in B.fs, and `ItemsAreEffectivelyEqual` equates that with the parameter's Val. The same call in the declaring file would refuse, because its label token is unrecorded. The plan does say to scan one file for a local that isn't a type. But the commit claims 'every file that could use it', and the maintainer's ruling is that an empty list means no uses. Primary-constructor parameters take the same route through `primary_constructor_locals`. An fcs-dump `uses-project` run on the two files would confirm the FCS side, which I read from source only.

## 3. False `[]` for an operator whose use is not an IDENT_TOK spelled like its definition: `(?)`, and `~`-prefixed operators

R1: wrong on realistic code. In `03b3d6932`, at `crates/lsp/src/handlers/references.rs:494`.

**What goes wrong.** One file in a project that folds: `module Ops` / `let (?) (m: Map<string, int>) (key: string) = m.[key]` / `let v = (Map.ofList [ "a", 1 ])?a`. The cursor is on the `?` in `(?)`, declaration left out. The answer is `[]`, but FCS reports a use of `op_Dynamic` at the `?` on line 3. It should refuse. The same scan also misses a deferred prefix use. For `let (~%%) (x: int) = x`, a use `%%5` that the resolver defers is spelled `%%`, not `~%%`, so the scan skips it and `[]` is given; an ordinary name in that position gets UndecidedUse.

**Evidence.** references.rs:494-496 considers only tokens of kind `IDENT_TOK` whose text equals the binder's. The binder's `?` is an IDENT_TOK: `is_paren_operator_name` in classify.rs admits `Token::QMark`, and `consume_paren_op_value` bumps the operator as IDENT_TOK, so `single_identifier` accepts it. The use is not: `parse_dynamic_tail` (expr_atom.rs:3952) does `bump_into(SyntaxKind::QMARK_TOK)`. The resolver records nothing for it: `Expr::Dynamic` in sema resolve/exprs.rs:131 resolves only the left side and a parenthesised argument. FCS's `TcExprThenDynamic` (CheckExpressions.fs, about line 5805) builds `mkSynInfix mQmark e1 "?" argExpr`, which looks the operator up at the `?`. For the prefix form, `prefix_op_name` (crates/assembly/src/op_name.rs) documents that `-`, `+`, `%`, `%%` and others are renamed `~` plus their spelling at a use.

**Suggested fix.** Answer `UnsearchableName` when the target's name is an operator spelling (`borzoi_assembly::op_name::is_operator_spelling`), as is already done for active patterns.

**Second reader.** Traced and not refuted. `(?)` as a let head is admitted by `is_paren_operator_name` (Token::QMark), and `consume_paren_op_value` bumps it as IDENT_TOK. `single_identifier` therefore returns `?`, and the UnsearchableName guard does not fire. The use is bumped as QMARK_TOK in `parse_dynamic_tail`. `Expr::Dynamic` in the resolver resolves only the left side and a parenthesised argument, so nothing is recorded at the `?`. The scan looks only at IDENT_TOK, so it finds no undecided token and gives `[]`. FCS's `TcExprThenDynamic` rewrites to `mkSynInfix mQmark e1 "?" arg`, an ordinary lookup of op_Dynamic at the `?` range, so it is a use. The prefix half also follows from the code: a use `%%` is not the text `~%%`, so a deferred one would be skipped. I did not find a specific deferring input for that half; the `(?)` case alone carries the finding.

## 4. A mistyped union-case field label is now listed as a use of a same-named local

R2: wrong on contrived input. In `89dbb904c`, at `crates/sema/src/resolve/exprs.rs:1482`.

**What goes wrong.** module M
type Shape = Circle of r: float
let radius = 1.0
let c = Circle(radius = 2.0)

FCS rejects the file (Circle has no field `radius`) and records nothing at that `radius`. The resolver sees that `radius` is not one of the case's fields, reads the argument as an equality and records the module value. Find-references now lists it, where the deleted filter declined.

The commit message discloses only a two-argument variant, `Case(x = true, a = true)`, and says the matrix asks one argument. This one-argument form is wrong too, whenever the field's type is not bool or a type variable. The file does not type-check, so the repo's own named-argument oracle would not grade it, but it is a normal state while a field is being renamed.

**Evidence.** `is_named_arg` for `Callee::Case(id)` is `Some(Some(fields)) => fields.contains(&name)`: field names only, never the field's type.

FCS, CheckExpressions.fs around 9384-9402: when the name is not a field, the argument is kept as a positional equality only if `isSpecialCaseForBackwardCompatibility` holds. That needs no named field seen so far and an argument type that is bool or `TType_var`. Otherwise it raises `tcUnionCaseConstructorDoesNotHaveFieldWithGivenName` before checking the argument, so no use is recorded.

The new module docs in crates/lsp/src/handlers/references.rs:11-14 say that a union case with no field of that name means `name = value` is an equality.

**Suggested fix.** Decline: have `is_named_arg` answer true for every `Callee::Case`, and list the `Case (a = a)` equality cells in MAY_DECLINE. If the equality reading of cases is worth keeping, narrow the module docs and the commit's claim to files FCS accepts.

**Second reader.** The trace holds. `Circle` resolves to an in-file union case, so the callee is `Callee::Case(id)` with fields `["r"]`. `is_named_arg` checks field names only, so `radius` is read as an equality operand and the module value is recorded. In FCS (CheckExpressions.fs, the `None` branch of the named-argument loop), a name that isn't a field stays positional only if the argument type is bool or a type variable. For float it raises `tcUnionCaseConstructorDoesNotHaveFieldWithGivenName` before the arguments are checked, so no use is recorded there. The deleted filter dropped this range, so find-references moved from declining to listing a use FCS doesn't report. The new module docs are also false here: they say a case with no field of that name makes `name = value` an equality. The commit discloses only the two-argument variant and implies that one argument is covered. The best counter-argument is that FCS rejects the file and the named-argument oracle doesn't grade rejected programs. But no ruling puts F# files with type errors out of scope (that ruling is about MSBuild projects), and ruling 1 counts contrived input. The input is ill-typed, so R2 is right. Running fcs-dump on the file would confirm that no use is recorded.

## 5. False `[]` for a type or union case in a headerless file that a later file uses through the file's implicit module

R2: wrong on contrived input. In `03b3d6932`, at `crates/lsp/src/handlers/references.rs:474`.

**What goes wrong.** A project whose Compile items are `Helpers.fsx` then `Main.fs`. Helpers.fsx has no module header: `type Colour = Red | Green`. Main.fs: `module Main` / `let c : Helpers.Colour = Helpers.Red`. The cursor is on `Colour` (or `Red`) in Helpers.fsx, declaration left out. The answer is `[]`, though FCS has a use in Main.fs. F# accepts this project, because a script needs no module declaration. It should refuse.

**Evidence.** In sema resolve/decls.rs:700 a type is pushed to `placed_types` only `if !self.lexical.anonymous_root`, so `placed_type_index` is None, `occurrence_key` leaves the target a `Local`, and line 474 scans the declaring file alone. Cases there also stay `Resolution::Local(id)` (resolve/types.rs:448 and 471). This contradicts the doc comment at line 442, which says the files are `the declaring file for a local that is not a type, and every Compile item otherwise`. FCS's `FileRequiresModuleOrNamespaceDecl` (ParseAndCheckInputs.fs) is `not (isLast && isExe) && not (IsScript fileName)`. workspace.rs has a test that a `<Compile>`-listed .fsx is treated as compiled.

**Suggested fix.** The same change as for parameters: drop the `Resolution::Local` arm and scan every Compile item. Or keep it only for kinds that cannot be named from another file.

**Second reader.** Traced and not refuted. In a headerless file `anonymous_root` is true, so decls.rs:700 pushes no placed type and `placed_type_index` is None. `export_case` returns None there, so cases stay `Resolution::Local`. The target stays Local, only the declaring file is scanned, and the answer is `[]`. This contradicts the function's own doc, which says every Compile item is searched for a type. FCS's `FileRequiresModuleOrNamespaceDecl` exempts scripts, so a non-last .fsx Compile item is accepted and its implicit module `Helpers` can be named from Main.fs. The project is therefore not out of domain. workspace.rs tests that a listed .fsx is treated as compiled, and `ParseInputs` and `build_parses` do not refuse one. The shape is rare, which fits R2. An FCS run on the two files would confirm the use.

## 6. The change to inference's `is_named_arg` has no test that fails without it

R3: a test checks less than it claims. In `89dbb904c`, at `crates/sema/src/infer/members.rs:1278`.

**What goes wrong.** Put the old `op.syntax().text().to_string().trim() == "="` back in `infer::members::is_named_arg`. By the commit's own account no test isolates it, so the suites stay green. An input that reaches it is `System.String.IsNullOrEmpty(value (* c *) = "a")`: with the old test `CallArgs::of` reads the argument as one positional bool, and with the new one the call is a named-argument shape and declines.

**Evidence.** The commit message says "No test isolates inference's twin." The new `(* c *) =` spelling was added only to resolve_named_args_diff, which runs `resolve_file` and never inference. The existing inference test, infer_static_call_diff.rs:359 `named_argument_static_call_defers`, uses only `strA = "a", strB = "b"` with no comment.

**Suggested fix.** Add the commented single-argument call above as a second source in `named_argument_static_call_defers`, asserting no type and no recorded member, and check that it fails with the old text comparison.

**Second reader.** Confirmed by reading. The commit message itself says "No test isolates inference's twin", and the brief asks for a mutation check on any new guard. The `(* c *) =` spelling occurs in only two places under the sema and lsp tests. One is resolve_named_args_diff, which calls `resolve_file` and never inference. The other is handlers_references.rs, on `C.M(x (* comment *) = x)` with `C` undeclared, so inference has no method group to read. The inference tests with named arguments (`named_argument_static_call_defers`, and the `named-argument-related-to-the-candidate` pin) have no comment before the `=`. The suggested input does reach the changed line. With the old text comparison, `CallArgs::of` leaves `not_positional` as None, so `call_regime` goes on to look up the single-candidate `IsNullOrEmpty`, which existing tests show it commits to. With the new check it returns `MethodArgShape` and declines. The code is correct today, so this is only a missing test. I did not run the mutation.

## 7. No test reaches the `UnsearchableName` guards or the `Attribute` spelling rule

R3: a test checks less than it claims. In `03b3d6932`, at `crates/lsp/src/handlers/references.rs:456`.

**What goes wrong.** Delete the `ActivePattern | ActivePatternCase` check. For `let (|Even|Odd|) n = if n % 2 = 0 then Even else Odd` with a `match` on `Even`, nothing in the tests would notice the case token's answer changing from a refusal. Likewise delete the `strip_suffix("Attribute")` block: an undecided `[<Foo>]` would no longer refuse the empty list of `FooAttribute`, and nothing fails.

**Evidence.** Searching crates/ for `UnsearchableName` finds only its definition, its message, the three returns in references.rs, and the label table at references_refusals.rs:334. The manifest references_refusals.txt has no `unsearchable name` line: the only new refusal in it is `one file searched`, 15 times. No fixture in references_served_target_exhaustive.rs or handlers_references.rs defines an active pattern. The one Attribute test (handlers_references.rs:601) has a use the resolver records, so its list is never empty and the scan never runs. The commit message lists mutations only for the token check and the single-file case.

**Suggested fix.** Add two cases to handlers_references.rs in the plain project: an active-pattern case token that must give `UnsearchableName`, and a `FooAttribute` type with an undecided `[<Foo>]` that must give `UndecidedUse`.

**Second reader.** The gap is real. In the tests `UnsearchableName` appears only in the label table at references_refusals.rs:334. No references fixture (FIXTURES, handlers_references.rs, handlers_references_diff.rs, references_refusals.rs) defines an active pattern. The only Attribute test runs in a file with no project and its use is recorded, so `every_spelling_answered` never runs on it. The brief requires a mutation check on every new guard, and the commit lists none for these two. One detail of the report is wrong. In its `(|Even|Odd|)` example with `then Even else Odd`, removing the guard would probably still refuse, as UndecidedUse, because the body's `Even` is declined. The guard decides between a refusal and `[]` only where every `Even` token is answered, for example a partial pattern whose body doesn't spell the case. A new test should use that shape or assert the exact reason. The `ActivePattern` arm is also redundant with `single_identifier`; the `ActivePatternCase` arm is not.

## 8. The commit message lists the full suites as run, with "results: PENDING"

R4: tidiness. In `89dbb904c`, at `crates/lsp/src/handlers/references.rs:1`.

**What goes wrong.** A reader of the merged history sees "Ran: … the full borzoi, borzoi-sema and borzoi-corpus-diff suites (results: PENDING)" on a commit that changes the resolver, inference and find-references. The message never says whether they passed. It also says that sema's ignored corpus sweeps and the whole-project gate were not run.

**Evidence.** The last paragraph of 89dbb904c's message. The previous commit, ca4f545db, relies on it: "The next commit runs the full suite over it."

**Suggested fix.** Before merging, replace "PENDING" with the actual results, or say that the suites were not run.

**Second reader.** Confirmed with `git log -1 --format=%B 89dbb904c`. The last paragraph lists "the full borzoi, borzoi-sema and borzoi-corpus-diff suites (results: PENDING)", and nothing in the message gives an outcome. The brief requires "which test groups you ran and their results. Say plainly if something wasn't run." The placeholder does neither. The previous commit, ca4f545db, defers its own full-suite run to this one. A later commit on the branch does report a passing borzoi suite, but that isn't recorded here and says nothing about borzoi-sema, whose resolver and inference this commit changes. The report is right that the sema sweeps and the whole-project gate are stated as not run; that part meets the brief. Only the message is wrong, so R4 is right. The same PENDING placeholder is in several other commits on this branch, including 17de37cc4.

## 9. The integration test's doc still says references answers null/empty and that hover is the one exception

R4: tidiness. In `edc5540b0`, at `crates/lsp/tests/all/lsp_integration.rs:936`.

**What goes wrong.** This is about a doc comment, not an answer. For `let _ = nowhere` with the cursor on `nowhere`, the test now asserts that textDocument/references is refused with RequestFailed. Its doc comment still says the navigating handlers "must still answer `null`/empty" and that "Hover is the one exception". A reader who trusts the doc would take the refusal for a regression.

**Evidence.** lsp_integration.rs:936-940 reads: "The handlers that *navigate* or *fabricate* a result must still answer `null`/empty rather than guess ... Hover is the one exception: it now *explains* why definition is unavailable". The commit rewrote the references block in the same function to `.request_or_error::<References>(..).expect_err("references refuses a name it cannot identify")` and to check the code against `ErrorCode::RequestFailed`. It left the doc comment alone, and the text is still there at the head of the branch.

**Suggested fix.** Reword the doc comment: definition answers null and documentSymbol an empty outline; hover explains, and find-references refuses with hover's reason. Drop "the one exception".

**Second reader.** I couldn't refute this. At the head, the doc on `unresolvable_cursor_yields_null_for_navigating_handlers` (lsp_integration.rs, about lines 936-941) still says the handlers that navigate or fabricate a result "must still answer `null`/empty" and that "Hover is the one exception". The body of the same function now does `request_or_error::<References>(..).expect_err(..)` and asserts `RequestFailed`. The doc was accurate in the parent commit, where the test asserted `refs.is_empty()`; edc5540b0 rewrote that block and left the doc alone. No later commit on the branch fixes it. The inline comment ("References - refused, not an empty list") is right, so the harm is limited to a self-contradicting doc. No answer is affected and the assertions are correct, so R4 is the right label.

## 10. The new `reason` closure separates the serving-precedence comment from the call it describes

R4: tidiness. In `44a226337`, at `crates/lsp/src/handlers/references.rs:798`.

**What goes wrong.** This affects reading only. In `single_file_references`, the comment "The serving precedence with no inference to consult: the resolver's answer, else its deferral." used to sit directly above `served_resolution_with_range(&resolved, None, byte)`. The commit inserted a second comment and the `reason` closure between them. The precedence comment now runs straight into "What hover explains at the cursor..." and appears to describe the closure.

**Evidence.** At the head, lines 798-800 are "// The serving precedence with no inference to consult: the resolver's / // answer, else its deferral. / // What hover explains at the cursor, read on its own as hover reads it.", followed by `let mut reason = || {`. The call the first comment is about is at line 807. In the parent commit the comment was immediately above that call.

**Suggested fix.** Move the two-line precedence comment down to just above `let Some((_, target_res)) = served_resolution_with_range(&resolved, None, byte) else {`.

**Second reader.** I couldn't refute this. The diff of 44a226337 inserts "What hover explains at the cursor, read on its own as hover reads it." and the `let mut reason = || {..}` closure between the comment "The serving precedence with no inference to consult: the resolver's answer, else its deferral." and the `served_resolution_with_range(&resolved, None, byte)` call it describes. At the head, lines 798-800 are one run-on comment block above the closure and the call is at line 807, with no comment of its own. The precedence sentence describes the call, not the closure, which reads hover's reason. This is misplaced comment text only, with no effect on behaviour, so R4 is right.

## 11. The commit message says corpus-diff's handler differential passes, but also says that suite is pending and the gate wasn't run

R4: tidiness. In `edc5540b0`, at `crates/corpus-diff/tests/project_resolution.rs:4194`.

**What goes wrong.** Someone landing this commit reads "The four harnesses of stage 1 (dispatch_coalescing, path_equal_buffers, walk_stack_bound, and corpus-diff's handler differential) pass unchanged". The same message says "The whole-project gate was not run" and "the full borzoi and borzoi-corpus-diff suites (results: PENDING)". An ordinary `cargo test` of corpus-diff doesn't run the differential, because the tests that drive it are ignored. So the message records no run that supports the claim. 17de37cc4 also ends with "the full borzoi suite (result: PENDING)".

**Evidence.** The differential is `handler_diff::compare_handlers`, called from corpus-diff's lib.rs:3062. The tests that drive it with real answers are marked `#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]`: `handler_fixtures_agree_with_fcs` at project_resolution.rs:4194-4195 and `a_planted_wrong_type_is_a_divergence` in handler_diff.rs. The message's "Ran:" list names no ignored test and no gate step.

**Suggested fix.** Remove corpus-diff's handler differential from the "pass unchanged" sentence, or run it and say so. Replace both PENDING notes with the actual results before landing.

**Second reader.** I couldn't refute this. The message of edc5540b0 says the four harnesses, including "corpus-diff's handler differential", "pass unchanged". Its "Ran:" list names dispatch_coalescing, path_equal_buffers and walk_stack_bound, but nothing from corpus-diff except "the full borzoi and borzoi-corpus-diff suites (results: PENDING)", and it says the whole-project gate was not run. The differential (`handler_diff::compare_handlers`, reached through `compare_project_handlers` in lib.rs) needs the FCS project oracle. In project_resolution.rs every caller of `run_project_corpus_diff_with_options` is an `#[ignore]`d test: `handler_fixtures_agree_with_fcs`, `a_byte_order_mark_moves_no_handler_fixture_verdict`, `hover_types_are_graded_per_kind` and the corpus sweep. `a_planted_wrong_type_is_a_divergence` is ignored too. An ordinary `cargo test` therefore runs only the grading unit tests, such as `only_a_references_request_failed_is_a_decline`. The brief requires the commit to give the test groups run "and their results" and to say plainly if something wasn't run. 17de37cc4 does also end with "(result: PENDING)", and so do 5a6babe35 and 03b3d6932, which the report doesn't list. Reading can't show whether the author ran the ignored tests without recording it; running `handler_fixtures_agree_with_fcs` with `--ignored` at edc5540b0 would settle whether the claim is true. The defect is in the message, not evidence of a failure, so R4 is right.

## 12. The doc comment on `UsesUnknown::refusal` describes the other reasons as answered "as it did before"

R4: tidiness. In `edc5540b0`, at `crates/lsp/src/handlers/references.rs:109`.

**What goes wrong.** This is a comment only. In this commit the doc on `refusal` ends: "`None` for every other reason, which the server answers as it did before." That describes the change, not the code, and AGENTS.md asks for comments that state the present behaviour. The next commit on the branch, 5a6babe35, rewrites this doc, so the text is gone at the head. It matters only because each commit lands as its own pull request.

**Evidence.** `git show edc5540b0:crates/lsp/src/handlers/references.rs`, line 86: "other reason, which the server answers as it did before." The actual behaviour is in `references_response` in the same commit: NoText is sent as null, and NoName, UndecidedDefines and NotAnalysed as `[]`.

**Suggested fix.** In edc5540b0, write "`None` for every other reason, which the server answers with `null` (`NoText`) or `[]`".

**Second reader.** I couldn't refute this. At edc5540b0, references.rs lines 85-86 read "`None` for every other reason, which the server answers as it did before." AGENTS.md ("Comments") asks for comments that describe the current state and not a delta from a previous version, and the brief repeats that rule. The phrase also doesn't tell the reader what the answer is: in the same commit `references_response` sends null for `NoText` and `[]` for `NoName`, `UndecidedDefines` and `NotAnalysed`. The next commit, 5a6babe35, rewrites the doc, and the phrase is absent at the head. It matters only because the brief says each commit lands as its own pull request and must stand on its own. That makes it a very minor, short-lived R4. The cited line 109 is a line number at the head; the text is at line 86 of edc5540b0.

## 13. The `OneFileSearched` message gives three causes, none of them true when the project's fold was refused

R4: tidiness. In `03b3d6932`, at `crates/lsp/src/handlers/references.rs:126`.

**What goes wrong.** P.fsproj evaluates and lists `Lib.fs` and `Gen.fs`, and Gen.fs isn't on disk yet (a generated file). In Lib.fs, `let limit = 2`, cursor on `limit`, declaration left out. Refusing is right, but the message says the file `is in no project, its project doesn't evaluate, or it is a signature file`. The file is in a project that evaluates and isn't a signature. The real cause is the unreadable Compile item. A file whose tree depends on a doubted LangVersion gets the same wrong explanation.

**Evidence.** `project_references` returns `alone` whenever `resolved_prefix_and_env_watched` gives None. `build_parses` (semantic.rs:2735-2740) refuses with `FoldRefusal::UnreadableCompileItem` after the evaluation has been accepted, and with `ParserPanic`, `LanguageVersionShape` and `UnexpectedParseRoot` later. The test `missing_file_yields_none` (semantic.rs) pins that a missing Compile item blanks the whole project. The enum's doc comment and the commit message list the same three causes.

**Suggested fix.** Shorten the sentence and the doc comment to what is known: this file was searched alone, so another file may use the symbol. Drop the list of causes.

**Second reader.** Traced and not refuted. If a Compile item is missing on disk, the evaluation is accepted and `build_parses` then returns `FoldRefusal::UnreadableCompileItem`. `resolved_prefix_and_env_watched` gives None and `project_references` returns `alone`. `single_file_references` then finds nothing and answers `OneFileSearched`. The message says the file 'is in no project, its project doesn't evaluate, or it is a signature file', and all three are false here. ParserPanic and the language-version refusal reach the same exit. The refusal itself is right; only the stated cause is wrong. The plan names the same three causes, but that doesn't make the message true.

## 14. The commit message says nothing calls `ask_hostfxr` yet, but SDK discovery does

R4: tidiness. In `d5e688939`, at `crates/lsp/src/sdk_discovery.rs:1014`.

**What goes wrong.** The message rejects the plan's sentence (on Windows a project that names an SDK gets no answer needing a package or framework) because `that consequence isn't true today`. At this commit the stated reason is false: every SDK pick is confirmed by asking hostfxr, and off Unix the asker returns no answer, so discovery declines the pick. The README sentence itself is accurate; only the message is wrong.

**Evidence.** main.rs:60-62 calls `.ask_hostfxr_in(borzoi::sdk_host::HostfxrAsker::new(helper))`. `confirm` (sdk_discovery.rs:1014-1016) matches `self.ask_hostfxr(asker, observer)` and does `Ok(None) => return decline("hostfxr gave no answer")`. `HostfxrAsker::ask` (sdk_host/asker.rs) returns `None` under `#[cfg(not(unix))]`. The message relied on crates/lsp/AGENTS.md, whose line `Nothing makes the call yet` is out of date.

**Suggested fix.** Delete the `Different from the plan's suggested text` paragraph from the commit message. Fix the stale AGENTS.md sentence separately.

**Second reader.** Confirmed. main.rs passes a `HostfxrAsker` to the workspace. sdk_discovery.rs:871 calls `self.confirm` for every `Pick::Confirmed` (the other variant is test-only), and `confirm` declines when the asker gives no answer. `HostfxrAsker::ask` returns None under `cfg(not(unix))`. So the message's reason for rejecting the plan's sentence, 'that consequence isn't true today', is false at this commit. It repeats a stale line in crates/lsp/AGENTS.md ('Nothing makes the call yet'). The README text is accurate, so only the commit message and that AGENTS.md line need fixing.

## 15. Two commit messages list the full test suites as run, with the result `PENDING`

R4: tidiness. In `03b3d6932`, at `crates/lsp/src/handlers/references.rs:1`.

**What goes wrong.** Someone reading the history can't tell whether the full suites passed. 03b3d6932 ends `the full borzoi suite (result: PENDING)`, and 5a6babe35 ends `the full borzoi and borzoi-corpus-diff suites (results: PENDING)`. Both are under `Ran:`.

**Evidence.** `git log -3 --format=%b` shows both PENDING lines. The brief asks each commit for the test groups run and their results, and to say plainly if something wasn't run.

**Suggested fix.** Replace each PENDING with the actual result, or move the suite to a `not run` line, before merging.

**Second reader.** Confirmed by `git log`: 03b3d6932 ends 'the full borzoi suite (result: PENDING)' and 5a6babe35 ends '(results: PENDING)', both under 'Ran:'. The brief asks for the groups run and their results, and to say plainly if something wasn't run. The report undercounts: edc5540b0 has the same PENDING line, and so do earlier commits below it.

## 16. Removing `missing_buffer_returns_none` also deleted the next test's doc comment

R4: tidiness. In `5a6babe35`, at `crates/lsp/tests/all/handlers_references.rs:398`.

**What goes wrong.** The test `an_unbound_name_has_a_symbol_reason` remains but lost its two-line doc comment. The commit message's `Deleted:` list names only the null answer and the other test, so this looks accidental.

**Evidence.** The diff removes `/// A cursor on a name the analyzer did not identify has no list: the` and `/// handler says why, with the reason hover explains there.` together with the deleted test. At the parent commit those lines sit directly above `fn an_unbound_name_has_a_symbol_reason`.

**Suggested fix.** Restore the two lines above `an_unbound_name_has_a_symbol_reason`.

**Second reader.** Confirmed. The diff of 5a6babe35 removes the two `///` lines that sat directly above `fn an_unbound_name_has_a_symbol_reason`, together with the deleted test. At the head that test has no doc comment. The commit's 'Deleted:' paragraph does not mention it, and the comment was still true. It is a trivial loss with no effect on behaviour.

