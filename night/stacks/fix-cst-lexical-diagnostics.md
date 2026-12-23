# Fix what the review found in `cst-lexical-diagnostics`

Stack `fix-cst-lexical-diagnostics`. Branch: `claude/night/fix-cst-lexical-diagnostics`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/cst-lexical-diagnostics.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/cst-lexical-diagnostics` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/cst-lexical-diagnostics
    git switch -c claude/night/fix-cst-lexical-diagnostics FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of cst-lexical-diagnostics`, so the coordinator knows you have finished.

## 1. The mid-line `# N` recogniser makes lexing quadratic in the number of `#` tokens on a line

R2: wrong on contrived input. In `bbe66da6c`, at `crates/cst/src/directives/line.rs:625`.

**What goes wrong.** A one-line file `"# ".repeat(1_000_000)` (2 MB), or any long line holding many `#` tokens. For every active `Token::Hash`, `DriverCore::step` calls `recognise_line_directive_mid_line`, which first scans from that `#` to the end of the line and only then looks for `line` or a digit. That is about 10^12 byte steps, so minutes, where FCS's rule stops at the first character that doesn't match. Before this commit the same input lexed in linear time, because the warn-directive recogniser tried at the same point checks its prefix before scanning. The crate already treats this shape as a defect for operator runs.

**Evidence.** line.rs:620-628: after checking `bytes[hash] == b'#'`, the function computes `line_end = bytes[hash..].iter().position(|&b| b == b'\n' || b == b'\r')` before any test of what follows the `#`. driver.rs (step): `if matches!(tok, Ok(Token::Hash)) && let Some(r) = recognise_line_directive_mid_line(self.source, start)` runs for every `#` token. The sibling `recognise_warn_directive_mid_line` (line.rs, about line 594) says: "The prefix first: the line-end scan is paid only by a directive, which then takes the line, so no byte is scanned twice." lexer/tests.rs has `a_long_run_of_ignored_operator_characters_lexes_in_linear_time`: "Rescanned, the 2 MB here take minutes". Found by reading; I did not time it.

**Suggested fix.** Delete the up-front `line_end` scan. Match `line` plus white space, or white space, then digits, then the optional file name, stopping at the first byte that doesn't fit, with `\n` or `\r` ending the match. Moving the scan below the digit check is not enough, because `# 1 x` repeated on one line would still be quadratic. Adding `# ` to the units of the existing linear-time test, run through `lex_with_symbols`, would pin it.

**Second reader.** Confirmed by reading. In DriverCore::step, every active Token::Hash that isn't a warn directive calls recognise_line_directive_mid_line. That function computes line_end by scanning from the `#` to the next line break before it looks at what follows. Only the first `#` of the file goes through recognise_directive instead. For `"# ".repeat(1_000_000)` that is about 10^6 scans averaging 1 MB, so about 10^12 byte steps. There is no cache and no early exit. The only other call on that path, the warn-directive recogniser, tests its prefix first, so the base was linear on this input. FCS's rule is a DFA that stops at the first byte that doesn't match. The crate has a test, a_long_run_of_ignored_operator_characters_lexes_in_linear_time, that treats this shape as a defect. The input is contrived, so R2 is right. I did not time it; lexing that string once would give the actual cost.

## 2. Below 10.0, a nested module's range starts at a /// block that FCS has already detached from it

R2: wrong on contrived input. In `6b6c2e854`, at `crates/cst/src/parser/warn_directives.rs:264-292 (submodule_ranges)`.

**What goes wrong.** At LangVersion 9.0:

module M
/// doc
// c
#nowarn "46"
/// more
module N =
    let x = 1
let break = 2

FCS closes the first /// block at `// c` when it reaches `/// more`, so N's doc, and N's range, start at `/// more` on line 5. The #nowarn on line 4 is therefore top-level and hides FS0046, and FCS reports no error or warning. We walk back over all the trivia and take the earliest `///`, so the range starts at `/// doc` and holds the #nowarn. We then report FS0236 at the directive and FS0046 at `break`. The FS0236 is new with this commit: before it, the range started at the `module` token. The same happens with `////` or `(* *)` in place of `// c`, and in signature files.

**Evidence.** submodule_ranges walks `successors(first.prev_token(), ..).take_while(trivia or empty).filter(is_doc_comment).last()`. Its doc comment claims the range starts at "the first `///` line among the trivia ... whatever else (blank lines, other comments, directives) lies among them".

In FCS, lex.fsl's `//`, `////` and `*)` rules call XmlDocStore.AddGrabPointDelayed. XmlDocCollector.AddXmlDocLine (XmlDoc.fs) says `match delayedGrabPoint with ... | ValueSome pos -> x.AddGrabPoint(pos) // Commit delayed grab point`, which resets currentGrabPointCommentsCount to 0, so the later `///` starts a new block. pars.fsy's NestedModule range is `unionRangeWithXmlDoc xmlDoc`, over that last block only.

The fixtures in nowarn_scopes_hide_warnings_as_fcs_does have `/// doc`, `// c`, `#nowarn`, `module` and `/// doc`, `#nowarn`, `/// more`, `module`, but never an ordinary comment between two `///` lines.

**Suggested fix.** In the backward walk, stop at the first ordinary comment (`//`, `////` or a block comment) met after a `///` has been seen. Correct the doc comment and add this source to the fixture list.

**Second reader.** I traced both sides and could not break it.

FCS: `// c` calls AddGrabPointDelayed while one doc line is pending. The #nowarn rule runs with skip=true, so no token reaches LexFilter and no grab point is added. AddXmlDocLine for `/// more` then commits the delayed point and resets the count to 0. The grab at `module` therefore covers only `/// more`. pars.fsy's NestedModule range is unionRangeWithXmlDoc of that block, so it starts on line 5. The #nowarn on line 4 is top-level, its open scope hides FS0046 on line 8, and no FS0236 is raised.

Ours: submodule_ranges walks back over all trivia (WARN_DIRECTIVE and LINE_COMMENT are both trivia) and takes the last, i.e. earliest, `///`. The range starts at `/// doc` and contains the directive. We report FS0236 and drop the command, so FS0046 is shown. This breaks the commit's claim for every language version and its statement that ranges start where FCS's do.

No guard prevents it, and no fixture has an ordinary comment between two `///` lines. The input is contrived, so R2 is right. I read this from source and did not run it; adding the source to nowarn_scopes_hide_warnings_as_fcs_does would confirm it.

## 3. Hiding warnings breaks the two-endpoint proof in diagnostics_are_invariant_over

R2: wrong on contrived input. In `6b6c2e854`, at `crates/cst/src/parser/mod.rs:597-667 (diagnostics_are_invariant_over, same_recovery_diagnostics); same argument at crates/cst/src/language_version.rs:60-67`.

**What goes wrong.** module M
#nowarn "203"
#nowarn "236"
#nowarn "FS46"
module N =
#warnon "46"
    let break = 1

- At 8.0 and below, "FS46" is only an FS0203 warning, hidden by line 2, so FS0046 at `break` is shown.
- At 9.0, FS46 is read as 46, and the #warnon inside N is ignored (its FS0236 is hidden by line 3), so FS0046 is hidden and there are no warnings.
- From 10.0, the #warnon closes the scope at line 6, so FS0046 is shown again.

The parses at 4.6 (or 8.0) and at preview therefore report the same recovery diagnostics, and the function answers true for the range, although 9.0 reports a different set. It should answer false. Before this commit the visible FS0203 and FS0236 made the two ends differ. No user-visible answer is wrong today, because the one consumer, SyntaxRecovery, reads errors only.

**Evidence.** The function parses at the two ends and returns true if `same_recovery_diagnostics(&lo, &hi)` holds and neither parse has the shape flag. That comparison includes `recovery_warnings()`. Its doc says "Two points suffice for the diagnostics because every version gate is a monotone threshold".

This commit adds `warn_scopes.shown(warnings)` in parse_tree (line 921). The scopes depend on two thresholds that act in opposite directions: 9.0 (`FS` prefix accepted, warning_number) and 10.0 (commands in nested modules honoured, warn_directive_diagnostics).

shape_sensitivity::unset_diagnostics_flag_proves_version_invariance asserts that a true verdict proves the warnings identical at every version. Its snippet() generator writes no warn directive, so it cannot see this.

**Suggested fix.** Narrow the claim to the tree and the recovery errors: drop recovery_warnings from same_recovery_diagnostics, its docs, and the matching comparisons in shape_sensitivity and version_dependence_census. Errors are never suppressed, so the threshold argument still holds for them, and SyntaxRecovery::of says "Warnings are not errors and are not read".

**Second reader.** The trace checks out.

- 4.6 to 8.0: "FS46" gives only FS0203 on line 4, hidden by the 203 scope opened on line 2. The #warnon inside N gives FS0236 on line 6, hidden by the 236 scope from line 3. FS0046 on line 7 is shown.
- 9.0: FS46 is read as 46 and opens a scope on line 4. The nested #warnon is still ignored, with its FS0236 hidden, so FS0046 is hidden.
- 10.0 and later: the #warnon closes the scope as Off{4,6}. Line 7 is outside it, so FS0046 is shown.

The two ends report the same recovery errors and warnings. Nothing in the source sets the shape flag, so diagnostics_are_invariant_over returns true for MIN..=MAX although 9.0 differs. That contradicts its documented contract, the monotone-threshold argument there and on LanguageVersion::MAX, and the property in shape_sensitivity, which explicitly compares recovery_warnings.

The only product consumer, SyntaxRecovery::of_guessed_version, goes on to read errors only, so no user-visible answer is wrong today. The public function's verdict is still false on contrived input. Running the function on this source would confirm it.

## 4. The claim says FS3563 is reported in every glued-suffix grid context, but that grid never compares FS3563

R3: a test checks less than it claims. In `eb577ca72`, at `crates/cst/tests/all/parser_diff_glued_ident_suffix_grid.rs:250`.

**What goes wrong.** The commit message claims FS3563 over exactly the `~` for "a lone `~` after an identifier with a glued suffix, in each of the glued-suffix grid's contexts", and lists the grid as its test. Take `let foo!~ = 1`, `type T = foo!~` or `let x = seq { foo!~ }`. If `lone_tilde_diagnostics` reported nothing there, or used the wrong span, the grid would still pass: FS1141 already makes both sides reject, and no check looks at FS3563. The new FS3563 sweep covers only `let x = a{r}b` and `let x = [a{r}]`, so the pattern, type, after-dot, argument and computation-expression contexts have no FS3563 check.

**Evidence.** `grade()` compares the raw token stream, the reject verdict, FS1141 (line 250) and FS0046 (line 257). It compares the tree only when FCS's errors are all FS1141, which is never so when FS3563 is present. The module docs' list of what each cell is held to doesn't mention FS3563. The message's own mutation check says that without the scan "both FS3563 tests fail", meaning the sweep and the unit test, not the grid.

**Suggested fix.** Narrow the claim: say the grid holds only the lexing of `~` as `Reserved` in those contexts, and that FS3563 is held to FCS over the operator-run sweep's two contexts.

**Second reader.** The report is accurate. `grade()` compares raw tokens, the reject verdict, FS1141, FS0046, and the tree only when FCS's errors are all FS1141. Nothing in the file mentions FS3563 or its message. In `foo!~` cells FS1141 already makes both sides reject, so a missing or misplaced FS3563 would pass. The commit's claim has two halves, the `Reserved` token and FS3563 over exactly that character, and its "Inputs covered" applies both to the glued-suffix grid's contexts. The only committed FS3563 checks are the sweep (`let x = a{r}b`, `let x = [a{r}]`) and one unit test on `let x = foo~`. In mitigation, the behaviour is very probably right: `lone_tilde_diagnostics` maps every Tilde in the raw table with no regard to context, and the grid does pin that token's kind and span. The message also says an independent review checked patterns and types by hand. So this is a gap between claim and test, not a wrong answer. Narrowing the claim or adding an FS3563 comparison to `grade()` would settle it.

## 5. The recovery oracle silently drops a mid-line line directive, so it maps FCS's error lines wrongly

R3: a test checks less than it claims. In `bbe66da6c`, at `crates/cst/tests/all/common/recovery.rs:482`.

**What goes wrong.** Grade `let a = (1) # 10\nlet b =\nlet c = 3\n` with `assert_recovered_trees_agree`. The parse now holds a `HASH_LINE` token at the mid-line `#`, and FCS reports its later errors with that directive applied (physical line 3 becomes line 11). `line_directives` looks at the token but calls `recognise_directive(source, at)`, which returns `None` for any offset not at a line start, so the directive is dropped. `physical_shifts` then finds no physical line for the reported one, and `fcs_error_spans` loses the error or puts it on the wrong line. The damage region the comparison depends on is therefore wrong. No corpus file I found has such a directive, so no gate is wrong today.

**Evidence.** recovery.rs:471-490: documented as "Each active `#line` directive in `parse`", it filters tokens to `SyntaxKind::HASH_LINE`, then `let Some(Ok(recognised)) = recognise_directive(source, at) else { return None; };`. line.rs, `recognise_directive`: `if line_start > 0 { let prev = ...; if prev != Some(b'\n') && prev != Some(b'\r') { return None; } }`. driver.rs now emits a `HashLine` marker starting at the mid-line `#` (`record_line_directive` with `r.range`, which is `hash..line_end`). Before this commit every `HASH_LINE` token began at a line start, so the call always succeeded.

**Suggested fix.** In `line_directives`, fall back to `borzoi_cst::directives::line::recognise_line_directive_mid_line(source, at)` when `recognise_directive` returns `None`, and panic if both do, since a `HASH_LINE` token that neither recognises is a harness bug.

**Second reader.** Confirmed by reading. record_line_directive emits a HashLine marker over hash..line_end, so the tree holds a HASH_LINE token that starts mid-line. line_directives in recovery.rs passes that offset to recognise_directive, which returns None unless the previous byte is \n or \r, so the filter_map drops the directive without a message. In the scenario FCS maps physical line 3 to 10 + 3 - 1 - 1 = 11. With no directives, physical_shifts has only the identity segment, and line 11 is past the 4-line file, so FCS's error is lost. With a smaller target number the damage would land on a wrong line of the file. Our own parse errors are still added to the damage, which can mask the loss in some cases, but fcs_error_spans is wrong against its own doc comment ("Each active `#line` directive"). Before this commit every HASH_LINE token began at a line start. No existing test fails today, so this is a latent harness defect and R3 is right.

## 6. The LSP's name-rendering oracle now accepts a bare name ending in ! or #, which F# rejects

R3: a test checks less than it claims. In `7de894e35`, at `crates/lsp/tests/all/fsharp_name_lexes_back.rs:35-57 (lexes_as_one_identifier)`.

**What goes wrong.** Suppose format_fsharp_name regressed to leave a trailing `!` unquoted, rendering the metadata name `a!` as bare `a!`. F# rejects that spelling with FS1141. Before this commit `a!` lexed as Ident("a") then Op("!"), so a_generated_name_round_trips failed on it. Now it lexes as the single token Ident("a!"), whose text equals the name, so the oracle passes it. The renderer is correct today (is_writable_bare allows only ASCII letters, digits, `_` and `'`), so only the test has weakened.

**Evidence.** lexes_as_one_identifier returns `Token::Ident(text) => Some((*text).to_string())` for any single Ident token. The generator's alphabet includes '!' (line 111), so names of this shape are drawn. The module doc says a rendered name must "lex back as exactly that one identifier" and that the lexer "already decides what F# reads as an identifier". This commit changes Token::Ident's regex to end in `[!#]?` and moves the rejection to the parser's ident_suffix_diagnostics, which this test never runs. The commit's file list has nothing under crates/lsp.

**Suggested fix.** In lexes_as_one_identifier, return None for a Token::Ident whose text ends in `!` or `#`, and assert that bare `a!` and `a#` give None.

**Second reader.** At the head, Token::Ident's regex ends in `[!#]?`, so raw `lex("a!")` gives one Ident("a!"). lexes_as_one_identifier returns the text of any single Ident and never runs ident_suffix_diagnostics, so it accepts a spelling F# rejects with FS1141. Before the commit this lexed as two tokens and gave None.

I looked for another guard and found none. The generator draws '!', but the oracle now passes such names. The bare-word property uses only [a-z_]. The display_member tests in crates/assembly have no name containing `!`.

The weakening is narrow. A renderer that left `!` bare in any position would still fail on names like `a!a`; only a regression confined to a single trailing `!` escapes. `#` is not in the generator's alphabet at all. The renderer is correct today, so this is purely a test checking less than its module doc claims, which is R3.

## 7. The #else/#endif grid still leaves out `~`, citing #1321, which this commit resolves

R4: tidiness. In `eb577ca72`, at `crates/cst/tests/all/parser_diff_ifdef.rs:127`.

**What goes wrong.** `diff_else_endif_with_trailing_text_grid` crosses the directive keywords with every operator character except `~`. Its doc comment gives the reason: the harness names that token otherwise (#1321). This commit makes `rust_kind_name` name `Token::Tilde` `Reserved`, FCS's own name, so the reason is false at this head. Cells such as `#else~` and `#endif~` stay ungraded, on the authority of an issue this commit closes. The commit deleted the matching exclusions in lexer_diff.rs and parser_diff_glued_ident_suffix_grid.rs but missed this one, which 2c73186fd (#1335) added earlier in the same stack.

**Evidence.** parser_diff_ifdef.rs:127-128: "each operator character but `~`, whose token the harness names otherwise (#1321)". `FOLLOWING` at line 177 lists every op_char except "~". common/mod.rs:1134 is now `Tilde => "Reserved"`. `git show --stat eb577ca72` doesn't list parser_diff_ifdef.rs.

**Suggested fix.** Add "~" to that grid's `FOLLOWING`, delete the clause about #1321 from the doc comment, and run the test.

**Second reader.** I could not refute this. At the head, parser_diff_ifdef.rs:127-128 still says `~` is left out because "the harness names [it] otherwise (#1321)", and FOLLOWING has every op_char except `~`. The same head has `Tilde => "Reserved"` in common/mod.rs, which is the name FCS gives (lex.fsl `"~"` returns RESERVED), so the stated reason is false. The grid compares tokens through that same `rust_kind_name`, so nothing else justifies the exclusion. 2c73186fd's message leaves `~` outside its claim only because the token's name "is #1321's". The stack notes say of the glued-suffix grid that each later ticket should delete its own exclusion. eb577ca72 does not touch this file. No wrong product answer follows, and the exclusion is stated openly, so R4 is right. I did not run the `~` cells, so whether they all pass once added needs a run of the test.

## 8. New comment says `~` can't extend a `!` into a longer operator, but it can

R4: tidiness. In `eb577ca72`, at `crates/cst/tests/all/parser_diff_glued_ident_suffix_grid.rs:113`.

**What goes wrong.** The grid includes the spaced suffix ` !` followed by `~`, giving `let x = foo !~`. Both FCS and our lexer read `!~` there as one prefix operator, just as they read `!-` or `!+`. The comment on `FOLLOWING` now says each op_char "but `~` can extend a `!` into a longer operator". With a glued suffix (`foo!~`) the `!` belongs to the identifier, so no character extends it. `~` is not an exception in either case.

**Evidence.** lex.fsl: `ignored_op_char* ('!' | '~' ) op_char* { ... PREFIX_OP }`, and `op_char` (line 238) includes '~'. `Token::Op`'s regex in lexer/mod.rs:749 matches `!~`. prefix_operator_grid.txt:102 has `"!~ p" agree: PrefixApp { op: "!~", ... }`. The old comment said "every `op_char` of `lex.fsl` but `~` (each can extend a `!` ...)"; the edit moved the exception onto the wrong clause.

**Suggested fix.** Drop "but `~`": "every `op_char` of `lex.fsl` (each can extend a spaced `!` into a longer operator)".

**Second reader.** The comment is false. In lex.fsl, `op_char` (line 238) includes `~`, and line 989 is `ignored_op_char* ('!' | '~') op_char*` giving PREFIX_OP, so ` !~` is one operator by longest match. Our `Token::Op` regex also takes `~` after `!`. prefix_operator_grid.txt:99-103 pins `!~ p` as agreeing with FCS on a single `!~` operator. The grid's spaced suffix ` !` followed by `~` produces exactly this. After a glued suffix the `!` belongs to the identifier, so no character extends it and `~` is no exception there either. This commit introduced the wording when it moved the exception. It is only a comment, so R4.

## 9. The commit message ends with an unfilled `Suites: SUITES` placeholder and overstates the sweep result

R4: tidiness. In `eb577ca72`, at `crates/cst/tests/all/lexer_diff.rs:369`.

**What goes wrong.** The last line of the message is literally `Suites: SUITES`, so it doesn't say which suites ran or passed. The brief requires the results, or a plain statement that something wasn't run. The message also says "all 3,768 sources agree with FCS". The sweep pins two of those sources as divergent and fails if either starts to agree, so a passing run means 3,766 agree.

**Evidence.** `git log -1 --format=%B eb577ca72` ends with `Suites: SUITES`. lexer_diff.rs:369: `let known = ["let x = [a>|]\n", "let x = [a!>|]\n"];`, with the comment "Each must still diverge". Both are among the 3,768 sources (12 + 144 + 1,728 runs, in two contexts).

**Suggested fix.** Amend the message: replace `SUITES` with the suites run and their results, or say they weren't run. Change the count to "all but the two pinned `>|]` sources agree".

**Second reader.** Both parts check out. The message of eb577ca72 ends with the literal line `Suites: SUITES`, and the brief requires which test groups ran and their results, or a plain statement that something wasn't run. The individual tests are described above that line, but the suites the ticket lists (borzoi-cst, borzoi) have no recorded result. The message also says "all 3,768 sources agree with FCS". The alphabet has 12 characters, so there are (12+144+1728)*2 = 3,768 sources, and these include the two pinned in `known` (`let x = [a>|]` and `let x = [a!>|]`). The test fails if either of those starts to agree, so a passing run means 3,766 agree and 2 diverge. Five earlier commits in the stack carry the same unfilled placeholder: bbe66da6c, 2c73186fd, 227a2824d, 7b950fb7b and 7de894e35.

## 10. The lexer's doc comment still says a late `#!` is accepted

R4: tidiness. In `bbe66da6c`, at `crates/cst/src/lexer/mod.rs:216`.

**What goes wrong.** A reader of `Token::LineComment` is told that borzoi doesn't restrict shebangs to the start of the file and that accepting one elsewhere is harmless. Since this commit the driver reports `PreprocError::ShebangNotFirst` for exactly those, and it reaches `Parse::errors` and the LSP. The commit removed the same statement from decls.rs, parser_diff_module_structure.rs and docs/fcs-divergences.md but missed this one, though the ticket lists lexer/mod.rs among the files to edit.

**Evidence.** lexer/mod.rs:216-221 at the head: "The F# compiler restricts shebangs to the first line of a file; we don't — out-of-position `#!` isn't valid F# code anyway, so accepting it as a comment is harmless and avoids a positional anchor Logos can't express." driver.rs, `step`: pushes `Err(PreprocError::ShebangNotFirst { .. })` when `text.starts_with("#!") && start != file_start(self.source)`.

**Suggested fix.** Replace the last sentence with one saying that the token is a comment at any position, and that the directive driver reports the error when it isn't at the file's start.

**Second reader.** Confirmed. lexer/mod.rs still says that the F# compiler restricts shebangs to the first line, "we don't", and that accepting one elsewhere is harmless. The driver now reports PreprocError::ShebangNotFirst for any `#!` comment that isn't at file_start, and it reaches Parse::errors. It is still true that the raw token is a comment at any position, but the statement that borzoi doesn't restrict it is out of date. The commit removed the same statement from decls.rs, the module-structure test and docs/fcs-divergences.md. The ticket lists lexer/mod.rs among its files, and the commit doesn't touch it. This is a comment only, so R4.

## 11. Comments say no source can use a `__token_*` word, but FCS's grammar accepts some, and we report an error on those

R4: tidiness. In `227a2824d`, at `crates/cst/src/parser/tests/reserved_idents.rs:225`.

**What goes wrong.** `let f () = () __token_OBLOCKSEP 1`. FCS lexes the word as `OBLOCKSEP`, which its grammar takes as a sequential-expression separator, so by the grammar this is `(); 1` and is accepted (read from pars.fsy, not run). We report "'__token_OBLOCKSEP' is the compiler's own offside token and cannot be used in source". The commit message admits this case but calls it "a stated decline". An error in `Parse::errors`, which the LSP publishes, is an answer rather than a decline. The code comments deny that the case exists, so the known divergence is recorded only in the commit message.

**Evidence.** reserved_idents.rs:225: "FCS's `__token_*` words are its offside tokens, which no source can use: every use is a parse error over the word". parser/mod.rs:1388-1391: "No source can use one where the grammar takes that token in a way we model". pars.fsy:7204-7205: `seps: | OBLOCKSEP { None }`. pars.fsy:4170-4171: `sequentialExpr: | declExpr seps sequentialExpr`. LexHelpers.fs:371: `FSHARP, "__token_OBLOCKSEP", OBLOCKSEP`. docs/fcs-divergences.md has no entry for it.

**Suggested fix.** Reword the two comments to say that FCS's grammar accepts a few uses and we reject them all on purpose, and add one line saying so to docs/fcs-divergences.md. No code change.

**Second reader.** The comments are inaccurate. The keyword table lexes `__token_OBLOCKSEP` to OBLOCKSEP, and pars.fsy has `seps: OBLOCKSEP` and `sequentialExpr: declExpr seps sequentialExpr`. LexFilter only inserts OBLOCKSEP; I found no rule there that rejects one from source. So by the grammar `() __token_OBLOCKSEP 1` is accepted. The test comment says "no source can use" these words, and parser/mod.rs says none can be used "in a way we model", though we do model sequential separators. The commit message itself allows for programs FCS accepts. The ticket rules the behaviour a stated decline, so reporting the error is not a defect and no code change is owed. Only the comments are wrong, plus the missing entry in docs/fcs-divergences.md, whose introduction says it covers divergences called out in commit messages. FCS's acceptance is read from the grammar, not run; an `fcs-dump ast` of that line would settle it.

## 12. All three commit messages end with an unfilled `Suites: SUITES`, and one gives the wrong cell count

R4: tidiness. In `227a2824d,`, at `commit messages (last line of each); crates/cst/tests/all/parser_diff_hash_line_position_grid.rs:32`.

**What goes wrong.** Each message is meant to become a pull request's record of what was run. The brief requires "which test groups you ran and their results" and to "say plainly if something wasn't run". A template word stands where the results belong, so a reader can't tell whether the borzoi-cst, borzoi-sema, borzoi-print or LSP suites passed on these commits. Separately, bbe66da6c says its new grid has 70 cells; it has 80.

**Evidence.** `git log -1 --format=%B` on each of the three shows the literal line `Suites: SUITES`; the bottom commit of the stack, 6b6c2e854, has a real sentence there. In the grid file, `LEXEMES` has 10 entries and `POSITIONS` has 8, including the byte-order-mark position the message says was added after review, and the test crosses them all.

**Suggested fix.** Replace the placeholder in each message with the suites actually run and their results, or say that they weren't run, and change 70 to 80 in bbe66da6c.

**Second reader.** Confirmed with git log. bbe66da6c, 227a2824d and 2c73186fd each end with the literal line `Suites: SUITES`, while 6b6c2e854 has a real account of what was run. The brief requires the commit body to give the test groups run and their results, and to say plainly if something wasn't run. The grid file has 10 LEXEMES and 8 POSITIONS, crossed in full with no filter, so 80 cells, where bbe66da6c says 70. The same placeholder is also in 7de894e35, 7b950fb7b and eb577ca72, so the fix should cover all six commits. No code is affected, so R4.

## 13. Commit messages end with an unfilled placeholder, "Suites: SUITES"

R4: tidiness. In `7de894e35`, at `commit messages of 7de894e35 and 7b950fb7b (last line)`.

**What goes wrong.** A reader of either message cannot tell which suites ran or whether they passed. The stack asks for borzoi-cst, borzoi-sema and borzoi on both tickets, and the brief says to state which test groups ran, their results, and plainly anything that wasn't run. 6b6c2e854 does this properly.

**Evidence.** `git log -1 --format=%B` on both commits ends with the literal line `Suites: SUITES`. The four later commits on the branch have the same line.

**Suggested fix.** Replace the placeholder with the suites actually run and their results, or say that they were not run.

**Second reader.** `git log -1 --format=%B` on 7de894e35 and 7b950fb7b both end with the literal line `Suites: SUITES`, and the four later commits have it too. The brief requires the body to say which test groups were run and their results, and to say plainly if something wasn't run. The Tests sections describe the tests added and the mutation checks, but not whether the listed suites ran or passed. 6b6c2e854 does state this. It is hygiene only, so R4.

