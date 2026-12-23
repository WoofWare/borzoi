# The printer and the print tests' lowering stop turning a program into a different one

Stack `print-lowering`. Branch: `claude/night/print-lowering`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** Every ticket edits crates/cst/tests/all/print_roundtrip/lower.rs or the corpus reader beside it, and moves, or must be shown not to move, the same two corpus manifests. Each changes a different function there. In every one the first failing test is pure Rust; FCS is needed only for the check-level pairs and to regenerate manifests. 1570 is first because it is the only wrong output of the product itself. Issue 1563 appears twice on purpose: its two halves have different causes and are two commits. Foundation 1780 runs tonight as another stack from the same commit and edits some of the same functions, so three tickets say which lines must stay as they are.

**Watch out for:**

- Base: 6d7b573a1e242352b922351eeded59db2f11048c, the merge queue's head. It holds PR 1789 (issue 1559), on which 1570 builds. origin/main (e9e1c718b) doesn't, so never start from main or rebase onto it tonight.
- The source-generation session works down issue 1742's list, where 1570 and then 1571 come next after 1560 and 1567. Whoever starts these sessions should tell it that tonight's stacks hold both (1571 is in print-oracle) and that it should go on past them. If it can't be told, drop both tickets. The check of origin's branches in 1570's note is only a second line of defence.
- The branches for 1560 and 1567 (tip d8385afc5) were not on origin when I looked, so don't wait for them. They edit other arms of `lower::expr`, other methods of `Printer`, the module docs of lower.rs and reach.rs that count the bare spellings, print/AGENTS.md and both corpus manifests. Expect conflicts in those docs and manifests when the branches land.
- Foundation 1780 (stack print-checker-refusals) runs tonight from the same commit and can't see this branch. Its stage C3 changes the `Binding::new` call at the end of `binding_body`, C5 the `LetBang::new` call in `comp_binding` and the error mapping in `params`, C2 deletes duplicates.rs, and C6 deletes `Type::has_anon` and `Type::typars`. 1570, 1563 and 1569 therefore put their logic in functions of their own, so that each conflict is a line. 1570 is best landed before C3, but nothing tonight waits for it.
- Issue 1641 (cst area) changes how the normalised AST spells a path segment, and so other arms of `fcs_expr` and `lower::expr`, `lower::ident`, `lower::value_name` and perhaps the `self_id` line of `normalise_binding`. This stack leaves all name handling to it, which is why 1562 is narrowed. 1641, 1059, 1639 and 1640 all regenerate prefix_operator_grid.txt; this stack must not move it.
- Stack print-oracle changes the verdict of one existing row of check_level.rs::PAIRS and adds lines to print_roundtrip_corpus.txt. Whichever lands second regenerates both corpus manifests.

## 1. A let-bound lambda prints bare

Issue: [1570](https://github.com/WoofWare/borzoi/issues/1570). Size M. Value: wrong answer real code.

**Claim.** Where a binding's body is `Expr::Lambda`, at every place the tree holds a `Binding` (module let, let rec/and, local let, computation-expression let), the printer writes it bare: `let x = fun (p) -> (e)`. The lowering declines a binding whose body is a lambda in one or more pairs of parentheses. Every other body, including `function`, `_.X` and an annotated lambda, keeps its parentheses and lowers as today. In lower.rs the check is a new function that `binding_body` calls for the body argument alone; the `Binding::new` call and its `map_err` stay as they are.

**First test.** Pure Rust, in the unit tests of crates/print/src/print.rs: `let_x` of a lambda whose parameter is the or-pattern `1.0 | 2.0` and whose body is 1. Now `let x = (fun ((1.0) | (2.0)) -> (1))`; wanted `let x = fun ((1.0) | (2.0)) -> (1)`. Then, beside `the_lowering_declines_a_lambda_body_the_printer_would_not_write` in check_level.rs, `lower_whole("let x = (fun y -> y)\n")` is Some today and must be None, while `let x = fun y -> y` stays Some. With FCS: a PAIRS row with original `let x = fun (1.0 | 2.0) -> 1`, `Printing::Printer`, verdict `same`. The issue measured parameters [[""]] for the bare text and [["_arg1"]] for the parenthesised one.

**Files.** `crates/print/src/print.rs`, `crates/print/AGENTS.md`, `crates/cst/tests/all/print_roundtrip/lower.rs`, `crates/cst/tests/all/print_roundtrip/check_level.rs`, `crates/cst/tests/all/print_roundtrip/unit_parameter.rs`, `crates/cst/tests/all/print_roundtrip/reach.rs`, `crates/cst/tests/manifests/print_unit_parameter.txt`, `crates/cst/tests/manifests/print_check_level_corpus.txt`, `crates/cst/tests/manifests/print_roundtrip_corpus.txt`

**Suites.** borzoi-print, borzoi-cst

**Note.** Where this differs from the first reader's notes, follow this. Your branch is cut from the queue's head, not from d8385afc5, which isn't on origin.

Before you start, run `git ls-remote origin 'claude/print*'`. If a branch names 1570, the source-generation session has started it: skip the ticket.

Two existing unit tests in print.rs pin the old text and must change: `a_unit_parameter_is_bare_and_a_unit_pattern_inside_one_is_not`, and `a_lambdas_body_that_is_a_function_is_bare`, which formats every row as `let x = (...)`. In unit_parameter.rs, delete the `Site::LetLambda` exemption and its two doc passages.

print_unit_parameter.txt has 30 `let-bound fun` lines. The 24 that read `differ definitions` for the printing against `()` should become `same` there; the other 6 already are. The last column (the printing against `(())`) should then repeat the line's first column, so it moves too on 14 of the 24. The first column compares text with text and must not move on any line, and no line of another site should move.

reach.rs changes only in its module doc, which counts the spellings the printer writes bare. The pair `a let's lambda in parentheses` compares text with text and stays. About 9 corpus files that lower whole hold `let ... = (fun` and will each lose a kept declaration; W_Function01.fs and simplePatterns17.fs should become `same`.

A bare lambda can now end in a bare `function`, so check in FCS and in our parser that `in` and `and` still end it: `let x = fun (a) -> function | (p) -> (e) in (c)`, and a `let rec ... and`.

**What the first reader found on 1570.** Printer::binding still writes every binding's body through Printer::expr, so a let-bound lambda is always in parentheses. FCS's InferLambdaArgs reads parameter names only off a bare SynExpr.Lambda, so the compiled parameter is renamed with no diagnostic. PR 1789 made a lambda's own body bare, not a binding's, and no branch exists for this issue. Root cause: crates/print/src/print.rs::Printer::binding calls `self.expr(b.body())` for every body, so a lambda gets a SynExpr.Paren that FCS's InferLambdaArgs does not look through. crates/cst/tests/all/print_roundtrip/lower.rs::binding_body strips the parentheses, so the round trip cannot see it. Start from branch claude/print-copied-record-1567 (commit d8385afc5, stacked on 1560): it edits the same functions and the same counts in AGENTS.md and reach.rs's module doc. This is the next unchecked item on #1742's path, so check that the source-generation session hasn't started it.

unit_parameter.rs exempts `Site::LetLambda` from the assertion that the printing checks the same as the `()` text. Delete that exemption and its two doc passages, and regenerate print_unit_parameter.txt: its 21 `let-bound fun` lines should read `same` for the printing against `()`.

The existing pair `a let's lambda in parentheses` is text against text, so it stays.

A regex over the corpus files that lower whole today finds about 9 holding `let ... = (fun`. Each will lose a kept declaration in print_roundtrip_corpus.txt, and leave print_check_level_corpus.txt if it had a line there. That movement is expected.

Check that `let x = fun (a) -> (b) in (c)` and `let rec ... and` print and parse in both parsers. The parse round trip covers this if generate.rs draws lambda bodies in local lets.

`let x : T = fun ...` lowers to an annotation on the body until #1568, so its lambda stays in parentheses. That case belongs to #1568.
- crates/print/src/print.rs:262 `self.out.push_str(" = "); self.expr(b.body());` in Printer::binding
- crates/print/src/print.rs:2641 `"let x = (fun () ((()), (x)) () -> (x))\n"` pins today's output
- crates/cst/tests/all/print_roundtrip/check_level.rs:348 pair `a let's lambda in parentheses`, verdict `differ definitions`
- crates/cst/tests/all/print_roundtrip/unit_parameter.rs:599 `which moves its compiled shape by itself (#1570)`
- crates/cst/tests/manifests/print_check_level_corpus.txt: W_Function01.fs and simplePatterns17.fs `differ definitions`
- fsharp src/Compiler/SyntaxTree/SyntaxTreeOps.fs:706 `| SynExpr.Lambda(fromMethod = false; args = spats; body = rest) -> ... | _ -> []`

## 2. A postfix type application keeps its form, so a measure product prints as one

Issue: [1562](https://github.com/WoofWare/borzoi/issues/1562). Size M. Value: missing answer.

**Claim.** Narrowed to one of the issue's four forms. A postfix application of a named type to one argument (`int list`, `newton metre`) lowers to a postfix form of the tree, which prints postfix: `((newton) metre)`. A type applied in angle brackets, and a postfix application to several arguments, lower and print as today. The issue's other three forms (`global`, operator names holding `?`, quoted operator names) are outside this ticket.

**First test.** Pure Rust, in check_level.rs beside the other lowering tests: print `lower_whole` of `open FSharp.Data.UnitSystems.SI.UnitNames\n[<Measure>] type j = newton metre\n`. Today the type prints as `(metre<(newton)>)`; it must print as `((newton) metre)`. Also hold that `type a = int list` and `type a = list<int>` lower to different trees; today they are equal. With FCS: a PAIRS row of the first text with `Printing::Printer`, verdict `same`. Today FCS refuses the printing with FS0707 (from the issue, and `TcLongIdentAppType` in CheckExpressions.fs, which reads only a postfix application to one argument as a product). That is read from source; nothing was run.

**Files.** `crates/print/src/tree.rs`, `crates/print/src/print.rs`, `crates/print/AGENTS.md`, `crates/cst/tests/all/print_roundtrip/lower.rs`, `crates/cst/tests/all/print_roundtrip/generate.rs`, `crates/cst/tests/all/print_roundtrip/typed.rs`, `crates/cst/tests/all/print_roundtrip/names.rs`, `crates/cst/tests/all/print_roundtrip/duplicates.rs`, `crates/cst/tests/all/print_roundtrip/check_level.rs`

**Suites.** borzoi-print, borzoi-cst

**Note.** Narrowed because the other three forms need the normalised AST to tell a keyword or operator from a quoted name. That is issue 1641, in the cst area, which rewrites the same functions (`fcs_syn_long_ident_segments`, `fcs_ident_list_texts`, `strip_backticks` and its callers), and foundation 1780 rewrites `Ident::new`. Once 1641 lands they are a small change to the lowering. Say in the commit that 1562 stays open for them, and don't edit normalised_ast or names.rs in src.

`NormalisedType::App` already holds `is_postfix` on both sides, so only the lowering drops it. Don't edit `Type::has_anon` or `Type::typars`, which 1780 deletes: an arguments type with an `as_slice` (several in angle brackets, or exactly one postfix) leaves both unchanged and makes a postfix application to several arguments unrepresentable. The files duplicates.rs, typed.rs and names.rs only build `Type::App` and need a one-line change each. Have generate.rs's `ty` draw the new form, so that the round trip grades it at every version. Don't make the lowering decline postfix types: `float<kg m>` and `option<int list>` have the same syntax. No line of the two corpus manifests should move, as nothing new is dropped; explain any that does.

**What the first reader found on 1562.** All four mis-lowerings are still in the code: the normalised AST gives bare `global` and quoted ``global`` one text, gives ``+`` and (+) one text, `Ident::new` accepts `?>=`, and `lower::ty` drops `is_postfix`. The one part already done is the 'need not preserve its meaning' sentence, which is gone from lower.rs. Root cause: `from_fcs::fcs_syn_long_ident_segments` and `fcs_ident_list_texts`, with `decode::strip_backticks` on our side, erase the difference between a keyword or operator name and a quoted identifier of the same text, so `lower::ident`/`lower::value_name` cannot tell them apart. `names::Ident::new` accepts text made only of operator characters once a `?` is in it. `lower::ty` ignores `NormalisedType::App::is_postfix`, and `tree::Type` has no postfix form. A marker that keeps names as strings: `strip_backticks` returns `global` in single backticks (FCS's own mangled text) for the bare keyword, and leaves the double backticks on a quoted name whose text is an operator spelling; from_fcs stops stripping the single backticks and adds the double ones to an operator-spelled idText that has no OriginalNotation trivia. `Ident` and `Operator` already refuse a backtick, so the lowering then declines by itself. Both projections must change together or parser differentials will report false differences; from_fcs strips the single backtick in five places (lines 508, 586, 1695, 1793, 1832). `Ident::new` must also refuse `?`-only and `.. ..` spellings, because a tree holding one would no longer read back. Do not simply decline the postfix type form: `float<kg m>` and `option<int list>` are the same syntax, so a sound decline would drop every nested postfix type. Printing `((newton) metre)` should check as a product, since TcMeasure strips parentheses (read from source, not run). This could be two commits: names, then postfix types. Regenerating the two corpus manifests needs FCS. The branches claude/print-typed-name-1560 and claude/print-copied-record-1567 also edit lower.rs, generate.rs, names.rs, print.rs and both manifests, so build on them or expect conflicts. #1571's third row (a type declared `'a node`) is a different construct.
- crates/cst/tests/all/print_roundtrip/lower.rs:1706-1718: `T::App { type_name, type_args, .. }` becomes `Type::App`, ignoring is_postfix
- crates/cst/tests/all/print_roundtrip/lower.rs:1784-1789: `value_name` falls back to `Operator::new(s)` when `Ident::new` refuses, so a quoted `+` becomes the operator
- crates/print/src/names.rs:121: `const OPERATOR_CHARS: &str = "!$%&*+-./<=>@^|~"` has no `?`, so names.rs:166's OperatorLike check lets `?>=` through as an Ident
- crates/cst/tests/all/common/normalised_ast/from_fcs.rs:586: `t.strip_prefix('`')` makes FCS's `global` marker read as the plain text global
- crates/cst/tests/manifests/print_check_level_corpus.txt:591: global/AsPrefix.fsx printing-errors FS0039
- crates/cst/tests/manifests/print_roundtrip_corpus.txt:512: src/FSharp.Core/SI.fs kept=34 dropped=22

## 3. An index on a receiver in parentheses is declined, not read as an application

Issue: [1776](https://github.com/WoofWare/borzoi/issues/1776). Size M. Value: test gap.

**Claim.** The print tests' lowering declines every non-infix, non-atomic application whose argument is a list (`[...]`, not an array) that starts exactly where its receiver ends, unless the receiver is itself an infix operator's application. The same text with a space before the `[` still lowers as an application to a list. The normalised tree of every other application is unchanged, so no line of prefix_operator_grid.txt, parser_corpus_diff.txt or recovery_sweep.txt moves.

**First test.** Pure Rust, in `print_roundtrip::check_level`, beside `the_lowering_declines_a_head_the_printer_would_not_write`: `let r (a: int list) = (a : int list)[0]` must not lower, and `let r (a: int list) = (a : int list) [0]` must. Today the first lowers, to a tree printed as an application to a list. Then add a PAIRS row of those two texts with verdict `printing-errors FS0003`: the issue records FCS at 11.0 checking the original clean and refusing the application.

**Files.** `crates/cst/tests/all/common/normalised_ast/model.rs`, `crates/cst/tests/all/common/normalised_ast/from_fcs.rs`, `crates/cst/tests/all/common/normalised_ast/from_cst.rs`, `crates/cst/tests/all/print_roundtrip/lower.rs`, `crates/cst/tests/all/print_roundtrip/check_level.rs`, `crates/cst/tests/manifests/print_roundtrip_corpus.txt`, `crates/cst/tests/manifests/print_check_level_corpus.txt`

**Suites.** borzoi-cst

**Note.** This replaces the first reader's advice to add a field to `NormalisedExpr::App`. prefix_operator_grid.txt pins the Debug text of 1,000 trees holding an `App`, so a field would move all of those lines, and four cst tickets regenerate that file.

Instead add a variant to `NormalisedExpr` that wraps the whole `App`. In `normalise_app` and in the `App` arm of `fcs_expr`, wrap only an application that meets the claim, and return `App` as today otherwise. FCS's rule is `isAdjacentListExpr` in CheckExpressions.fs: `synLeftExpr.Range.IsAdjacentTo synArg.Range`. On FCS's side the receiver's range is its last range-shaped field, except `Ident`, whose range is `idRange`. On ours use the last non-trivia token of `func` and the first of `arg`. The infix receiver is left out so that `x +[1]` keeps lowering as an operator. A prefix operator's application returns earlier on both sides and is untouched.

In lower.rs only `expr_kind` changes: `expr` already declines a variant it doesn't know, but `expr_kind` would call it `expr: other`, and the compiler won't tell you, so give it a name. Leave `bracket_indexer` meaning the atomic form, and bring its doc in model.rs up to date, as that says the tree keeps no such adjacency.

Both sides' trees are compared across the whole parser differential. Run `bash tools/ci/corpus-sweeps.sh parser-corpus-diff`, `... recovery` (ignored by the cst suite, about 3 minutes) and `... print-roundtrip`. Recovered input is where the two sides' ranges are likeliest to disagree. If a line of either of the first two moves, wrap only where the receiver and the list are complete on both sides; if a side can't tell, park the ticket. A curried call such as `f (x)[0]` is declined too, which is fine.

**What the first reader found on 1776.** The lowering declines an indexer only when the normalised `App` has `bracket_indexer: true`, which is set only for an atomic application. `(a : int list)[0]` is a non-atomic application whose list merely starts where the receiver ends, so it goes through `juxtaposition` and `application` and is lowered as an application to a list. F#'s checker reads it as an index by comparing ranges, which the normalised AST does not keep. Root cause: `print_roundtrip::lower::expr` (its `N::App` arm, through `juxtaposition`) cannot see adjacency, because `NormalisedExpr::App` drops it: `from_fcs` and `from_cst` derive `bracket_indexer` from the atomic form alone. Add a separate field to `NormalisedExpr::App` (say, a list argument adjacent to its receiver) and set it on both sides, because `check_printed_at` and the parser differentials require our normalised parse to equal FCS's. Leave `bracket_indexer` meaning the atomic form. On the FCS side the receiver's range is its last range-shaped field, except `Ident`, whose range is `idRange`. On our side use the last non-trivia token of `func` and the first of `arg`. Exclude a receiver that is itself the infix `App`, so `x +[1]` keeps lowering as an operator. Recovered input is where the two sides' ranges are most likely to disagree, so run the parser corpus differential, or set the field only where both nodes are complete. A curried call such as `f (x)[0]` is declined too, which is fine: F# warns there. The manifests need the corpus and .NET to regenerate. I grepped the check-level manifest's files for a closing bracket followed by `[` on one line and found none outside a comment, so that manifest may not move; dropped counts in print_roundtrip_corpus.txt will. lower.rs is also being edited by the branches for 1560 and 1567.
- crates/cst/tests/all/print_roundtrip/lower.rs:739-767 `N::App { is_infix: false, bracket_indexer: false, ... }` falls to `_ => juxtaposition(func, arg)?`
- crates/cst/tests/all/print_roundtrip/lower.rs:1509 `N::App { .. } => "expr: indexer application"`, reached only with the flag set
- crates/cst/tests/all/common/normalised_ast/from_fcs.rs:2488 `let bracket_indexer = is_atomic && matches!(...)`
- crates/cst/tests/all/common/normalised_ast/from_cst.rs:3606 `bracket_indexer: a.is_bracket_indexer()`, which reads the marker token only
- crates/cst/tests/all/common/normalised_ast/model.rs:1192-1196 `The checker's other arm, a NonAtomic application whose list argument is merely range-adjacent, as in (f x)[1], is a checking rule`
- $BORZOI_CORPUS/src/Compiler/Checking/Expressions/CheckExpressions.fs:9013-9027 `isAdjacentListExpr`: `synLeftExpr.Range.IsAdjacentTo synArg.Range`

## 4. A `let!` or `and!` binder's type is kept, and a typed `use!` is declined

Issue: [1563](https://github.com/WoofWare/borzoi/issues/1563). Size M. Value: test gap.

**Claim.** First of two commits for this issue. `let! p : T = e` and `and! p : T = e` lower to the tree of `let! (p : T) = e` and `and! (p : T) = e`, which is how FCS checks them. `use! x : T = e` is declined. A bang binder with no type lowers as today. In lower.rs the typed pattern is built by a new function that `comp_binding` calls for the pattern argument alone; the rest of the `LetBang::new` call and its `map_err` stay as they are.

**First test.** Pure Rust, beside the lowering tests in check_level.rs: `lower_whole` of `let a = async { let! res: int = async { return 1 } in return res }` equals, today, the tree of the same text without `: int`; it must equal the tree of the text with `let! (res: int) = ...`. With FCS: a PAIRS row of that text with `Printing::Printer`, verdict `same`; today it would be `differ uses`. That FCS reads the two typed spellings alike is read from `mkTypedHeadPat` in CheckComputationExpressions.fs, not run.

**Files.** `crates/cst/tests/all/common/normalised_ast/model.rs`, `crates/cst/tests/all/common/normalised_ast/from_cst.rs`, `crates/cst/tests/all/common/normalised_ast/from_fcs.rs`, `crates/cst/tests/all/print_roundtrip/lower.rs`, `crates/cst/tests/all/print_roundtrip/check_level.rs`, `crates/cst/tests/manifests/print_roundtrip_corpus.txt`, `crates/cst/tests/manifests/print_check_level_corpus.txt`

**Suites.** borzoi-cst

**Note.** The first reader made this wait for 1568, which is left out tonight. It needs only a type field on `NormalisedBinding`: fill it on both sides for `let!`, `use!` and `and!`, and leave it empty for every other keyword, whose type FCS also wraps round the body. In from_fcs.rs it is field 8 of SynBinding, an option of SynBindingReturnInfo. `normalise_extern` and `normalise_member` also build a `NormalisedBinding`. 1568 can fill the field for the other keywords later. No manifest holds a binding's Debug text, so the field itself moves no line.

Both sides' trees are compared across the whole parser differential, so run `bash tools/ci/corpus-sweeps.sh parser-corpus-diff`, `... recovery` (ignored by the cst suite, about 3 minutes) and `... print-roundtrip`. parser_corpus_diff.txt and recovery_sweep.txt must not move. If a recovered binding's line does, fill the field only where the type is complete on both sides.

The check-level lines of `Typed LetBang 01.fs` and `Typed LetBang 20.fs` should become `same`. The pair `a let! binder's annotation dropped` compares text with text and stays.

**What the first reader found on 1563.** Both drops are still there. Each projector elides a bang binder's type on purpose, so the lowering never sees it. `#nowarn` is a trivia token that is in no declaration, so `lower_parse` counts nothing for it. The manifests still pin the affected files as kept whole with a different check. Root cause: crates/cst/tests/all/common/normalised_ast/from_cst.rs::normalise_binding and from_fcs.rs::fcs_binding discard SynBinding.returnInfo, which for a bang binder is the only record of its type. crates/cst/tests/all/print_roundtrip/corpus.rs::lower_parse lowers the normalised root, which holds no warn directive, without looking at the parse's WARN_DIRECTIVE tokens. The two halves are separate commits or pull requests. The `#nowarn` half depends on nothing, needs only corpus.rs and the manifests, and is S. The `let!` half needs the return type on NormalisedBinding that #1568 adds; if #1568 isn't done, add that field here.

The tree has no place for a directive, so the `#nowarn` half declines instead of modelling one. A regex finds 41 of the corpus files that lower whole today holding `#nowarn` or `#warnon`. They leave print_check_level_corpus.txt or, if they had no line there, move only in print_roundtrip_corpus.txt. That is a real loss of check-level coverage, and the issue accepts it.

The kept declarations of such a file still round-trip; only the count changes.

WarnOn/NoWarn directives in an inactive `#if` branch are not WARN_DIRECTIVE tokens, I believe, but confirm that.

Typed `use` and `use!` as tree forms stay with #1023 item 4.
- crates/cst/tests/all/common/normalised_ast/from_cst.rs:1866 `A *bang* binder ... leaving the return type elided on both sides`
- crates/cst/tests/all/print_roundtrip/lower.rs:1245 `K::LetBang => {` tests modifiers only, never an annotation
- crates/cst/src/syntax/kinds.rs:815 WARN_DIRECTIVE is `A trivia kind`
- crates/cst/tests/all/print_roundtrip/corpus.rs:77 lower_parse checks parse errors, then lowers the root, and never looks at WARN_DIRECTIVE
- crates/cst/tests/manifests/print_check_level_corpus.txt: `Typed LetBang 01.fs` `differ uses`; multiple_nowarn01.fs `differ warnings(+FS0044)`
- crates/cst/tests/manifests/print_roundtrip_corpus.txt:6268 `Typed LetBang 01.fs kept=1 dropped=0`

## 5. A file holding `#nowarn` or `#warnon` no longer counts as kept whole

Issue: [1563](https://github.com/WoofWare/borzoi/issues/1563). Size S. Value: test gap.

**Claim.** Second of two commits for this issue. A file holding a `#nowarn` or `#warnon` directive that the parser read counts one dropped declaration per directive, so it is not kept whole and has no check-level line. Its other declarations still lower and round-trip. A directive in a branch of an `#if` that is not taken counts nothing.

**First test.** Pure Rust, beside the lowering tests in check_level.rs: `lower_whole("#nowarn \"44\"\nlet y = 1\n", SourceKind::File)` is Some today and must be None. FCS is not needed to decide it: the pinned pair `a #nowarn dropped` already shows that the printing reports a warning the file silenced.

**Files.** `crates/cst/tests/all/print_roundtrip/corpus.rs`, `crates/cst/tests/all/print_roundtrip/check_level.rs`, `crates/cst/tests/manifests/print_roundtrip_corpus.txt`, `crates/cst/tests/manifests/print_check_level_corpus.txt`

**Suites.** borzoi-cst

**Note.** Count the `WARN_DIRECTIVE` tokens in `corpus::lower_parse` and push one named `Decline` for each onto the tally. The lexer's own test in crates/cst/src/directives/driver.rs shows that a directive in an inactive branch gives no such token. The first reader's search found 41 corpus files that lower whole today and hold a directive. All leave print_check_level_corpus.txt or move only in print_roundtrip_corpus.txt; the issue accepts that loss of coverage, so give the count in the commit. This and the commit before it close the issue. If that one was skipped, do this one all the same and say that the issue stays open.

**What the first reader found on 1563.** Both drops are still there. Each projector elides a bang binder's type on purpose, so the lowering never sees it. `#nowarn` is a trivia token that is in no declaration, so `lower_parse` counts nothing for it. The manifests still pin the affected files as kept whole with a different check. Root cause: crates/cst/tests/all/common/normalised_ast/from_cst.rs::normalise_binding and from_fcs.rs::fcs_binding discard SynBinding.returnInfo, which for a bang binder is the only record of its type. crates/cst/tests/all/print_roundtrip/corpus.rs::lower_parse lowers the normalised root, which holds no warn directive, without looking at the parse's WARN_DIRECTIVE tokens. The two halves are separate commits or pull requests. The `#nowarn` half depends on nothing, needs only corpus.rs and the manifests, and is S. The `let!` half needs the return type on NormalisedBinding that #1568 adds; if #1568 isn't done, add that field here.

The tree has no place for a directive, so the `#nowarn` half declines instead of modelling one. A regex finds 41 of the corpus files that lower whole today holding `#nowarn` or `#warnon`. They leave print_check_level_corpus.txt or, if they had no line there, move only in print_roundtrip_corpus.txt. That is a real loss of check-level coverage, and the issue accepts it.

The kept declarations of such a file still round-trip; only the count changes.

WarnOn/NoWarn directives in an inactive `#if` branch are not WARN_DIRECTIVE tokens, I believe, but confirm that.

Typed `use` and `use!` as tree forms stay with #1023 item 4.
- crates/cst/tests/all/common/normalised_ast/from_cst.rs:1866 `A *bang* binder ... leaving the return type elided on both sides`
- crates/cst/tests/all/print_roundtrip/lower.rs:1245 `K::LetBang => {` tests modifiers only, never an annotation
- crates/cst/src/syntax/kinds.rs:815 WARN_DIRECTIVE is `A trivia kind`
- crates/cst/tests/all/print_roundtrip/corpus.rs:77 lower_parse checks parse errors, then lowers the root, and never looks at WARN_DIRECTIVE
- crates/cst/tests/manifests/print_check_level_corpus.txt: `Typed LetBang 01.fs` `differ uses`; multiple_nowarn01.fs `differ warnings(+FS0044)`
- crates/cst/tests/manifests/print_roundtrip_corpus.txt:6268 `Typed LetBang 01.fs kept=1 dropped=0`

## 6. A tuple parameter in a second pair of parentheses is declined

Issue: [1569](https://github.com/WoofWare/borzoi/issues/1569). Size S. Value: test gap.

**Claim.** The lowering declines a parameter of a function or a lambda that is a reference tuple in two or more pairs of parentheses of its own (`let j ((x, y)) = ...`, `fun ((x, y)) -> ...`). A tuple in one pair still lowers to several parameters. A tuple nested in another pattern, such as `(x, (y, z))` or `((x, y) : int * int)`, still lowers as today.

**First test.** Pure Rust, in lower.rs's own tests beside `a_unit_parameter_in_parentheses_of_its_own_declines`: `let j ((x, y, z)) = ()` lowers today, to the tree of `let j (x, y, z) = ()`, and must be declined. So must `let j (((x, y))) = ()` and `let g = fun ((x, y)) -> x`. `let j (x, y, z) = ()`, `let h (x, (y, z)) = ()` and `let i ((x, y), z) = ()` must still lower. The issue measured FCS's parameters as [["", "", ""]] for the text and [["x", "y", "z"]] for the printing.

**Files.** `crates/cst/tests/all/print_roundtrip/lower.rs`, `crates/cst/tests/manifests/print_roundtrip_corpus.txt`, `crates/cst/tests/manifests/print_check_level_corpus.txt`

**Suites.** borzoi-cst

**Note.** The first reader missed that `a_unit_parameter_in_parentheses_of_its_own_declines` pins `let g = fun ((x: int, y: int)) -> x + y` as one that lowers. That row contradicts the claim and FCS: move it to the declined rows and say why in the commit. A decline is chosen over a tree form because no Myriad plugin asks for the shape. FunctionArity01.fs then goes from kept=11 dropped=0 to kept=10 dropped=1 and leaves print_check_level_corpus.txt, so it won't read `same` as the issue's `Done when` says; say so. Make the check in `param`, where the unit one is, and leave `params` alone: foundation 1780 edits it. Give the decline a name of its own beside `UNIT_PARAMETER_IN_PARENTHESES`, and extend the module doc's exception for a unit parameter to cover the tuple.

**What the first reader found on 1569.** The lowering's `param` declines a doubled pair of parentheses only round a unit. `((x, y, z))` therefore loses both pairs and becomes the tuple that the tree reads as three parameters, and its printing is another program. The check-level manifest still pins the file. Root cause: crates/cst/tests/all/print_roundtrip/lower.rs::param counts the parentheses round a parameter but refuses the doubled pair only for a unit. For a tuple, FCS's SimplePatsOfPat also reads the second pair, as one generated parameter. I chose the decline over a new tree form: no Myriad plugin census reason asks for this shape, and the issue accepts either.

With a decline, FunctionArity01.fs no longer lowers whole (kept=11 dropped=0 becomes kept=10 dropped=1). Its line then leaves print_check_level_corpus.txt; it won't read `same` as the issue's `Done when` says. Say so in the pull request.

Reword UNIT_PARAMETER_IN_PARENTHESES's neighbour or add a second named Decline, and update the module doc's fourth exception to cover the tuple.

A regex over the corpus finds two whole-lowering files with the shape; the other is ErrorMessages/NameIsBoundMultipleTimesTests.fs, probably inside a string.
- crates/cst/tests/all/print_roundtrip/lower.rs:115 `if pairs > 1 && matches!(inner, NormalisedPat::Const(NormalisedConst::Unit))`, with no tuple case
- crates/cst/tests/all/print_roundtrip/check_level.rs:342 pair `a tuple parameter in a second pair of parentheses`
- crates/cst/tests/manifests/print_check_level_corpus.txt: FunctionArity01.fs `differ uses definitions binders exprs`
- fsharp src/Compiler/SyntaxTree/SyntaxTreeOps.fs:405 `| SynPat.Paren(SynPat.Tuple(false, ps, commas, _), m) ->` splits one pair only
- fsharp tests/FSharp.Compiler.ComponentTests/EmittedIL/Structure/FunctionArity01.fs: `let j ((x, y, z)) = ()`
