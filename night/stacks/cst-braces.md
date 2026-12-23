# What a brace body is: record, copy-and-update, object expression

Stack `cst-braces`. Branch: `claude/night/cst-braces`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** 1775, 1054 and 1055 all rewrite classify_brace_body and parse_app_head_brace in expr_atom.rs and share one FCS grid. 1054 needs the routing 1775 adds, and 1055 needs the record path and grid lists 1054 adds. 11 is the object-expression branch of the same brace dispatch.

**Watch out for:**

- cst-operands edits consume_paren_op_value and paren_op_value_len_at in the same file: 1055 must only call them. It also edits expr.rs::expr_start_at, where 11 corrects one comment: keep both.
- cst-recovery-units (foundation 2), stage S1, edits close_binder_binding and parse_let_or_use_expr in expr_atom.rs. No ticket here touches them. Its later stage B1, a mechanical pass over direct token reads in this file, waits for a decision by the maintainer and isn't being written tonight.
- cst-offside-patterns edits other functions of pat.rs, and its ticket 7 edits another entry of docs/parser-plan.md, as 6 in cst-operands does.
- Issue 1057 (quotation operator names) is left out tonight. It needs both 1055 here and 1639 and 1640 in cst-operands.
- Print issue 1562 changes how normalised segments are spelt in from_cst.rs. 1055 should use long_ident_segment_texts, so the two meet only inside that helper.

## 1. A braced record can be the source of a copy-and-update

Issue: [1775](https://github.com/WoofWare/borzoi/issues/1775). Size S. Value: wrong answer real code.

**Claim.** A brace expression whose first expression starts with a nested `{ ... }` and is directly followed by this brace's own `with` parses as a copy-and-update of that expression, at every language version. A nested-brace head with no such `with` keeps the tree it has today.

**First test.** Pure Rust, in crates/cst/src/parser/tests/control_flow.rs beside record_copy_update_via_accessors: parse "{ { r with A = 1 } with A = 2 }\n". Today the error is "expected `}` to close computation expression, found `with`". Expected: no errors, and an outer Record whose copy_source is a Record with one field. Then the FCS differential: add the context `let x = { @ with R = 1 }` to CONTEXTS in parser_diff_brace_body_grid.rs, and assert_asts_match for the issue's two declarations in parser_diff_compexpr.rs. The issue records FCS as clean on both at 5.0, 7.0 and 11.0.

**Files.** `crates/cst/src/parser/expr_atom.rs`, `crates/cst/src/parser/tests/control_flow.rs`, `crates/cst/tests/all/parser_diff_compexpr.rs`, `crates/cst/tests/all/parser_diff_brace_body_grid.rs`

**Suites.** borzoi-cst, borzoi-sema, borzoi

**Note.** The product change is probably deleting the `!matches!(t, Token::LBrace)` guard in classify_brace_body and updating two comments: its "Known limitation" paragraph, already out of date for `{ (f x) with ... }`, and guard (3). Check that `{ { a } }`, `{ { a }; b }` and `seq { { a } + b }` keep their trees, and that deep nesting `{{{{...` still stops at the depth limit without going quadratic. The copy source of an anonymous record, `{| { r with A = 1 } with B = 2 |}`, goes through a separate check that takes only identifiers (peek_anon_recd_is_copy_update): it isn't in this issue, so mention it in the last message.

**What the first reader found on 1775.** `classify_brace_body` sends every appExpr head to the path that looks for a `with` after the source, except a head that is itself `{`, which it excludes by hand and calls a computation expression. So `{ { r with A = 1 } with A = 2 }` still fails at the outer `with`, where FCS's `recdExprCore: appExpr OWITH ...` accepts it. Root cause: crates/cst/src/parser/expr_atom.rs::classify_brace_body returns `BraceBody::Computation` for a head that is `Token::LBrace`, instead of `BraceBody::AppExprHead`, so `parse_app_head_brace` never gets to check `copy_with_follows`. The product change is probably deleting the guard and updating two comments: the "Known limitation" paragraph on `classify_brace_body`, which is already out of date for `{ (f x) with ... }`, and guard (3). Check that `{ { a } }`, `{ { a }; b }` and `seq { { a } + b }` keep their trees, and that deep nesting `{{{{...` still stops at the depth limit without going quadratic. #1054 needs the same routing for `seq { { a } = b }`, so do both on one branch, this one first. The copy source of an anonymous record, `{| { r with A = 1 } with B = 2 |}`, goes through a separate check that takes only identifiers (`peek_anon_recd_is_copy_update`); it is not in this issue and could be filed. A search of the F# compiler's sources found no use of the shape, so corpus manifests may not move. The #1567 session found this but does not own it.
- crates/cst/src/parser/expr_atom.rs:2255: `&& !matches!(t, Token::LBrace)` in `classify_brace_body`
- crates/cst/src/parser/expr_atom.rs:2242: "the nested-brace `{` head is excluded to avoid recursing the brace disambiguation"
- crates/cst/src/parser/expr_atom.rs:1417: `self.with_depth(Self::parse_brace_expr_inner)` already bounds that recursion
- $BORZOI_CORPUS/src/Compiler/pars.fsy:5960: `| appExpr OWITH recdBinding recdExprBindings opt_seps_block OEND`

## 2. A brace body's first expression followed by = is a record binding

Issue: [1054](https://github.com/WoofWare/borzoi/issues/1054). Size L. Value: wrong answer contrived.

**Claim.** When a brace body's first appExpr is directly followed, inside that same brace, by `=`, the body is parsed as a record. If that appExpr is not a long identifier and nothing else in the brace reported an error, the parser reports `Field bindings must have the form 'id = expr;'` at the `=`. It covers every appExpr form that can head a brace body, a nested `{`, a `_.M` and a `?x` included. An `=` that does not directly follow the first appExpr (`a + c = b`, `a; f x = b`) is unchanged. Long-identifier heads our record parser cannot name (`(+)`, `base.X`) stay as known divergences for 1055.

**First test.** Pure Rust, in crates/cst/src/parser/tests/control_flow.rs beside record_single_field_shape: parse `let x = seq { f x = b }\n` and assert exactly one error, `Field bindings must have the form 'id = expr;'`, spanning the `=`. Today parse.errors is empty and the tree is a COMPUTATION_EXPR holding an equality. FCS reports FS0609 at the `=` (from the issue and the recdExprCore action in pars.fsy; not run). Add `let x = seq { { a } = b }\n` for the nested-brace route, and `seq { a + c = b }` and `seq { a; f x = b }` as controls that must stay clean. The guard is the FCS grid: remove KNOWN_CONTEXT from parser_diff_brace_body_grid and the sweep must pass with an empty known list.

**Files.** `crates/cst/src/parser/expr_atom.rs`, `crates/cst/src/parser/tree_builder.rs`, `crates/cst/src/parser/tests/control_flow.rs`, `crates/cst/tests/all/parser_diff_brace_body_grid.rs`

**Suites.** borzoi-cst, borzoi-sema, borzoi

**Note.** An earlier version exists only on the local branch claude/brace-body-fs0609-record-path at e4dc8a528, which isn't on origin. If the session's clone has it, take `git diff 8409f9747 e4dc8a528` (432 added lines) and re-apply it by hand; its first two commits already landed as PR 1069. If not, write it afresh.

That branch records three wrong turns:
- Report FS0609 only after the whole brace body has parsed with no other error. `seq { f x = let y }` and `seq { f x = b; B = let y }` give only the incomplete-let error.
- Commit to the record path at the `=`; don't parse the body as a computation expression and decide afterwards.
- Don't report when the head itself reported an error, as in `(+). = 2`.

It adds a TreeBuilder helper, sole_node_since, to tell whether the appExpr was one IDENT_EXPR or LONG_IDENT_EXPR node. tree_builder.rs has changed since, so write that against the current builder.

Add the grid test diff_brace_body_first_app_expr_before_equals, which crosses first expressions with brace contexts. It excludes the heads `if a then c`, `fun x -> x` and `lazy a` (1058) and lists the seven field names 1055 covers as UNMODELLED_FIELD_NAMES. boundaries.tsv already has a row for this file.

**What the first reader found on 1054.** parse_app_head_brace checks only for an own `with` after the first appExpr and otherwise builds a computation expression, and classify_brace_body sends a nested `{` head straight to Computation. So `seq { f x = b }` still parses with no error, where FCS commits to a record and reports FS0609. The grid on main still lists the whole `seq { @ = b }` context as known divergences. Root cause: crates/cst/src/parser/expr_atom.rs::Parser::parse_app_head_brace never looks for an own `=` after parse_app_expr. crates/cst/src/parser/expr_atom.rs::Parser::classify_brace_body also returns BraceBody::Computation for a nested `{` head, and for `_.M` and `?x` heads, so those never reach parse_app_head_brace. Lift from the unpushed local branch claude/brace-body-fs0609-record-path at e4dc8a528. It has no pull request and I found no recorded review round. Take only `git diff 8409f9747 e4dc8a528`: about 430 added lines in expr_atom.rs, tree_builder.rs and the grid. The branch's first two commits already landed as #1069. A merge conflicts in expr_atom.rs, tree_builder.rs, the grid and possibly debris_grid.txt, so re-apply by hand.

The branch's commit messages record three wrong turns to avoid:
- Report FS0609 only after the whole brace body has parsed with no other error. `seq { f x = let y }` and `seq { f x = b; B = let y }` give only the incomplete-let error.
- Commit to the record path at the `=`; do not parse the body as a computation expression and decide afterwards.
- Do not report when the head itself reported an error, as in `(+). = 2`.

The branch adds TreeBuilder::sole_node_since to tell whether the appExpr was one IDENT_EXPR or LONG_IDENT_EXPR node. tree_builder.rs has changed by about 120 lines since, so that helper needs rewriting against the current builder.

Routing a nested `{` through parse_app_head_brace should also fix 1775 (`{ { rv with A = 1 } with A = 2 }`), because copy_with_follows is then checked. Put 1775 on the same branch and add its two cases.

The branch's grid excludes the heads `if a then c`, `fun x -> x` and `lazy a` for 1058, and lists seven unmodelled field names for 1055. Keep both lists. crates/oracle-harness/src/hostile/boundaries.tsv:82 already has a row for this grid.

Realism is marked contrived because code that compiles cannot contain this. It is still a missing diagnostic on a plausible typo.
- crates/cst/src/parser/expr_atom.rs:2637 if self.copy_with_follows() { … } else { // No `with` directly after the `appExpr`: a computation expression
- crates/cst/src/parser/expr_atom.rs:2249 && !matches!(t, Token::LBrace)
- crates/cst/tests/all/parser_diff_brace_body_grid.rs:259 const KNOWN_CONTEXT: &str = "let x = seq { @ = b }\n"
- crates/cst/tests/all/parser_diff_brace_body_grid.rs:264 let known: Vec<String> = cross(&[KNOWN_CONTEXT], BRACE_SHAPES).collect()
- $BORZOI_CORPUS/src/Compiler/pars.fsy: recdExprCore: appExpr EQUALS declExprBlock … | _ -> raiseParseErrorAt (rhs parseState 2) (FSComp.SR.parsFieldBinding())

## 3. A record field can be named by an operator or a base path

Issue: [1055](https://github.com/WoofWare/borzoi/issues/1055). Size M. Value: wrong answer contrived.

**Claim.** A brace body whose first item is a long identifier containing an operator name, an active-pattern name or a `base` root, directly followed by its own `=`, parses as a RECORD_EXPR whose first RECORD_FIELD carries that name, equal to FCS's SynLongIdent. The heads covered are `(op)`, `( * )`, `(|A|_|)`, `M.(op)`, `a.(op)` and `base.X`. Only the first binding is covered: FCS's later bindings, and those after a copy-and-update's `with`, take a plain path, so these names stay rejected there.

**First test.** Pure Rust, in crates/cst/src/parser/tests/control_flow.rs beside record_single_field_shape: parse `let x = { (+) = b }\n` and assert no errors, one RECORD_EXPR, and a first RecordField whose field_name().idents() is [`+`]. Today there are no errors but the brace is a COMPUTATION_EXPR holding an equality. FCS answers Record [op_Addition = b] (from the issue and recdExprCore in pars.fsy; not run). Add `{ base.X = b }`, `{ M.(+) = b }` and `{ (|A|_|) = b }`, and check that `{ a = 1; (+) = b }` is still an error. The guard is 1054's grid: its UNMODELLED_FIELD_NAMES list must become empty.

**Files.** `crates/cst/src/parser/expr_atom.rs`, `crates/cst/src/parser/tests/control_flow.rs`, `crates/cst/tests/all/common/normalised_ast/from_cst.rs`, `crates/cst/tests/all/parser_diff_brace_body_grid.rs`

**Suites.** borzoi-cst, borzoi-sema, borzoi

**Note.** Skip this if 1054 was skipped: it needs that ticket's record path and grid.

Call the existing segment parsers in expr_atom.rs without changing them, because another stack is editing consume_paren_op_value and paren_op_value_len_at: consume_paren_op_value, parse_base_expr, parse_active_pat_name and consume_long_ident_qualification_segments. Emit the name as a bare LONG_IDENT, not a LONG_IDENT_EXPR, so that RecordField::field_name finds it.

The spaced `( * )` is a wildcard in expression position but an operator name after a dot. Take the bare `{ ( * ) = b }` case from the grid's FCS answer, not from at_paren_op_value.

The normaliser's record-field name reads only idents(), so an active-pattern segment would vanish: use long_ident_segment_texts, as normalise_dot_get does. Any other reader of a field name must consult LongIdent::active_pat_names for the same reason. No facade lock change is expected; confirm with the facade tests.

**What the first reader found on 1055.** classify_brace_body recognises a record only when the head is an identifier, quoted identifier or `global`, followed by plain dotted identifiers. So `{ (+) = b }`, `{ M.(+) = b }` and `{ base.X = b }` go to parse_app_head_brace and come out as computation expressions, where FCS builds a record. That is a wrong tree with no error, on input FCS's parser accepts. Root cause: crates/cst/src/parser/expr_atom.rs::Parser::classify_brace_body treats only plain identifier paths as a record head. crates/cst/src/parser/expr_atom.rs::Parser::parse_record_field then reads the name with parse_long_ident_path, which has no operator, active-pattern or `base` segment. Do 1054 first, on the same branch. It rewrites parse_app_head_brace and brings the grid test (diff_brace_body_first_app_expr_before_equals) and the UNMODELLED_FIELD_NAMES list that this issue's done-when refers to. Neither is on main today.

Segment parsers to reuse already exist in expr_atom.rs: consume_paren_op_value, parse_base_expr, parse_active_pat_name_expr and consume_long_ident_qualification_segments. Emit the name as a bare LONG_IDENT, not a LONG_IDENT_EXPR, so that RecordField::field_name (syntax/union.rs:3934) finds it.

The spaced `( * )` is a wildcard in expression position but an operator name after a dot. Take the bare `{ ( * ) = b }` case from the grid's FCS answer, not from at_paren_op_value.

The normaliser's record-field name (from_cst.rs, about line 3857) reads only idents(), so an active-pattern segment would vanish. Use long_ident_segment_texts, as normalise_dot_get does. Any other reader of a field name must consult LongIdent::active_pat_names for the same reason.

LongIdent already holds operator and active-pattern segments in expressions, so I expect no facade lock change. Confirm with the facade tests.
- crates/cst/src/parser/expr_atom.rs:2214 classify_brace_body head match: Token::Ident(_) | Token::QuotedIdent(_) | Token::Global
- crates/cst/src/parser/expr_atom.rs:2678 parse_record_field: self.parse_long_ident_path("record field")
- crates/cst/src/parser/decls_binding.rs:25 parse_long_ident_path: `IDENT (DOT IDENT)*`
- $BORZOI_CORPUS/src/Compiler/pars.fsy:5887 | LongOrSingleIdent(false, (SynLongIdent _ as f), None, m) -> let f = mkRecdField f
- $BORZOI_CORPUS/src/Compiler/pars.fsy:6006 recdBinding: pathOrUnderscore EQUALS declExprBlock (later bindings take a plain path only)

## 4. An object expression's extra interface needs the with block closed

Issue: [11](https://github.com/WoofWare/borzoi/issues/11). Size S. Value: wrong answer contrived.

**Claim.** In an object expression, an extra `interface I ...` that follows a `with` block (of members or of value bindings, on the base call or on an earlier interface) whose layout blocks are still open is a parse error, as in FCS. The accepted forms stay clean: an interface straight after the base call, one that starts on its own offside line, one after an explicit `end`, and one after an interface with no `with` block if FCS accepts that. No other parse changes.

**First test.** Pure Rust, in crates/cst/tests/all/parser_diff_obj_expr.rs: turn obj_expr_interface_only_two_single_line_is_lenient into a rejection test. Source: "let x = { new System.Object() interface IA with member _.A () = () interface IB with member _.B () = () }\n". The test's comment says we report no error today; its body asserts only losslessness, so assert the errors first and see it fail. FCS reports FS0010 on the second `interface`, according to that comment. Do the same for obj_expr_value_binding_single_line_interface_is_lenient. Then add a small FCS verdict grid: base call with or without a member or value `with` block, one or two interfaces, with or without `end`, each interface on the same line or its own.

**Files.** `crates/cst/src/parser/expr_atom.rs`, `crates/cst/src/parser/expr.rs`, `crates/cst/src/parser/pat.rs`, `crates/cst/tests/all/parser_diff_obj_expr.rs`, `crates/oracle-harness/src/hostile/boundaries.tsv`, `docs/parser-plan.md`

**Suites.** borzoi-cst, borzoi-sema, borzoi

**Note.** Run the two inputs and print their errors before writing the check, since neither test asserts that there are none. The condition to report on: the preceding item had a `with` block, and no BlockEnd, DeclEnd or explicit `end` came between its last token and the InterfaceMember. peek_obj_expr_interface_follows skips zero or more close virtuals, so it can't tell the two apart today.

Report with push_in_place_recovery_error, and include a following `let y = 1` in the grid to check that it survives. A new grid needs a boundaries.tsv row that isn't `pending`.

The "Known leniencies" section of docs/parser-plan.md: keep the section and remove only what is no longer true, running each input first.
- Repeated separators (`(1; ; 2)`, `[1; ; 2]`, `let x = a; ; b`) should be errors now (expr.rs, SepRun). Keep the second half of that entry. `val x : int = 1; val y : int` in a signature is still accepted where FCS reports FS0010, and sig_val_literal_then_semi_sibling_is_lenient_lossless pins it.
- A bare head `*` reports the offside error now (bare_head_wildcard_flags_offside_at_eof). The comment about it in expr.rs::expr_start_at is out of date: correct it, and touch nothing else in that function.
- The single-line interfaces go with this commit.
- `use rec` is a checker error that sema reports. FCS accepts `use mutable`: its own tests/fsharp/typecheck/sigs/neg96.fs has one, marked `no warning expected here!`. So that entry was wrong.
- Add no entry for `_.M` below F# 4.7. We report FCS's error there (docs/fcs-divergences.md, held by reshape_gates_match_fcs_at_every_version). The sentence at docs/parser-plan.md:255 and the doc comment on pat.rs::pat_head_has_dotted_tail still call it a leniency: correct both.

Don't write that the commit closes the issue. Say that its listed leniencies are settled and that the signature `;` one, recorded beside them in the plan, remains. List that one in your last message as deserving its own issue.

**What the first reader found on 11.** Three of the four leniencies are gone from the parser's account: a repeated separator is now an error, a bare head `*` reports the offside error, and `use rec` is a checker error that sema reports. FCS's grammar has no parse error for `use mutable` either. What remains is an object expression whose extra `interface` follows a `with` block on the same line: the interface loop there takes it without a diagnostic, and the repo's own tests say FCS rejects it. Root cause: crates/cst/src/parser/expr_atom.rs::parse_obj_or_computation_brace, in its extra-interface loop. peek_obj_expr_interface_follows skips zero or more close virtuals before the InterfaceMember, so it cannot tell a closed `with` block from one the lex filter never closed. FCS's grammar needs the member body's block closed before the next interface, and on one line the lex filter emits no close there (read from LexFilter.fs, not run). Look at where the current parser stops first: run the two inputs and print the errors before writing the check, since neither test asserts that there are none. The condition to report on is that the preceding item had a `with` block and no BlockEnd, DeclEnd or explicit `end` came between its last token and the InterfaceMember. A new error inside a module-level `let` makes that binding unclean (expr_atom.rs:1043), which changes which close it takes, so include a following `let y = 1` in the grid and check that it survives. When this lands, delete the whole 'Known leniencies' list from docs/parser-plan.md: the separator, `*` and `use rec` entries are already stale. I found no FCS parse error for `use mutable` in pars.fsy (localBinding, line 3394, takes opt_mutable for both keywords); whether the checker objects was not established.
- crates/cst/src/parser/expr.rs:1675 enum SepRun (one boundary per statement; commit 1b1a79b57, #377)
- crates/cst/tests/all/parser_diff_ranges.rs:587 'the former lenient acceptance is closed' (fn bare_head_wildcard_flags_offside_at_eof)
- crates/sema/tests/all/use_rec.rs:1 '`use rec` rejection' (FS0821, a checker error)
- crates/cst/tests/all/parser_diff_obj_expr.rs:193 fn obj_expr_interface_only_two_single_line_is_lenient
- crates/cst/tests/all/parser_diff_obj_expr.rs:384 fn obj_expr_value_binding_single_line_interface_is_lenient
- crates/cst/src/parser/expr_atom.rs:1706 while self.peek_obj_expr_interface_follows() { self.drain_close_virtuals_before_interface(); ...
