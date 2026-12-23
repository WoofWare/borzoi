# What the lexer, directive driver and lexical scans report

Stack `cst-lexical-diagnostics`. Branch: `claude/night/cst-lexical-diagnostics`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** 98, 1059, 1412 and 1321 all edit parser/mod.rs::lexical_diagnostics (its fixed-size array) and the lines of parse_tree that take it apart. 98 and 1059 also both rewrite reserved_ident_diagnostics. 1059 and 1322 rewrite the same mid-line `#` branch of DriverCore::step, and 1322 and 1335 both change the driver's reference walk (active_mask). 1381 and 1322 decide what may stand at the start of a file and edit the same comment in decls.rs.

**Watch out for:**

- cst-recovery-units (foundation 2), stage A3, sixth of its nine and so possibly reached tonight, adds parser/fsyacc/terminals.rs with an exhaustive match on TokenKind. 1412 adds a TokenKind variant. The two branches merge without a text conflict and then don't compile. Whichever lands second adds the arm, mapping each of the nine spellings to the FCS terminal it names (`__token_ODO` to ODO, `__token_constraint` to CONSTRAINT, and so on), and reruns the fsyacc_terminals group. 1059 and 1321 add no kind, but they change which text an Ident or a lone `~` can hold, so rerun that group for them too.
- cst-recovery-units, stage A1, adds a module line and a feature to parser/mod.rs. Its later stages B2, B3 and D2 restructure parse_tree, but they wait for a decision by the maintainer and aren't being done tonight. Keep every change in parse_tree to the lines that collect diagnostics.
- cst-literals: 98 edits one push in parse_const_payload (the byte-character warning), and 1488 and 1346 edit its Float64, BigNum and Decimal arms. 1381 and 1346 each remove one exception from lexer_ident_class_grid::diff_identifier_class_every_bmp_character. Both conflicts are a few lines: keep both edits.
- cst-operands: 1059, 1639 and 1640 all move lines of prefix_operator_grid.txt. The manifest is keyed, so merge it with the merge driver or regenerate it after the second one lands.
- cst-offside-patterns: 1323 asks for a pair to be removed from the grid 1059 adds. Whichever lands second deletes it. 19 there adds an FS0058 warning, which 98's filter covers with no further change.
- Tooling issue 1786 edits comments in directives/driver.rs, directives/mod.rs and parser_diff_ifdef.rs, and 1119 edits the property tests inside driver.rs, line.rs and warn_directives.rs. Land this stack first.
- The LSP's stamp and cache sessions are changing the LSP. 98's edit to lsp/src/diagnostics.rs should be a line or two.

## 1. #nowarn and #warnon silence the parser's own warnings

Issue: [98](https://github.com/WoofWare/borzoi/issues/98). Size M. Value: wrong answer real code.

**Claim.** A warning in Parse::warnings whose FCS number is turned off by the file's own #nowarn / #warnon scopes at the warning's start line is not reported, at every language version. Closed set of numbers, which is every warning the parser emits today: FS0046, FS0058, FS0203, FS0236, FS1157 and FS3876. Errors are never suppressed. Outside the claim: project-level NoWarn, compiler flags, and the pre-10.0 rule that a script's #nowarn covers the whole script.

**First test.** Pure Rust, in crates/cst/src/parser/tests/reserved_idents.rs. (1) `reserved_warnings("#nowarn \"46\"\nlet break = 10\n")` must be empty. Today it returns the FS0046 warning at `break`. (2) `"#nowarn \"58\"\nlet f = function\n"` parsed with parse_with_options at LanguageVersion::V7_0 must have no warnings. Today it has the FS0058 offside warning at the end of the file; diff_offside_function_no_clauses_at_eof_v7 already says that one is a warning at 7.0. Its FS0010 error must stay. FCS hides both warnings (inferred from WarnScopes.fs and CompilerDiagnostics.fs, not run). Pair (1) with `#nowarn "46"`, `#warnon "46"`, `let break = 10`, which must still warn at 10.0 and later.

**Files.** `crates/cst/src/parser/mod.rs`, `crates/cst/src/parser/warn_directives.rs`, `crates/cst/src/parser/expr_atom.rs`, `crates/cst/src/parser/tests/mod.rs`, `crates/cst/src/parser/tests/reserved_idents.rs`, `crates/cst/tests/all/parser_diff_feature_gates.rs`, `crates/lsp/src/diagnostics.rs`, `docs/fcs-divergences.md`, `docs/ifdef-plan.md`

**Suites.** borzoi-cst, borzoi

**Note.** The warnings are assembled in parser/mod.rs::parse_tree, not in parse_with_options. Put the filter in a function of its own and call it once, after the `for diag in offside_diagnostics` loop and just before `warnings.sort_by`. That is the first point where every source of warnings has been merged. The directive warnings are added before that loop and the FS0058 ones inside it, so a filter placed any earlier misses FS0058. `#nowarn "203"` silences the directive warnings too. parse_tree should gain one line: foundation 2 may later restructure the rest of that function.

FCS's containment is by line and strict: the warning's start line must be after the #nowarn's line and before the closing #warnon's line, so a warning on the directive's own line is still shown. Lines are the file's real ones, not #line ones. Below 10.0, directives inside nested modules are ignored and a top-level #warnon is only an error. warn_directive_diagnostics already selects the commands that way, so reuse its list.

Only about six sites make warnings: give the number to a warning-only type and leave the many ParseError sites alone. In expr_atom.rs the only edit is the ByteCharVerdict::Warning push.

A good property is a naive line-by-line reference for the scopes against the fold. Add #nowarn fixtures to parser_diff_feature_gates, which already compares whole diagnostic sets with FCS. Reporting FS3535 as well is a separate change.

**What the first reader found on 98.** The parser puts every warning in Parse::warnings unfiltered and the LSP publishes them all, so a warning the file silences with #nowarn is still shown where fsc shows nothing. The issue's stated trigger, surfacing warnings to the client, has already happened. Root cause: crates/cst/src/parser/mod.rs::parse_with_options (where `warnings` is assembled) never applies the directive scopes, and ParseDiagnostic / ParseError carry no warning number to apply them by. warn_directives::report_unmatched_warnons builds FCS's scope stack and throws it away. FCS's containment rule is by line and strict: the warning's start line must be after the #nowarn's line and before the closing #warnon's line, so a warning on the directive's own line is still shown. Below 10.0, directives inside nested modules are ignored and a top-level #warnon is only an error; warn_directive_diagnostics already selects the commands that way, so reuse its list. Lines are the file's real ones, not #line ones. Filter after the directive warnings are added, since `#nowarn "203"` silences those too. Only about six sites make warnings, so give the number to a warning-only type and leave the many ParseError sites alone. A good property: a naive line-by-line reference for the scopes against the fold. Add #nowarn fixtures to parser_diff_feature_gates, which already compares whole diagnostic sets with FCS. FS3535 could then be reported as well (that harness excludes it only because #nowarn is not consumed), but that is a separate change.
- crates/cst/src/parser/mod.rs:209-213 `Not yet honoured: #nowarn / #warnon suppression ... a consumer would surface a warning the user silenced`
- crates/lsp/src/diagnostics.rs:220-225 `.warnings.iter().map(|e| (e, DiagnosticSeverity::WARNING))`
- crates/cst/src/parser/warn_directives.rs:275 `report_unmatched_warnons` folds the scopes, but only to report a repeated #warnon
- docs/fcs-divergences.md:167 `numbers parsed but not consumed`
- fsharp src/Compiler/Driver/CompilerDiagnostics.fs:411-433 AdjustSeverity hides a warning when localNowarn() holds

## 2. An identifier with a glued ! or # is one token and reports FS1141

Issue: [1059](https://github.com/WoofWare/borzoi/issues/1059). Size L. Value: wrong answer contrived.

**Claim.** An FCS `ident` (keyword spellings and `_` included) with one `!` or `#` glued to it is one identifier token, and the parser reports FS1141 over that lexeme. The fixed tokens `let!`, `use!`, `do!`, `yield!`, `return!`, `match!`, `and!` and `while!` still win. FS0046 covers `break!` whole and is absent for `break#`. After a glued `#` whose directive rule takes the following letters (`#ifdef!`), the suffix stays a separate token.

**First test.** Pure Rust, in crates/cst/src/parser/tests/reserved_idents.rs: `parse("let x = a!p\n")` should have exactly one error, "Identifiers followed by '!' are reserved for future use", over 8..10. Today it has no errors and applies `a` to `!p`. FCS rejects it with FS1141 (pinned at prefix_operator_grid.txt:843); the span is the rule's LexemeRange, read from lex.fsl. Add `foo#` (8..12), `break!` (FS1141 and FS0046 over the whole lexeme) and `let!` (no FS1141).

**Files.** `crates/cst/src/lexer/mod.rs`, `crates/cst/src/lexer/tests.rs`, `crates/cst/src/directives/driver.rs`, `crates/cst/src/parser/mod.rs`, `crates/cst/src/parser/tests/reserved_idents.rs`, `crates/cst/tests/all/parser_diff_glued_ident_suffix_grid.rs`, `crates/cst/tests/all/main.rs`, `crates/cst/tests/all/common/mod.rs`, `crates/cst/tests/all/lexer_diff.rs`, `crates/cst/tests/all/parser_diff_prefix_operator_grid.rs`, `crates/cst/tests/manifests/prefix_operator_grid.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi-cst, borzoi-sema, borzoi

**Note.** Lift from draft PR 1343, branch origin/claude/issue-1059-glued-ident-suffix (head d316541ff). Start from this stack, not from that branch.

Take: the regex alternation (simplified to an optional `[!#]` on the now-exact class), ident_suffix_diagnostics, the simplified reserved_ident_diagnostics, the 525-line grid, and the boundaries.tsv row. That row is `not-applicable` with a reason; a new `pending` row would exceed the backlog ceiling.

Drop RunsOn::Numeric and the `\p{No}` test, because main now lexes both as FCS does. Keep only the `#`-head decline (if, else, elif, endif, nowarn, warnon). Grade numeric predecessors on whole cells.

reserved_ident_diagnostics will carry the warning numbers 98 added just below: keep them. The grid's exclusions for 1321, 1322, 1323 and 1335 stay for now; 1335, 1322 and 1321 come later in this stack and each should delete its own. 1323 is in another stack.

The `a!…p`, `f!… p` and `f!…1` lines of prefix_operator_grid.txt move, which needs FCS to regenerate. lexical_diagnostics returns a fixed-size array that crates/sema/examples/parse_counts.rs also calls.

**What the first reader found on 1059.** The identifier regex still stops before a glued `!` or `#`, and no FS1141 is reported anywhere. So `a!p` and `f! p` parse cleanly with a tree of their own, where FCS rejects them. The identifier-class and malformed-numeric prerequisites that stopped draft 1343 have both landed. Root cause: `crates/cst/src/lexer/mod.rs::Token::Ident`'s regex has no suffixed form, so Logos emits `Ident` then `Op("!…")` or `Hash`. `crates/cst/src/parser/mod.rs::reserved_ident_diagnostics` and `glued_ident_suffix` patch up only the FS0046 span for that split, and `lexical_diagnostics` has no FS1141 scan. `directives/driver.rs`'s `ident_end` / `is_fcs_ident` exist only to work around the same split. Lift from draft PR 1343 (branch claude/issue-1059-glued-ident-suffix, head d316541ff, +747/-129); most of it is reusable. Take the regex alternation (simplify it to an optional `[!#]` on the now-exact class), `ident_suffix_diagnostics`, the simplified `reserved_ident_diagnostics`, the 525-line grid and the boundaries.tsv row. Drop `RunsOn::Numeric` and the `\p{No}` test: main now lexes both as FCS does. Keep only the `#`-head decline (if, else, elif, endif, nowarn, warnon) for a mid-line `#ifdef!`, which FCS lexes as HASH_IDENT. Grade numeric predecessors on whole cells, which finishes 1332. The grid's exclusions for 1321, 1322, 1323 and 1335 stay. The `a!…p`, `f!… p` and `f!…1` lines of prefix_operator_grid.txt move and need FCS to regenerate; the module doc there names 1059. `lexical_diagnostics` returns a fixed-size array that crates/sema/examples/parse_counts.rs also calls. The draft's branch is checked out in another worktree, so start a new branch from main.
- crates/cst/src/lexer/mod.rs:410 the `Ident` regex takes no trailing `!` or `#`
- crates/cst/src/parser/mod.rs:1289 `doesn't yet emit FS1141 for any identifier (the general ident '!'/ident '#' gap`
- crates/cst/tests/manifests/prefix_operator_grid.txt:843 `"a!p"	fcs-rejects(FS1141) we-accept-another-tree`
- $BORZOI_CORPUS/src/Compiler/lex.fsl:358 `| ident '!'` and :364 `| ident ('#')`, each failing with lexIdentEndInMarkReserved
- crates/cst/src/lexer/numeric.rs:112 scan_numeric now owns `1foo`, so `1foo!` is the malformed literal then `!`

## 3. A byte-order mark is trivia only at the start of the file

Issue: [1381](https://github.com/WoofWare/borzoi/issues/1381). Size S. Value: wrong answer contrived.

**Claim.** A byte-order mark is trivia only as the first character of the file. Anywhere else in active code outside a comment or string, it lexes as every other `\Cf` character does: part of an identifier it follows, otherwise one lex error over exactly its three bytes. Inputs covered: one U+FEFF at file start, after a newline, between tokens on a line, inside an identifier, in a comment, in a string and in inactive `#if` code, plus two at file start (the second is an error).

**First test.** Pure Rust, in crates/cst/src/lexer/tests.rs: lex "let a = 1\n\u{FEFF}x". Today the mark is `Token::Whitespace` at 10..13 with no error. It should be `Err(LexError::Unknown)` at 10..13, then `Ident("x")`. FCS reports LEX_FAILURE at the mark, then Identifier `x` (the issue says so, and diff_identifier_class_every_bmp_character requires that line to diverge). Then delete the MID_FILE_BOM exception from that sweep and add the grid of positions, both graded by FCS.

**Files.** `crates/cst/src/lexer/mod.rs`, `crates/cst/src/lexer/interp.rs`, `crates/cst/src/lexer/tests.rs`, `crates/cst/src/directives/driver.rs`, `crates/cst/src/directives/line.rs`, `crates/cst/src/parser/decls.rs`, `crates/cst/examples/parse_bench.rs`, `crates/cst/tests/all/lexer_ident_class_grid.rs`, `crates/cst/tests/all/parser_diff_module_structure.rs`

**Suites.** borzoi-cst, borzoi-sema, borzoi

**Note.** DriverCore::next_logos_token builds InterpDriver over `&source[pos..]`, so "the slice starts with a BOM" is the wrong test: a slice that starts mid-file can begin with one. Apply the file-start rule only at absolute offset 0, both in the public lexer::lex and in the driver. Keep a leading mark and the spaces after it as one whitespace token, as now, so trees don't move. recognise_directive already skips a BOM only at offset 0.

The edits to line.rs, decls.rs, parse_bench.rs and parser_diff_module_structure.rs are comments that describe the old leniency. The one in decls.rs also names the `#!` leniency, which 1322 removes later in this stack.

**What the first reader found on 1381.** `Token::Whitespace` still takes U+FEFF anywhere in the file, so a mid-file byte-order mark is silent trivia where FCS reports an unexpected character. A test pins this as a known divergence. Root cause: crates/cst/src/lexer/mod.rs::Token::Whitespace: the regex has U+FEFF in its class because Logos has no file-start anchor. Drop it from the class and have the drivers emit the leading mark as whitespace at absolute offset 0 only. `DriverCore::next_logos_token` builds `InterpDriver` over `&source[pos..]`, so `slice starts with a BOM` is the wrong test: a slice that starts mid-file could begin with one. Apply the file-start rule only when the absolute position is 0, both in the public `lexer::lex` and in `DriverCore`. Keep a leading mark and the spaces after it as one whitespace token, as now, so trees don't move. `recognise_directive` already skips a BOM only at offset 0. The line.rs, decls.rs, parse_bench.rs and parser_diff_module_structure.rs edits are comments that describe the old leniency. Same file as 1321, 1322 and 1412, so put them on one branch or expect small conflicts.
- crates/cst/src/lexer/mod.rs:200 `#[regex(r"[ \t\u{FEFF}]+")]`
- crates/cst/tests/all/lexer_ident_class_grid.rs:212 `const MID_FILE_BOM: char = '\u{feff}';`
- crates/cst/tests/all/lexer_ident_class_grid.rs:271 `} else if start && l.c == MID_FILE_BOM {` pins our side as having no lex error
- crates/cst/src/parser/decls.rs:1817 comment: a mid-file `U+FEFF` is something FCS `rejects but ours does not`

## 4. FCS's nine __token_* words are not identifiers

Issue: [1412](https://github.com/WoofWare/borzoi/issues/1412). Size S. Value: wrong answer contrived.

**Claim.** Each of FCS's nine `__token_*` words, unquoted, lexes as a token of its own and never as an identifier, and every use is a parse error over the word. The set is closed: the nine rows of FCS's keyword table. We don't model what FCS's grammar would do with the offside token the word names, so a program FCS accepts by using one that way is a stated decline.

**First test.** Pure Rust, in crates/cst/src/lexer/tests.rs beside the `KeywordString` cases: lexing "__token_ODO" gives `Token::Ident("__token_ODO")` today and must give the new token. With it, a parser test that `let __token_ODO = 1` has an error over 4..15; today it has none. Then an FCS check in lexer_diff.rs that all nine words have FCS's token kind (`OffsideDo` and so on) in a one-line binding. The issue records FCS's `OffsideDo` and FS0010 for `let x = - __token_ODO f`; that FCS rejects the binding-name case is inferred from its keyword table.

**Files.** `crates/cst/src/lexer/mod.rs`, `crates/cst/src/lexer/kind.rs`, `crates/cst/src/lexer/tests.rs`, `crates/cst/src/parser/mod.rs`, `crates/cst/src/parser/tests/reserved_idents.rs`, `crates/cst/tests/all/common/mod.rs`, `crates/cst/tests/all/lexer_diff.rs`, `crates/lsp/src/handlers/semantic_tokens.rs`, `crates/lsp/tests/all/fsharp_name_lexes_back.rs`

**Suites.** borzoi-cst, borzoi-print, borzoi

**Note.** Follow KeywordString: one text-carrying variant for all nine, matched by literal so it beats Ident. Add a lexical diagnostic over the token in lexical_diagnostics, so that no recovery path can swallow it silently. rust_kind_name maps each spelling to FCS's kind name. The LSP test the_oracle_is_blind_to_the_synthetic_lexer_words must flip to assert that the oracle now sees them.

The new TokenKind also needs an arm in a file you can't see from here: the cst-recovery-units stack is adding an exhaustive match over TokenKind in parser/fsyacc/terminals.rs. Say so in the commit body, with the nine words and the FCS terminals they name (LexHelpers.fs, the rows after `__token_OBLOCKSEP`), so that whoever lands second can add it.

The files the issue names (common/fcs_grammar.rs, parser_diff_prefix_keyword_grid) aren't on main, so there is no exclusion to remove. With 1059 done, `__token_ODO!` is a glued identifier in FCS: check which rule wins there, and leave it outside the claim if it isn't clear.

**What the first reader found on 1412.** Our lexer has no entry for FCS's nine `__token_*` keywords, so each is an ordinary identifier and `let __token_ODO = 1` parses cleanly. An LSP test pins this as a blind spot. Root cause: crates/cst/src/lexer/mod.rs::Token has no variant for these words, so the `Ident` regex takes them. Follow `KeywordString`: one text-carrying variant for all nine, matched by literal so it beats `Ident`. Add a lexical diagnostic over the token in `lexical_diagnostics`, so that no recovery path can swallow it silently. That function returns an array of five lists, so its callers change too. `rust_kind_name` maps each spelling to FCS's kind name. The LSP test `the_oracle_is_blind_to_the_synthetic_lexer_words` must flip to assert that the oracle now sees them. The files the issue names (common/fcs_grammar.rs, parser_diff_prefix_keyword_grid) aren't on this tree, so there is no exclusion to remove.
- crates/lsp/tests/all/fsharp_name_lexes_back.rs:173 `lexes_as_one_identifier("__token_OBLOCKSEP")` is asserted to be `Some("__token_OBLOCKSEP")`
- crates/cst/src/lexer/mod.rs:392 only `__SOURCE_DIRECTORY__`, `__SOURCE_FILE__` and `__LINE__` have tokens of their own
- crates/print/src/names.rs:20 and crates/assembly/src/display.rs:111 already quote the nine words
- fsharp src/Compiler/SyntaxTree/LexHelpers.fs:371 `FSHARP, "__token_OBLOCKSEP", OBLOCKSEP` to line 379 `FSHARP, "__token_constraint", CONSTRAINT`

## 5. #else and #endif with trailing text follow FCS's three outcomes

Issue: [1335](https://github.com/WoofWare/borzoi/issues/1335). Size M. Value: wrong answer contrived.

**Claim.** A line-start `#else` or `#endif` followed on its line by something other than whitespace or a `//` comment gives FCS's verdict, error spans, following tokens and `#if` state. Inputs covered: the two keywords; what follows (each operator character, `#`, a bracket, a spaced word); no indentation, spaces or a tab before the `#`; and four states: no `#if` open, live branch, dead branch at depth 0, dead branch nested one deeper. `#if` and `#elif` are in the grid as controls and must not move.

**First test.** Pure Rust, in crates/cst/src/directives/driver.rs, no symbols defined. (1) "#if U\n#if A\n#endif!\n#endif\n#endif\nlet x = 1\n": today `#endif!` pops the inner frame, so the last `#endif` is reported as UnmatchedEndIf; FCS accepts the file. (2) "#if U\n#if A\n#endif X\n#endif\nlet x = 1\n": today no error; FCS reports FS1171 over `X`. (3) "#else!\n": today no token; FCS gives an error over `#else`, then the operator `!`. All three FCS answers are read from lex.fsl; only (3) is also in the issue. Run the FCS grid in parser_diff_ifdef.rs before trusting (1) and (2).

**Files.** `crates/cst/src/directives/line.rs`, `crates/cst/src/directives/driver.rs`, `crates/cst/tests/all/parser_diff_ifdef.rs`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi-cst, borzoi-sema, borzoi

**Note.** The issue's "FCS lexes on after it" holds only with no `#if` open. With one open, FCS swallows the rest of the line, reports FS1171, and even `#else junk` leaves lexing live. After an error in nested dead code FCS forgets the nesting depth, because it was a parameter of the skip rule: only the frames on its own stack remain.

fslex takes the longest match, and its word rule excludes spaces but not tabs. So in dead code `#endif!` and `#endif<TAB>X` are text, while an `#endif!` indented by spaces, and `#endif X`, are directives. The driver's reference walk (active_mask) must follow the same rules.

If the grid shows the resume-live case is too much, report the error and spans exactly and leave the tokens after it as a stated non-claim. The issue's last clause names parser_diff_glued_ident_suffix_grid: 1059 brings it onto this branch, so drop that grid's 1335 exclusion if 1059 was finished.

**What the first reader found on 1335.** We treat any line-start `#else` or `#endif` with trailing text as one malformed directive over the whole line, and report nothing when it sits in a dead branch. By lex.fsl, FCS's answer depends on whether an `#if` is open and whether the code is live. In dead code this gives wrong verdicts both ways, which is worse than the missing tokens the issue describes. Root cause: crates/cst/src/directives/line.rs::recognise_directive returns one state-blind error over the whole line for trailing text, and crates/cst/src/directives/driver.rs::DriverCore::handle_directive_result applies the directive to the stack regardless. FCS has three outcomes. With no `#if` open, the keyword alone is an error and lexing goes on after it. With a frame open, the rest of the line is FS1171 and lexing resumes live. In dead code, a glued spelling isn't a directive at all. The issue's `FCS lexes on after it` holds only with no `#if` open. With one open, FCS swallows the rest of the line too and reports FS1171, and even `#else junk` leaves lexing live. After an error in nested dead code FCS forgets the nesting depth, because it was a parameter of the skip rule: only the frames on its own stack remain. fslex takes the longest match, and its word rule excludes spaces but not tabs. So in dead code `#endif!` and `#endif<TAB>X` are text, while an `#endif!` indented by spaces, and `#endif X`, are directives. The driver's reference walk (`active_mask`) must follow the same rules. If the grid shows the resume-live case is too much, report the error and spans exactly and leave the tokens after it as a stated non-claim. Skip the issue's last clause: `parser_diff_glued_ident_suffix_grid` is only on PR 1343.
- crates/cst/src/directives/line.rs:428 `kind: DirectiveErrorKind::UnexpectedTokensAfterDirective` over the whole line, whatever the state
- crates/cst/src/directives/driver.rs `handle_directive_result`: `if let Some(e) = body_err && parent_active` drops the error in a nested dead branch, and `apply_directive` still pops the frame
- fsharp src/Compiler/lex.fsl `ifdefSkip`: `[^ ' ' '\n' '\r' ]+` is a longer match than `#endif` on `#endif!`, so a glued one in dead code is plain text
- fsharp src/Compiler/lex.fsl `endline`: `[^'\r' '\n']+` reports `pplexExpectedSingleLineComment` (FS1171), then `token args skip lexbuf`, which resumes live lexing

## 6. A mid-line #line is a directive and a late #! is an error

Issue: [1322](https://github.com/WoofWare/borzoi/issues/1322). Size M. Value: wrong answer contrived.

**Claim.** In active code, a `#!` that isn't the first character of the file (after an optional byte-order mark) is still a comment to the end of its line, and is also reported as an error over `#!` and the operator characters that follow. A mid-line `#line N` or `# N`, with an optional quoted file name, that matches FCS's rule through its newline is consumed as a line directive with no diagnostic. Inputs covered: those two lexemes at file start, line start, after indentation, after a token with a space, and glued to a token that isn't an identifier. A `#` glued to an identifier belongs to the identifier.

**First test.** Pure Rust, beside mid_line_warn_directive_takes_the_line_and_errs in crates/cst/src/directives/driver.rs. (1) `lex_with_symbols("let x = foo #!\n")` yields no error today and should yield one over 12..14; FCS reports `#! may only appear as the first line at the start of a file.` (2) "let x = f foo # 1\n" yields `Hash` and `Int` today and should yield nothing after `foo` but the newline, with one line directive recorded. Both FCS answers are read from lex.fsl and agree with the issue. Then an FCS grid (parser_diff_hash_line_position_grid.rs) of lexeme by position, on tokens, verdict and diagnostic spans.

**Files.** `crates/cst/src/directives/driver.rs`, `crates/cst/src/directives/line.rs`, `crates/cst/src/lexer/mod.rs`, `crates/cst/src/parser/decls.rs`, `crates/cst/tests/all/token_table_reference.rs`, `crates/cst/tests/all/parser_diff_module_structure.rs`, `crates/cst/tests/all/parser_diff_hash_line_position_grid.rs`, `crates/cst/tests/all/main.rs`, `crates/oracle-harness/src/hostile/boundaries.tsv`, `docs/fcs-divergences.md`

**Suites.** borzoi-cst, borzoi-sema, borzoi

**Note.** Model the shebang error on PreprocError::WarnDirectiveNotFirst: errors other than lexer errors already reach Parse::errors and the LSP. The rule needs a real newline, so `x # 1` at end of file still lexes Hash Int; line_directive_tail already enforces that.

If 1059 was finished, `foo#` is one token and every Hash token starts an FCS lexeme, so no ident_end guard is needed. If 1059 was skipped, reuse ident_end. The driver's test-only references (active_mask, collect_line_directives_reference) need the same mid-line rule or their property tests fail. The new grid needs a boundaries.tsv row that isn't `pending`.

**What the first reader found on 1322.** `#!` still lexes as a line comment at any position, and a `#line` or `# <digits>` directive is recognised only at a line start. So we accept a mid-line `#!` that FCS rejects, and emit `Hash` `Int` where FCS consumes a directive. Root cause: crates/cst/src/directives/driver.rs::DriverCore::step: its mid-line `Hash` branch knows only warn directives, and nothing checks the position of a `LineComment` that starts with `#!`, which crates/cst/src/lexer/mod.rs::Token::LineComment folds in unconditionally. Model the shebang error on `PreprocError::WarnDirectiveNotFirst`: errors other than lexer errors already reach `Parse::errors` and the LSP. The rule needs a real newline, so `x # 1` at end of file still lexes `Hash` `Int`; `line_directive_tail` already enforces that. Reuse the `ident_end` guard, since FCS reads `foo#` as one lexeme. The driver's test-only reference (`active_mask`, and `collect_line_directives_reference`) needs the same mid-line rule or its property tests fail. Leave out the issue's last clause: `parser_diff_glued_ident_suffix_grid` exists only on PR 1343 (issue 1059), not on main. That PR also edits driver.rs, so expect a conflict there.
- crates/cst/src/lexer/mod.rs:218 `#[regex(r"#![^\n\r]*", allow_greedy = true)]` on `LineComment`
- crates/cst/src/directives/driver.rs:674 only `recognise_warn_directive_mid_line` is tried on a mid-line `Token::Hash`
- crates/cst/src/directives/line.rs:587 `pub fn recognise_warn_directive_mid_line` has no `#line` counterpart
- docs/fcs-divergences.md:58 `Shebang #! accepted anywhere`
- fsharp src/Compiler/lex.fsl `"#!" op_char*` calls `shouldStartFile`; the `('#' anywhite* | "#line" anywhite+ ) digit+ …  newline` rule has no `shouldStartLine` check

## 7. A lone ~ is FCS's reserved token and reports FS3563

Issue: [1321](https://github.com/WoofWare/borzoi/issues/1321). Size S. Value: test gap.

**Claim.** A `~` that is a whole operator run lexes as FCS's `Reserved` token, and the parser reports `This is not a valid identifier` over exactly that character. Inputs covered: every run of one to three characters over the operator sweep's alphabet with `~` added, in the sweep's two contexts.

**First test.** Add '~' to OPERATOR_RUN_ALPHABET in crates/cst/tests/all/lexer_diff.rs and run lexer_diff::diff_every_short_operator_run. The smallest failing source is "let x = a~b\n": the harness names the middle token `PrefixOperator`, FCS names it `Reserved` (read from lex.fsl and ServiceLexing.fs, and stated in the issue). Then a pure Rust parser test that `let x = foo~` has the FS3563 message at 11..12.

**Files.** `crates/cst/tests/all/common/mod.rs`, `crates/cst/tests/all/lexer_diff.rs`, `crates/cst/src/parser/mod.rs`, `crates/cst/src/parser/tests/reserved_idents.rs`

**Suites.** borzoi-cst, borzoi

**Note.** In expression position FS3563 is FCS's only error (the prefix-operator manifest shows it alone for `~ p`). We may already report a generic error at the same character, so check for a duplicate before adding one. The recovered tree isn't part of this claim. The wider alphabet grows the sweep from 2,220 to 2,926 sources and may show unrelated divergences on runs that mix `~` with others: pin those rather than fix them here.

**What the first reader found on 1321.** Our lexer already gives a lone `~` its own token, `Token::Tilde`, which nothing in the parser reads, and the prefix-operator manifest shows both sides rejecting it. What is left is that the test harness spells that token `PrefixOperator`, FCS's name for a different token, the operator-run sweep leaves `~` out, and nothing in the parser gives it FCS's FS3563 message. Root cause: crates/cst/tests/all/common/mod.rs::rust_kind_name gives `Token::Tilde` the kind of a longer `~` operator, so a sweep that did include it would report a divergence the lexer doesn't have. crates/cst/src/parser/mod.rs::lexical_diagnostics has no entry for the token, so any error at it is only the parser's generic one. FCS's grammar has an `atomicExpr: RESERVED` production, so in expression position FS3563 is its only error (the manifest shows FS3563 alone for `~ p`). We may already report a generic error at the same character, so check for a duplicate before adding one; I couldn't see our current message without running it. The recovered tree isn't part of this claim. Widening the alphabet from 10 to 11 characters grows the sweep from 2,220 to 2,926 sources, and may show unrelated divergences on runs that mix `~` with others: pin those rather than fix them here. The issue's other clause needs `parser_diff_glued_ident_suffix_grid`, which is only on PR 1343.
- crates/cst/src/lexer/mod.rs:663 `#[token("~")] Tilde`
- crates/cst/tests/all/common/mod.rs:1100 `Tilde => "PrefixOperator"`
- crates/cst/tests/all/lexer_diff.rs:311 `OPERATOR_RUN_ALPHABET` has no `~`, and the doc above it doesn't mention leaving it out
- crates/cst/tests/manifests/prefix_operator_grid.txt:1132 `"f~ p" both-reject(FS3563)`
- fsharp src/Compiler/lex.fsl `| "~"` reports `lexInvalidIdentifier` and returns `RESERVED`; ServiceLexing.fs:1531 `RESERVED -> FSharpTokenKind.Reserved`
