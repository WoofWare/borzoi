# Fix what the review found in `tooling-harness-hostile`

Stack `fix-tooling-harness-hostile`. Branch: `claude/night/fix-tooling-harness-hostile`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/tooling-harness-hostile.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/tooling-harness-hostile` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/tooling-harness-hostile
    git switch -c claude/night/fix-tooling-harness-hostile FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of tooling-harness-hostile`, so the coordinator knows you have finished.

## 1. driver_source records "all hold" on a mid-line `#line` that FCS reads as a directive and the driver doesn't (#1322)

R3: a test checks less than it claims. In `bc71bca11`, at `crates/cst/src/directives/driver.rs:2891`.

**What goes wrong.** Fixed text `a = 1\n` under the alphabet's fourth line-directive mutation gives `a = 1\n(* c *) #line 1 "Other.fs"\nmodule HostileAfterLateLine = ...`. FCS consumes `#line 1 "Other.fs"\n` as HASH_LINE, because its rule is a token rule with no start-of-line check. The driver lexes `#`, `line`, `1` and a string, and stores no line directive. `reference_reads` returns true for this text (balanced `(*`, two quotes). `check_line_directives_match_reference` and `check_full_trivia_directive_spans_match_reference` then assert that no directive exists, since the reference also looks for `#line` only at line starts. The census counts the text as "all hold". The wrong answer is therefore pinned as correct, and fixing #1322 will turn this census red. The commit message says the draws do not aim at #1322 because the alphabet writes no `#!`, and that "no lexer or parser bug was found". But #1322 is titled "a mid-line `#` that starts an FCS directive (`#!`, `# 1`)", which this alphabet entry is. The ticket said to exclude, naming the issue, if a draw hits one of the three known bugs.

**Evidence.** fsharp/src/Compiler/lex.fsl:746 `| ('#' anywhite* | "#line" anywhite+ ) digit+ anywhite* (...)? anywhite* newline` has no `shouldStartLine`, unlike the `#nowarn` rule at line 1087. In driver.rs, `DriverCore::step` calls `recognise_directive` only when `at_line_start()`, and its only mid-line recogniser is `recognise_warn_directive_mid_line`. `collect_line_directives_reference` likewise tests `is_line_start && recognise_directive`. oracle-harness/src/hostile/source.rs:104-105 holds `(* c *) #line 1 "Other.fs"` with the reason "a directive after a comment on its line, which a scan of line starts misses". The commit message leaves open "whether FCS honours `#line` after `(* c *)`"; lex.fsl answers yes.

**Suggested fix.** Make `reference_reads` return false for a text with `#line` or `# <digits>` after other text on its line, with a comment naming #1322, so only the driver's own five properties are owed there. Correct the message's sentences about #1322 and "no bug was found".

**Second reader.** Traced and could not refute. FCS: lex.fsl:746 is an unanchored token rule for `#line N "f"` with no shouldStartLine (every other user of that check is listed; this rule is not one), so `#line 1 "Other.fs"\n` after `(* c *) ` is HASH_LINE. Ours: DriverCore::step calls recognise_directive only when at_line_start(), and its one mid-line recogniser accepts only nowarn/warnon, so no line directive is stored. reference_reads is true for this text: `(*` and `*)` balance, there are two quotes and no triple quote. All five reference properties are therefore asserted, and collect_line_directives_reference has the same is_line_start test, so both sides agree on the wrong reading and the outcome is `all hold`. #1322's title and body cover a mid-line `# <digits>` line directive as well as `#!`, and this is the same lex.fsl rule. The ticket named #1322 as a known bug and said to exclude, naming the issue, if a draw hits it. The commit message considers only `#!` when it says the draws do not aim at #1322. Mitigation: the message does admit that nothing here grades `#line` after `(* c *)` against FCS. But the source answers that question, and the text is still held to the wrong model. The FCS reading is from source, not run.

## 2. lang_version_values pins `value.overwritten-later` as owed, though nothing is ever overwritten

R3: a test checks less than it claims. In `bc71bca11`, at `crates/cst/src/language_version.rs:427`.

**What goes wrong.** The three OverwrittenLater entries (for example `reset("--out:obj/Evil.dll")`) are `Write::ThenPlain`: a later write puts the plain value back, so an evaluation leaves `8.0`. The harness ignores `entry.value.write` and passes `entry.value.render(plain)` straight to `from_lang_version_text`. It then counts the dimension as reached and pins it `owed`. No overwrite is modelled, so the manifest claims coverage the test doesn't have. The doc comment contradicts itself: it says the subject "reads the one text an evaluation leaves", but for these entries the text handed over is one an evaluation does not leave.

**Evidence.** language_version.rs:409-410 says "each value's text is handed to it whatever write it stood for", and lines 427-430 and 444 call `render` with no look at `write`. hostile/value.rs defines `ThenPlain` as "A later write puts the plain value back". The other single-string value censuses exclude this dimension: nuget_guards.txt ("a guard is one atom of one condition, read once: no later write reaches it"), global_json_version.txt, global_json_fields.txt, variable_class.txt, version_to_string.txt, path_split.txt and judge_operands.txt. value_or_default_diff.rs:216-218 and fsproj_assembly_name_perturbation_diff.rs:1923-1925, which owe it, do write the reset.

**Suggested fix.** Open the census with `(Dimension::OverwrittenLater, "one string is resolved: no later write reaches it")` excluded, draw from `alphabet().filtered(|e| e.value.write != Write::ThenPlain)`, regenerate the one manifest line, and drop the "whatever write it stood for" sentence.

**Second reader.** The code does what is reported. resolution_holds_over_hostile_values passes entry.value.render(plain) for every entry, never looks at entry.value.write, and records OverwrittenLater as reached, so the manifest pins it `owed`. The library defines ThenPlain as `a later write puts the plain value back`, so the text an evaluation leaves for those entries is the plain one. That contradicts the test's own comment that the subject `reads the one text an evaluation leaves`. The subject is a function of one string with no write history. The repo's convention for such subjects is to exclude the dimension with a reason: nuget_guards, global_json_version, global_json_fields, variable_class, version_to_string, path_split and judge_operands all do. The comment `whatever write it stood for` discloses the choice but does not make the pinned coverage true. Impact is small: the strings themselves are still valid inputs, and no product answer is affected.

## 3. warn_directive_source undoes the line-ends mutation before the matcher sees it, yet pins `source.line-ends` as owed

R3: a test checks less than it claims. In `bc71bca11`, at `crates/cst/src/parser/warn_directives.rs:700`.

**What goes wrong.** Fixed text `#nowarn 40` under `LineEnds("\r\n")` becomes `#nowarn 40\r\n`, and under `LineEnds("\r")` becomes `#nowarn 40\r`. `lexemes` splits at both `\n` and `\r`, so `match_directive` gets `#nowarn 40` and empty strings, the same bytes as the unmutated draw. This holds for every base text, because the mutation only rewrites characters that `lexemes` removes. The dimension's third entry adds `// \u{2028} and \u{85} in a comment`, which has no `#` and is only held to match nothing. So no line-ends draw puts a changed directive before the matcher, but the census records the dimension as reached. Deleting `match_directive`'s `strip_suffix('\r')` would leave this census green. The message discloses the similar weakness for long-run, but not for line-ends.

**Evidence.** warn_directives.rs:700-702 `text.split(['\n', '\r'])`; `every_lexeme_agrees` calls `agrees` only on pieces that contain `#`. source.rs `Mutation::LineEnds` replaces only `\r\n`, `\r` and `\n`. census.rs's module doc says the census exists so a hostile value lost on the way to the subject does not pass unchecked. Both `match_directive` and `reference` define what a `\r` does, and PIECES already includes `\r`.

**Suggested fix.** Split at `\n` only, so `#nowarn 40\r` and an interior `\r` reach the matcher and the regex reference, and reword the two comments that say "cut where the recogniser ends a directive".

**Second reader.** Confirmed. lexemes() splits at both `\n` and `\r`, and Mutation::LineEnds only rewrites line ends, so the CRLF and CR draws hand match_directive the same non-empty pieces as the unmutated text plus empty strings. They are still recorded as reaching source.line-ends. The dimension's only other entry is a comment line with no `#`, which is checked only for not matching, and a matcher that searches for `#` satisfies that trivially. So no line-ends draw tests a directive differently, which is the `lost on the way to the subject` case census.rs says a census exists to catch. Points against, which reduce but do not remove it: the product's recognisers do cut a directive at `\r`, so the product never hands the matcher one; the commit message states the cut; the U+2028 line does reach the matcher unchanged; and `\r` handling is covered by the exhaustive short-directive test, the 4096-case proptest and a worked example. Since the product never passes `\r`, excluding or explaining the dimension may be a better fix than splitting at `\n` only.

## 4. No test sees `hostile::source::sweep` fail, though six censuses now depend on it to report failures

R4: tidiness. In `bc71bca11`, at `crates/oracle-harness/src/hostile/source.rs:249`.

**What goes wrong.** Change the arm `Err(why) => panic!(...)` in `sweep` to `Err(_) => census.reached(&hostile, "held")`. Every test in both crates still passes, while driver_source, line_source, tabs_source and warn_directive_source, which report failures only through that `Err`, check nothing. Removing the "census excludes none" assertion, or the `mixed == owed` assertion, also fails no test.

**Evidence.** source.rs lines 266-269 (the `Err` arm), 260-264 and 296-299 (the two assertions). The file's `mod tests` (from line 303) covers `alphabet`, `Mutation::apply` and `varies` only; nothing in it calls `sweep` or `mutated`. The only callers of `sweep` are the six passing censuses in crates/cst/src. The author's brief asks for a mutation check on any new guard, and the commit message lists none. The commit just below this one (#1177) exists to make this library's gates seen to fail.

**Suggested fix.** Add a `#[should_panic]` unit test in source.rs whose `check` returns `Err` on one mutated text, and another that passes a census with one source dimension excluded.

**Second reader.** Confirmed by reading. source.rs's tests cover only the alphabet, Mutation::apply/varies and the table rows; none calls sweep or mutated. sweep's only callers are the six passing censuses in crates/cst/src. Turning the `Err(why) => panic!` arm into a `reached` call, or deleting either assertion, therefore fails no test, since the outcome strings are only reported and never asserted. The brief requires a mutation check on any new guard, and the commit message presents `sweep refuses a census with an exclusion` as a guard without recording one. Relabelled R4: sweep as written does panic on Err and does make both assertions, so no current test checks less than it claims. What is missing is a test of the helper itself.

## 5. The tree_builder row says "tokens of any length", but the generator draws from four fixed texts

R4: tidiness. In `bc71bca11`, at `crates/oracle-harness/src/hostile/boundaries.tsv:64`.

**What goes wrong.** The commit claims each not-applicable row has a reason naming the closed domain it draws from. The row for crates/cst/src/parser/tree_builder.rs says its inputs include "tokens of any length". The generator's `Op::Token(n)` picks `TEXTS[n % TEXTS.len()]`, where TEXTS is `["", "a", "\u{e9}", "ab"]`, so no token is longer than two bytes. A reader of the table would believe long tokens are covered.

**Evidence.** tree_builder.rs:196 `const TEXTS: &[&str] = &["", "a", "\u{e9}", "ab"];` and :227 `Op::Token(n) => b.token(SyntaxKind::IDENT_TOK, TEXTS[n % TEXTS.len()])`. The row reads "sequences of builder operations (tokens of any length, node starts and finishes, checkpoints and wraps)".

**Suggested fix.** Replace "tokens of any length" with "tokens of four fixed texts, of none to two bytes".

**Second reader.** Confirmed. boundaries.tsv:64 says `tokens of any length`, but the generator's Op::Token(n) picks TEXTS[n % 4] from `""`, `"a"`, `"\u{e9}"` and `"ab"`, so no generated token is longer than two bytes. The file's other tests use only one-byte tokens. The commit claims each not-applicable row names the closed domain its generator draws from, and this row names an open domain that is not the one drawn. It is a wording error only: the not-applicable decision still stands, because the builder reads lengths and kinds and no text.

