# Parser recovery by FCS's own declaration units

Stack `cst-recovery-units`. Branch: `claude/night/cst-recovery-units`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** WHAT THE CODE DOES. `Parser::parse_module_decls` (crates/cst/src/parser/decls.rs) guesses where each module-level declaration starts and ends. It uses a `needs_sep` flag, a block-depth count, a debris scanner (`consume_stray_debris`), and whether the last `let` pushed an error (`clean` in `parse_module_let`, then `close_module_let_block`, in expr_atom.rs). FCS decides it with FsYacc's error states, which layout can't predict. Several hand-written approximations are parked because each fix lost other declarations.

THE TWO KINDS OF ISSUE.
(1) The verdict differs. We reject and FCS accepts: 20, 556, 557, 558, parts of 647 and 648. We accept and FCS rejects: 951, the rest of 647 and 648. These are bugs.
(2) Both reject.
- (2a) A declaration is lost, invented or swallowed: 2, 4, 1058, 1401, 1405, 1486, 1493, 1494, 1498.
- (2b) Only the placeholder inside the damaged declaration differs (5, 1408, 1409, 1417, 1490), or only the module a kept declaration lands in (1495).
Issue 3 looks already done. Issue 1419 is about test keys only.

WHAT A USER LOSES. In 2a the declaration goes missing from the outline, hover, go-to-definition and completion. Name resolution never consults the damage record (`FileSurface::damage` in sema/src/resolve/model.rs says so), so a later use can bind to an earlier or opened name, which is a wrong answer. In 2b I found nothing the user loses. The maintainer could rule 2b out, but not 2a.

WHAT CHANGES. Two small fixes need no new machinery: #951, and #648's attribute list with nothing after it. For the rest, port FsYacc's engine as a test-only grader first (A1 to A5). If the maintainer agrees to ship FCS's tables, the engine then decides declaration boundaries, but only on files where our parser has already reported an error. A file we parse without error never reaches it, so it costs clean files nothing and can't put a false error on them.

WHAT THE REVIEW CHANGED. Most of its points were right. The stage that ran the engine on every clean file is gone, with the one that rejected everything FCS's grammar rejects, the signature-file stage and the placeholder projection. The lex-filter change for a non-block `let` now lands in the same commit as the rule that lets declarations follow each other with no separator. Text between units goes to today's loop, not to a new rule.

TONIGHT: S1, S2, A1 to A5, C2 and E2. B1, B2, B3 and D2 wait for the second question.

**Watch out for:**

- Stages B1, B2, B3 and D2 wait for a decision by the maintainer. Don't start them.
- In flight: The second question, for B1, B2, B3 and D2 only. Everything else can start now
- In flight: Nothing in the in-flight list is described as touching the parser or lex filter in crates/cst/src. I didn't read those pull requests' diffs
- In flight: Local branch claude/issue-1372-decl-expr-after-prefix (not pushed): it holds parser_diff_prefix_keyword_grid.rs, which #1401 and #1405 cite, and edits expr_op.rs. Reuse the grid if the branch lands, but don't land its parser/reports.rs as well
- In flight: The printer streams (issue 1742's children, PR 1789, foundation 1780) regenerate print manifests under crates/cst/tests/manifests. Those are keyed and should merge, but don't regenerate them here unless a line really moves
- In flight: PR 1343 (issue 1059, stopped in review) changes how the lexer splits a glued `!` or `#`, which would add rows to A3's token mapping
- Risk: I ran nothing. Every claim about today's behaviour comes from the code, the manifests or an issue's own measurements, and where an FCS answer is inferred from pars.fsy or LexFilter.fs the stage says so.
- Risk: Cut after the review: the stage that added an error wherever FCS's grammar rejects (it would have put errors on `(or)` and other sources we accept on purpose), the one that ran the engine on every clean file, the signature-file stage, and the placeholder projection. The cost is that some files FCS rejects stay accepted: the rest of 647 and one shape of 648. They stay pinned.
- Risk: Where I didn't follow the review: it wanted the unclosed-`begin` cells with a following declaration moved off `exact`. That isn't needed. We drop `let after` there today because no separator precedes it, and B2 keeps that condition, so those cells can stay `exact` and #1408's can join them.
- Risk: Where I didn't follow the review: it said #648 (B) needs the engine to model errors reported from grammar actions. S2 does it in one arm of the declaration loop.
- Risk: Where I didn't follow the review: it wanted B2 split in three. B2 is narrower instead. It has no new rule for text between units, D2 simplifies that later, and carrying the verdict through is part of B2's own claim.
- Risk: S1 rests on the lex filter giving an ODECLEND wherever FCS's does. If ours omits one on valid code, S1 adds a false error. The clean fixtures and the corpus are the check, and `diff_ast_infix_rhs_let_offside_body` is the likeliest to fail.
- Risk: The product can't tell when our lex-filter stream differs from FCS's. On such a file the engine's units may be wrong. The damage is limited to files where our parser already reported an error, and the grids' base files catch a declaration lost or a verdict made worse. A3 lists the sources where it can happen.
- Risk: B2 places a declaration by its column, not where FCS puts it. In nested_module_scope.txt that keeps about a thousand pinned lines where FCS puts a column-0 `let z` inside a nested module. Grids whose keys include the enclosing module may then report a cell as worse than `main`. List those with that reason.
- Risk: A1 depends on reading internal values of FSharp.Compiler.Parser by reflection. If the arrays aren't reachable that way, generate them by running the compiler source's own fsyacc over its pars.fsy at the corpus pin (142fe4e6), and check the result against the package some other way.
- Risk: Some errors FCS raises from a grammar action depend on parsed values. A4 lists them and makes no claim, so in B3 a file FCS rejects only that way could become accepted if our own parser misses the error too. The declaration-sequence base file is the guard.
- Risk: From B2 until D2, a file with an error is parsed twice, and the engine runs once. I have no measurement of the cost.
- Risk: S1, S2, A2, A4, B1, B2, B3 and D2 can be written in the cloud without .NET, but their FCS manifests have to be regenerated on a machine with .NET before the stage counts as done. B2 moves many thousands of manifest lines: review those by counts per grid and by check_no_worse_than_base, not by eye.
- Risk: Good stopping points: S1 and S2 (two wrong verdicts fixed), A5 with E2 (a grader, no product change), B3 (no lost declarations, and valid layouts accepted), D2 (one recovery path). Stopping between B3 and D2 leaves recovery code in place that the second pass mostly replaces.

**Order.** The stages are in the order they must be done. You may not reach the end; every stage leaves its crates' tests passing, so stopping early is fine.

## 1. A `let` in an expression needs `in` or a block end before its body

Stage S1 of the plan for issue [2](https://github.com/WoofWare/borzoi/issues/2). Size S; changes behaviour.

**Claim.** When an expression `let` or `use` has a body but neither an `in` nor the lex filter's ODECLEND after its last binding, we report an error at the body's first token. The tree is unchanged. Closed set: the calls to `parse_let_or_use_expr`. `let!` and `use!` are not covered.

**First test.** Pure Rust unit test in parser/tests/expressions.rs on `let a = (f (e) (let x = 1\n                 x))\n`: today `errors` is empty. FCS reports FS0010 at the `x` and FS3118 at the `let` (measured, in the issue). Assert the error, and that the tree is the same as before. Second input: `let a = e, let x = 1\n           x\n`. Guard that must stay accepted: `let f a x =\n    a &&\n    let y = x\n    y\n`, which FCS accepts (`diff_ast_infix_rhs_let_offside_body`).

**Done when.** The 318 `we-accept-its-tree` lines of leading_sign_grid.txt read as agreement. No fixture or corpus file FCS accepts gains an error.

**Files.** `crates/cst/src/parser/expr_atom.rs (`close_binder_binding` returns whether it found a terminator; `parse_let_or_use_expr` reports through `push_in_place_recovery_error`, so the enclosing module `let` still counts as clean)`, `crates/cst/src/parser/tests/expressions.rs`, `crates/cst/tests/all/parser_diff_offside_utf16_grid.rs (KNOWN's five #951 rows)`, `crates/cst/tests/all/parser_diff_leading_sign_grid.rs`, `crates/cst/tests/manifests/leading_sign_grid.txt`

**Deletes.**

- `Cell::is_a_let_body_right_of_its_let` and `assert_we_differ_on_a_let_body_only` in parser_diff_leading_sign_grid.rs, replaced by an assertion that the grid has no difference
- the five 951 rows of `KNOWN` in parser_diff_offside_utf16_grid.rs

**Settles.** [951](https://github.com/WoofWare/borzoi/issues/951)

**Suites.** borzoi-cst, borzoi-sema, borzoi

## 2. An attribute list with nothing after it is an error

Stage S2 of the plan for issue [2](https://github.com/WoofWare/borzoi/issues/2). Size S; changes behaviour.

**Claim.** In an implementation file, an attribute list followed by the end of its module body, a verbose body's `end`, or the end of the file reports an error. The `ATTRIBUTES_DECL` stays. This is #648's part (B). Signature files are not covered.

**First test.** Pure Rust: the end-of-file half of `standalone_attributes_facade`, on `[<assembly: Foo>]\n`. Today `errors` is empty. FCS rejects it (`diff_ast_standalone_attributes_eof` already asserts that) with FS3158, from pars.fsy's `attributes recover` action. Then `module M =\n    let x = 1\n    [<Obsolete>]\nlet y = 2\n`.

**Done when.** Both parsers reject every shape under #648 (B), with equal trees in the three tests above, and no corpus file FCS accepts gains an error.

**Files.** `crates/cst/src/parser/decls.rs (the standalone-attributes arm of `parse_module_decls`: split its end-of-scope half from its expression half)`, `crates/cst/src/parser/tests/structure.rs (`standalone_attributes_facade` asserts no error at the end of a file)`, `crates/cst/tests/all/parser_diff_module_structure.rs (`diff_ast_standalone_attributes_eof`, `_end_of_nested_body` and `_no_cross_scope_fold` move from `fcs_rejects_ours_accepts` to both-reject)`, `crates/cst/tests/manifests/decl_sequence_grid.txt`

**Suites.** borzoi-cst, borzoi-sema, borzoi

## 3. Check in FCS's parser tables, held to the FCS we test against

Stage A1 of the plan for issue [2](https://github.com/WoofWare/borzoi/issues/2). Size M; tests only, pinning what we answer today.

**Claim.** The checked-in tables (actions, gotos, immediate actions, reduction lengths, production-to-nonterminal, terminal and nonterminal names, the start state of implementationFile) are the ones inside FSharp.Compiler.Service 43.13.101. Closed set: that one package version. They sit behind a test-only feature `fsyacc-reference`, in the style of `rowan-reference`.

**First test.** New group `fsyacc_tables`, test `checked_in_tables_are_fcs_s`: run `fcs-dump parser-tables` and compare every array with the checked-in one. It fails today because neither side exists. The reference is the arrays named `_fsyacc_*` in the generated pars.fs. A second, FCS-free test reads `$BORZOI_CORPUS/src/Compiler/pars.fsy` and checks that each production's right-hand-side length equals `reductionSymbolCounts`, which also gives each production its symbol names. The pars.fs under ../fsharp/artifacts/obj is from January 2026 and is NOT the right version: use it only to learn the format.

**Done when.** Both tests pass, and bumping the FSharp.Compiler.Service version without regenerating the tables fails the first one with the regeneration command in the message.

**Files.** `tools/fcs-dump/Program.fs (new op `parser-tables`, by reflection on the internal module FSharp.Compiler.Parser, failing loudly by name as `internalLex` does)`, `crates/cst/src/parser/fsyacc/mod.rs`, `crates/cst/src/parser/fsyacc/tables.rs (generated static arrays, rustfmt::skip)`, `crates/cst/src/parser/mod.rs`, `crates/cst/Cargo.toml`, `crates/cst/tests/all/fsyacc_tables.rs`, `crates/cst/tests/all/main.rs`, `crates/cst/AGENTS.md`

**Suites.** borzoi-cst

## 4. The lex filter records each token it swallows

Stage A2 of the plan for issue [2](https://github.com/WoofWare/borzoi/issues/2). Size S; no change in behaviour: manifests stay byte-identical.

**Claim.** For every `)`, `}`, `type` and `module` that `lexfilter::filter_collect` drops, `FilterRun` holds the raw index and the position in the filtered stream where FCS's parser would read its COMING_SOON and IS_HERE tokens. Closed set: those four kinds. The filtered stream itself is unchanged.

**First test.** Unit test in crates/cst/src/lexfilter: for `let x = (1)\ntype T = int\n`, the swallowed list holds the `)` and the `type`, each at its place. There is no such list today. The property to write with it (pure Rust, over the lexfilter_diff fixtures and the corpus): every significant raw token's span is covered by filtered tokens or by the swallowed list, never by both. Name the cases where one filtered token covers two raw ones (`else if` on one line becomes one ELIF), where an ODECLEND covers an `in` or `done`, and where one raw token gives two filtered ones (a split `>>` or `|}`).

**Done when.** The property holds over the lexfilter fixtures and the corpus, and every manifest in crates/cst/tests/manifests is byte-identical.

**Files.** `crates/cst/src/lexfilter/mod.rs (FilterRun, Filter)`, `crates/cst/src/lexfilter/pushes.rs (the TYPE and MODULE arms)`, `crates/cst/src/lexfilter/balance.rs`, `crates/cst/src/lexfilter/interp_parens.rs`, `crates/cst/src/lexfilter/head_transitions.rs`, `crates/cst/src/lexfilter/undentation_tests.rs or a new unit-test module beside it`

**Suites.** borzoi-cst

## 5. Lex filter: `type` and `module` close the expression they interrupt

Stage C2 of the plan for issue [2](https://github.com/WoofWare/borzoi/issues/2). Size M; changes behaviour.

**Claim.** A `type` or `module` keyword inside open brackets, sequence blocks or vanilla contexts closes them, emitting the block ends FCS's `insertComingSoonTokens` emits, down to the nearest module or namespace body. Closed set: those two keywords, except a `type` whose innermost open bracket is a `(` directly followed by `#`. That one is inline IL, which FCS exempts by a compiler flag we don't have, so it stays as today and is written down as a divergence.

**First test.** `assert_filtered_streams_match` in lexfilter_diff/modules.rs on `let x = (\ntype T = int\n`: our filter leaves the bracket's contexts open under the `type`; FCS pops them and emits their OBLOCKENDs first (inferred from LexFilter.fs's `insertComingSoonTokens`; the test measures it). Guards that must not move: `inline_il_type_argument` in parser/tests/expressions.rs, and the FSharp.Core lines of parser_corpus_diff.txt.

**Done when.** Every opener of the bracket-leftovers grid, before `type` and before `module`, has FCS's stream. `check_no_worse_than_base` passes with no new accepted entries. If the faithful stream makes today's parser lose declarations, as the non-block `let` change did, hold this change and land it in B2's commit.

**Files.** `crates/cst/src/lexfilter/pushes.rs (the TYPE and MODULE arms, whose comments say the unwind isn't modelled)`, `crates/cst/src/lexfilter/mod.rs`, `crates/cst/tests/all/lexfilter_diff/modules.rs`, `crates/cst/tests/all/parser_diff_recovery.rs`, `crates/cst/tests/manifests/{bracket_leftovers_grid,decl_sequence_grid_streams}.txt and the other recovery grids'`, `docs/fcs-divergences.md`

**Suites.** borzoi-cst, borzoi-sema, borzoi

## 6. Grade the exact terminal stream FCS's parser reads

Stage A3 of the plan for issue [2](https://github.com/WoofWare/borzoi/issues/2). Size L; tests only, pinning what we answer today.

**Claim.** An adaptor turns our filtered stream plus the swallowed list into FCS's terminals, and equals FCS's own stream token by token, COMING_SOON copies included. Closed set: the lexfilter_diff fixtures, the declaration-sequence grid and the corpus. A source where the streams differ is pinned with its first differing token.

**First test.** Group `fsyacc_terminals`, smallest input `let x = (1)\n`. Today our stream has no `)` at all. FCS's parser reads OLET IDENT EQUALS OBLOCKBEGIN LPAREN INT32, six RPAREN_COMING_SOON, RPAREN_IS_HERE, six OBLOCKEND_COMING_SOON, OBLOCKEND_IS_HERE, ODECLEND (inferred from LexFilter.fs's outer `LexFilter.GetToken`; the test measures it). Points to get right: the operator classes come from lex.fsl by first character; `yield` and `return` are both YIELD; `|` before `null` is BAR_JUST_BEFORE_NULL; signs are folded into literals; LexError::Unknown is LEX_FAILURE; an unterminated string or comment is EOF.

**Done when.** Every corpus file and lexfilter_diff fixture is equal or pinned, and the pinned set over the declaration-sequence grid is explained by decl_sequence_grid_streams.txt. The manifest also says which pinned sources FCS accepts, because those are the ones where B3 will still reject valid code.

**Files.** `crates/cst/src/parser/fsyacc/terminals.rs (an exhaustive match on TokenKind and Virtual, so a new token kind is a compile error)`, `tools/fcs-dump/Program.fs (tokens-lexfilter-internal-batch: an option that names every token by `token_to_string` and keeps the COMING_SOON copies)`, `crates/cst/tests/all/fsyacc_terminals.rs`, `crates/cst/tests/all/main.rs`, `crates/cst/tests/all/common/mod.rs`, `crates/cst/tests/manifests/fsyacc_terminals.txt`, `tools/ci/corpus-sweeps.sh`, `.github/workflows/ci.yml`, `crates/oracle-harness/src/hostile/boundaries.tsv (only if a new generator is added)`

**Suites.** borzoi-cst

## 7. Port FsYacc's engine, with the errors its actions report

Stage A4 of the plan for issue [2](https://github.com/WoofWare/borzoi/issues/2). Size L; tests only, pinning what we answer today.

**Claim.** The Rust engine makes the same shifts, reductions, pops and discards as prim-parsing.fs's `interpret`, the end-of-file countdown included. It calls a source rejected if it meets an error event, or reduces a production whose action always reports, or one whose `recover` or `ends_*` child came through an alternative other than `error`. Actions whose report depends on parsed values are listed and make no claim. Closed set: sources whose terminal stream A3 grades equal.

**First test.** Group `fsyacc_engine`, four inputs. `let x = 1\n`: not rejected. `let x = )\n`: error event at the `)`. `let x = (\n`: no error event, but rejected, because `recover` was reduced from the end of the file and the action reports. `yield\n`: not rejected, because that production's action reports nothing (see the header of parser_diff_operandless_yield_grid.rs). There is no engine today, and all four answers are inferred from pars.fsy. A second test reads pars.fsy and fails if an action that calls a reporting function has no entry in verdict.rs. The strongest check needs no .NET: every corpus file that parser_corpus_diff.txt doesn't list is accepted by both parsers, so the engine must not reject it.

**Done when.** Over the corpus and the operand-less-yield, unclosed-`begin` and bracket-leftovers grids: `rejected` implies FCS rejects, and `not rejected` implies FCS accepts, or the source is pinned with what rejected it (a value-dependent action, the lexer, or an FS0058).

**Files.** `crates/cst/src/parser/fsyacc/engine.rs`, `crates/cst/src/parser/fsyacc/verdict.rs (one entry per production: always reports, reports when its named child ended early, depends on values, never)`, `crates/cst/tests/all/fsyacc_engine.rs`, `crates/cst/tests/all/main.rs`, `crates/cst/tests/all/parser_diff_operandless_yield_grid.rs, parser_diff_unclosed_begin_grid.rs, parser_diff_recovery.rs (share their cells)`, `crates/cst/tests/manifests/fsyacc_corpus.txt`, `tools/ci/corpus-sweeps.sh`, `.github/workflows/ci.yml`

**Suites.** borzoi-cst

## 8. Read module-level declarations off the reductions, graded against FCS (go or no-go)

Stage A5 of the plan for issue [2](https://github.com/WoofWare/borzoi/issues/2). Size L; tests only, pinning what we answer today.

**Claim.** The engine yields a list of units: kind, first and last terminal, enclosing module, and whether FCS kept the unit or popped it off the stack. Its kept units are FCS's module-level declarations, by start, kind and enclosing module. The end of a unit is not graded here: B2 grades it through the trees. Closed set: the existing recovery grids, the one-token-deletion sample and the rejected corpus files, `.fs` and `.fsx`, whose terminal streams are equal.

**First test.** Group `fsyacc_units`: the units must be the ones `common::recovery::fcs_units` reads from FCS's tree. Start from inputs that need recovery: `module M\nlet x = a\n  let y = 1\nlet z = 2\n`, and #1493's two layouts, `module M =\n    let a = 1\n      let b = 2\n  let c = 2\n` (FCS keeps a, b and c in M) and `let a = 1\n    do ()\n    let c = 2\n` (FCS reads one expression). A declaration FCS starts at the body of an unclosed `begin` matches a unit whose first token is that `begin`.

**Done when.** Over the cells with equal streams, every unit agrees or is pinned with one of a closed list of reasons. GO OR NO-GO: if more than 1% of those cells disagree for a reason nobody can name, stop the stack here. A1 to A5 then stand as a grader, and nothing in the product has changed.

**Files.** `crates/cst/src/parser/fsyacc/units.rs (semantic values only for the module family: implementationFile down to moduleDefn, namedModuleDefnBlock and wrappedNamedModuleDefn)`, `crates/cst/tests/all/fsyacc_units.rs`, `crates/cst/tests/all/main.rs`, `crates/cst/tests/all/common/recovery.rs`, `crates/cst/tests/all/parser_diff_recovery.rs, parser_diff_module_recover_grid.rs, parser_diff_unfinished.rs, parser_diff_decl_sequence_grid.rs, parser_diff_unclosed_begin_grid.rs, recovery_sweep.rs (share their cell generators)`, `crates/cst/tests/manifests/fsyacc_units.txt`, `tools/ci/corpus-sweeps.sh`, `.github/workflows/ci.yml`, `docs/parser-recovery-oracle.md`

**Suites.** borzoi-cst

## 9. Test keys: a unit starts at its first token

Stage E2 of the plan for issue [2](https://github.com/WoofWare/borzoi/issues/2). Size S; tests only, pinning what we answer today.

**Claim.** The recovery relation keys a declaration on both sides by the first token of the engine unit that holds it, so an unclosed `begin` needs no rule of its own. Closed set: every declaration in a graded file. A5's own check still reads FCS's raw start, so the engine is not graded against itself.

**First test.** `unclosed_begin_keys_agree_where_trees_do`, body `(1)`, source `begin (1)`: the trees are equal but the keys differ, one of the 814 such cells #1419 counts. Expected: equal keys.

**Done when.** Every cell of that test whose trees agree has equal keys, with no list of claimed bodies.

**Files.** `crates/cst/tests/all/common/recovery.rs`, `crates/cst/tests/all/common/range_audit.rs`, `crates/cst/tests/all/parser_diff_unclosed_begin_grid.rs`

**Deletes.**

- `unclosed_begin_body_start` and `impl_decl_unclosed_begin` in range_audit.rs
- `Unit::unclosed_begin` in recovery.rs

**Settles.** [1419](https://github.com/WoofWare/borzoi/issues/1419)

**Suites.** borzoi-cst
