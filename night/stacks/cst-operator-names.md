# Operator names and `use … in` operands

Stack `cst-operator-names`. Branch: `claude/night/cst-operator-names`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**This stack starts somewhere else.** It follows a finished stack. Start from the tip of its branch: `git fetch origin claude/night/cst-operands && git switch -c claude/night/cst-operator-names FETCH_HEAD`. The code has moved on since the tickets were written, so check each one against what that branch changed.

**Why these belong together.** Both edit functions that the finished stacks `cst-operands` and `cst-braces` changed.

**Watch out for:**

- Cherry-pick the commits of `claude/night/cst-braces` onto your branch before you start; 1057 needs both.

## 1. cst: the quotation operator names `(<@ @>)` and `(<@@ @@>)` are parsed as empty quotations

Issue: [1057](https://github.com/WoofWare/borzoi/issues/1057). Size M. Value: missing answer.

**Claim.** A parenthesised matching quotation pair, `(<@ @>)` or `(<@@ @@>)`, whose two markers are separated by one or more spaces and nothing else, parses as an operator name wherever `( op )` already does: a value, a dot-qualified segment, a `let` or pattern head, and a member, `val` or member-signature name. A mismatched pair, or one split by a comment or a line break, stays a parse error.

**First test.** Pure Rust, in crates/cst/src/parser/tests/expressions.rs beside `paren_operator_value_minus`: parse "(<@ @>)\n". Today it gives the error "expected expression inside quotation". Expected: no errors, and LONG_IDENT_EXPR > LONG_IDENT > [LPAREN_TOK, IDENT_TOK "<@ @>", RPAREN_TOK]. Then the FCS differential in crates/cst/tests/all/parser_diff_operators.rs beside `diff_ast_paren_op_value_range_step`: `assert_asts_match` on `let x = (<@ @>)`, `let x = (<@@ @@>)` and `let (<@ @>) a = a`, a static member, and a signature `val`. The issue records that FCS gives no diagnostic for the first three; the member and signature forms are inferred from `opName` in pars.fsy.

**Files.** `crates/cst/src/parser/expr_atom.rs`, `crates/cst/src/parser/decls_sig.rs`, `crates/cst/src/parser/classify.rs`, `crates/cst/src/parser/tests/expressions.rs`, `crates/cst/tests/all/parser_diff_operators.rs`, `crates/cst/tests/all/common/normalised_ast/decode.rs`, `crates/assembly/src/op_name.rs`, `crates/sema/src/resolve/extension_names.rs`, `docs/fcs-divergences.md`

**Suites.** cst, assembly, sema, lsp

**Note.** It was left out of the first stacks for this reason, which may now be out of date: It needs two stacks at once. It edits consume_paren_op_value and paren_op_value_len_at, which 1639 and 1640 change in cst-operands. It also needs 1055 from cst-braces: without that, `{ (<@ @>) = b }` goes from a parse error to a wrong tree. Do it once both have landed.

**What the first reader found on 1057.** `paren_op_value_len_at` knows one two-token operator name, `.. ..`. `(<@ @>)` therefore falls to `parse_quote_expr`, which reports "expected expression inside quotation", while FCS's `operatorName: LQUOTE RQUOTE` accepts it. Nothing in the code or its tests handles the pair today. Root cause: crates/cst/src/parser/expr_atom.rs::paren_op_value_len_at recognises a two-token name only through `range_step_op_at`, and `consume_paren_op_value` joins two tokens into one IDENT_TOK only for that pair. The token-only gate for member signatures in crates/cst/src/parser/decls_sig.rs (the `match tok` with the `Token::DotDot` arm, about line 854) mirrors the same omission. The expression and let-head forms do not technically need #1055. The ordering is there because once the pair is a name, `{ (<@ @>) = b }` goes from a parse error to the wrong tree that `{ (+) = b }` already gets (a computation expression where FCS has a record). If #1055 is not done, keep that brace form a parse error. The range-step name is the template to follow: `range_step_op_at`, `consume_paren_op_value`, `operator_head_after`, which already uses `paren_op_value_len_at`. FCS always spells the name with one space whatever the source has. So `(<@   @>)` needs either normalising in op_name.rs (as `is_spaced_range_step` does, with its reference function in the tests) and in the test normaliser `strip_backticks`, or restricting the claim to exactly one space. `parenthesised_operator` in sema's extension_names.rs joins tokens without the space, giving `<@@>`, so it needs the two spellings as `....` has. The issue's `UNMODELLED_FIELD_NAMES` and first-statement table are not in the tree; the grid today has only `KNOWN_CONTEXT`. Best on one branch with #1054, #1055 and #1775 (all brace and operator-name code). #1640 changes which tokens the same function admits.
- crates/cst/src/parser/expr_atom.rs:4128: `let (op_len, op_end) = if let Some(end) = self.range_step_op_at(lparen_pos + 1)` is the only two-token name
- crates/cst/src/parser/expr_atom.rs:543: `self.parse_seq_block_body("expected expression inside quotation")`
- crates/cst/src/parser/classify.rs:707: `is_paren_operator_name` has no LQuote arm
- $BORZOI_CORPUS/src/Compiler/pars.fsy:7123: `| LQUOTE RQUOTE { if $1 <> $2 then reportParseErrorAt ... fst $1 }`
- crates/assembly/src/op_name.rs:71: `("<@ @>", "op_Quotation")`

## 2. cst: a non-block `use … in` / `let! … in` / `use! … in` operand is rejected; FCS accepts it

Issue: [1395](https://github.com/WoofWare/borzoi/issues/1395). Size M. Value: missing answer.

**Claim.** A `let!` or `use!` binder with an explicit `in` (with any raw `and!` followers), and a `use ... in`, parse to FCS's tree as an infix operator's right operand, a parenthesised expression or argument, a `when` guard, and a module header's attribute argument. A binder in those places without `in`, other than the plain `let` forms already parsed, stays rejected.

**First test.** Pure Rust, in crates/cst/src/parser/tests/control_flow.rs: turn `non_block_bang_binders_reject_without_panicking` round, so `let r = m + let! y = m in y\n` has no errors and one `LET_OR_USE_EXPR` headed by a `BINDER_TOK`. Today it has errors. FCS accepts it (recorded for `let v = a + let! x = y in x` in the #1372 branch's grid). Then `assert_asts_match` on the issue's five sources in parser_diff_compexpr.rs, which needs FCS.

**Files.** `crates/cst/src/parser/expr_op.rs`, `crates/cst/src/parser/expr.rs`, `crates/cst/src/parser/expr_atom.rs`, `crates/cst/src/parser/classify.rs`, `crates/cst/src/parser/tests/control_flow.rs`, `crates/cst/tests/all/parser_diff_compexpr.rs`, `crates/cst/tests/all/parser_diff_let_bindings.rs`, `crates/cst/tests/all/common/normalised_ast/from_cst.rs`, `crates/cst/tests/all/parser_diff_prefix_keyword_grid.rs`, `crates/cst/tests/manifests/prefix_keyword_grid.txt`, `crates/cst/tests/manifests/prefix_keyword_grid.base.txt`

**Suites.** borzoi-cst, borzoi-sema

**Note.** It was left out of the first stacks for this reason, which may now be out of date: After foundation 2. What is left once 6 lands is the `use … in` operand and a module header's attribute. A raw `use` goes through parse_let_or_use_expr, which stage S1 rewrites tonight; without S1, dispatching it would accept a `use` with no `in`. It also has a trap: FCS labels a non-block `use` as `Let`, while LetOrUseExpr::is_use reads the text. The bang forms this issue lists are done by 6 in cst-operands.

**What the first reader found on 1395.** The parser dispatches only a raw `let` among non-block binders, and `let!`/`use!` are missing from the set of tokens allowed after `(`. So `a + let! x = y in x` and `(let! x = y in x)` are still rejected, and a unit test pins that. FCS has an explicit `BINDER ... IN` production for them. Root cause: `crates/cst/src/parser/expr_op.rs::parse_minus_expr_inner` has no arm for `Raw(LetBang | UseBang | Use)`; `expr.rs::expr_start_at` and `expr_op.rs::is_expr_start_at` do not admit them (nor `Virtual::Binder` as an infix operand); `classify.rs::raw_after_lparen_starts_expr` omits `LetBang`/`UseBang`. `expr_atom.rs::emit_binder_keyword` handles only the virtual spelling, so `parse_let_or_use_bang` cannot take a raw binder or raw `and!`. #6 asks for the same change for `let!`/`use!`/`and!` only. This issue is the one to keep; close #6 with it.

It needs #1372 first: once raw `use`/`let!`/`use!` start an expression, `- use x = 1 in x` would be accepted unless #1372's diagnostic covers those keywords. The prefix_keyword_grid files listed exist only on the #1372 branch.

The `use` form has a trap. FCS's `defnBindings` labels a non-block `use` with `SynLeadingKeyword.Let` (pars.fsy:3114), so FCS's `IsUse` is false for it, while our `LetOrUseExpr::is_use` reads the text. The normaliser must project a non-block `use` as `Let`, or the trees differ. If that can't be told from the CST, land the bang forms, leave `use` declined and say so on the issue.

Check which spelling reaches the parser for `(let! ...)`: the unit test's doc says raw, but LexFilter pushes a block after `(`, as for `(let a = 1 in a)`, which arrives as the virtual. If so, that form needs only the `classify.rs` entry.
- crates/cst/src/parser/expr_op.rs:191-198 'Only plain `let` is dispatched. `use` is excluded on purpose ... The bang forms (`let!`/`use!`) are likewise not dispatched'
- crates/cst/src/parser/classify.rs:600 `raw_after_lparen_starts_expr` lists Let, Use, Do but not LetBang/UseBang
- crates/cst/src/parser/tests/control_flow.rs:599 `non_block_bang_binders_reject_without_panicking`
- fsharp/src/Compiler/pars.fsy:4607 `| BINDER ceBindingCore EQUALS typedSequentialExprBlock IN opt_OBLOCKSEP moreBinders typedSequentialExprBlock`
- branch claude/issue-1372-decl-expr-after-prefix, prefix_keyword_grid.txt: "let v = a + use! x = y in x\n" | FCS accepts, we reject
