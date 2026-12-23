# Fix what the review found in `cst-literals`

Stack `fix-cst-literals`. Branch: `claude/night/fix-cst-literals`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/cst-literals.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/cst-literals` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/cst-literals
    git switch -c claude/night/fix-cst-literals FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of cst-literals`, so the coordinator knows you have finished.

## 1. The `mixed` assertion cannot fail if the 512 generated cases stop drawing hostile text

R3: a test checks less than it claims. In `7abb76dca`, at `crates/cst/tests/all/preprocessor_queried_symbols.rs:374`.

**What goes wrong.** Make `generated_cases` never mix, for example `hostile::sample` returning None for every entropy, or `mixable` filtered down to empty. All 512 generated cases are then plain, although the module doc and the commit message say one in `hostile::RATE` is mutated. The test still passes. `mixed` counts the 42 always-hostile cases from `enumerated_cases` (21 mutations, two symbol-set orders each), so `mixed > 0` always holds. The census is also satisfied, because the enumerated cases alone reach every owed dimension. A check that the generated half draws hostile text should fail here. The other half, `mixed < cases.len()`, repeats the census's own rule that a plain value must be reached.

**Evidence.** `let mut cases = enumerated_cases(&mut runner); cases.extend(generated_cases(&mut runner, 512));`, then `mixed += usize::from(!case.hostile.is_empty());` over all of `cases`, then `assert!(mixed > 0 && mixed < cases.len(), ...)`. `enumerated_cases` gives every case `hostile: BTreeSet::from([entry.dimension])`. In census.rs, `violations()` already fails when `counts.plain.is_empty()` and when any owed dimension is unreached.

**Suggested fix.** Delete `mixed` and its assertion, since the census already checks everything it can detect. If the mixing itself is to be held, count hostile cases over the result of `generated_cases` only.

**Second reader.** Confirmed by reading; no guard elsewhere covers it.

- `mixed` is counted over all of `cases`, which begins with `enumerated_cases`. The source table has 22 entries, less the non-UTF-8 one, so 21 mutations times two symbol orders give 42 cases, each with a non-empty `hostile` set. So `mixed > 0` is true whatever `generated_cases` does.
- `hostile::sample` silently returns None for an empty slice (only `strategy` asserts non-empty). If `mixable` is filtered to empty, or the match arm in `generated_cases` is broken, all 512 generated cases come out plain and nothing fails.
- The census cannot see this either. The enumerated cases alone reach every owed source dimension, the 512 plain cases satisfy `plain`, and the manifest records only `owed`, not counts.
- `mixed < cases.len()` is false only if no case is plain, which `Census::violations` already reports through `counts.plain.is_empty()`.

Partial mitigation: a unit test in oracle-harness checks `sample` itself, so `sample` returning None for every entropy would be caught there. The local breakages (an emptied `mixable`, a dropped match arm) would not. The module doc and commit message both claim mixing at `hostile::RATE`, and this assertion looks like its check but isn't one. The property and the enumerated hostile coverage are still tested, so the effect is limited to the mixing claim.

## 2. diff_non_ascii_digit_literal_values compares no literal's value, and the three "FCS's error value" arms added to the test normaliser are never run

R3: a test checks less than it claims. In `42e103dd9`, at `crates/cst/tests/all/lexer_numeric_glued_grid.rs:555`.

**What goes wrong.** Source `let x = \u{663}` (or `\u{663}.0`, `\u{663}f`, `[1..\u{663}]`, `1.0<m^\u{663}>`). FCS rejects it with a value error and no FS1156. grade_cell then skips the tree comparison, so only tokens, verdict and diagnostic spans are held to FCS. That covers every row except the three big-number literals, and those decode through USER_NUM_LIT. The same skip applies to the new non-ASCII LITERALS rows in the glued grid.

As a result, the arms this commit adds at decode.rs:425, 484 and 514 are reached by no test. If they returned 7 instead of 0, or were deleted, every test would still pass.

They are also not all right. For `-\u{663}.0`, decode_ieee64 returns the bits of +0.0, but FCS's lex filter negates the literal's 0.0 to -0.0. For `\u{663}m`, canonicalise_decimal_source has no such arm and gives the text "\u{663}", where FCS's fallback value is `decimal 0`.

**Evidence.** lexer_numeric_glued_grid.rs:438 is `if !fcs_rejects || !theirs.malformed.is_empty() {`, and it guards the only normalise_fcs_dump/normalise_parse comparison. The new test requires `malformed: false` on every row, so every rejected row skips that block.

The accepted rows are `{D}I`, `{D}_{D}N` and `\u{966}\u{ff13}I`, which are USER_NUM_LIT and never call decode_int_body, decode_ieee64 or decode_ieee32.

In the glued grid, a cell whose tree is compared because it is malformed takes from_cst.rs:4337 (`INT32_LIT if is_malformed_numeric(text) => Int32(0)`) before any decoder. A grep for U+0663, U+0966 and U+FF13 under crates/cst/tests finds such literals only in the two lexer grids and in dotless_float32_with_a_non_ascii_digit_matches_fcs_at_every_version, which compares diagnostics only.

decode.rs:484-487 returns `0.0f64.to_bits()` without using `minus`. LexFilter.fs:2759 is `IEEE64 v -> delayMergedToken(IEEE64(if plus then v else -v))`. lex.fsl's decimal rule fails to `(DECIMAL (decimal 0))`.

The commit message says "decode_int_body and the float decoders give FCS's error value, 0, for a non-ASCII digit instead of panicking".

**Suggested fix.** Delete the three `!text.is_ascii()` arms from decode.rs, since nothing reaches them. Rename the test to say what it grades, for example diff_non_ascii_digit_literal_diagnostics, and say in its doc comment that a rejected literal's tree is not compared.

**Second reader.** I could not refute this.

**The tree comparison is skipped.** `grade_cell` (lexer_numeric_glued_grid.rs:438) calls `normalise_parse` only when FCS accepts the cell or reads an FS1156 literal in it. `diff_non_ascii_digit_literal_values` requires `malformed: false`, so every row FCS rejects returns before any tree is built. The three accepted rows are big numbers, which decode through `USER_NUM_LIT` and never call the integer or float decoders. So the title is slightly too strong, because those three rows do compare a value, as the report itself says.

**Nothing else reaches the arms.**
- In the glued grid, a malformed cell is one literal glued to one shape. It takes the `is_malformed_numeric` arm (from_cst.rs:4337), which gives `Int32(0)` before any decoder.
- `diff_malformed_literal_values` uses ASCII spellings only.
- `lexer_ident_class_grid` compares trees only for cells FCS accepts. Its U+0663 there is part of an identifier, or starts the malformed `\u{663}z`.
- `dotless_float32_with_a_non_ascii_digit_matches_fcs_at_every_version` compares diagnostics only.
- The lexer and parser unit tests don't use the normaliser.
- A scan of the .fs, .fsi and .fsx files in the local F# checkout found no non-ASCII decimal digit, so the corpus sweeps over that source don't reach the arms either.

The `!text.is_ascii()` arms in `decode_int_body`, `decode_ieee64` and `decode_ieee32` could therefore be deleted or return another value and no test would fail.

**The two value errors are real, but equally unobserved.** For `-\u{663}.0`, FCS's `IEEE64(if plus then v else -v)` negates 0.0 to -0.0, while `decode_ieee64` returns +0.0 and ignores `minus`. `canonicalise_decimal_source` has no such arm, so `\u{663}m` gives the digit as text where FCS falls back to `decimal 0`.

**What counts against it.** The ticket asked for the `decode_int_body` arm. `grade_cell`'s doc comment says which trees it compares, and the test's own doc comment speaks of the value error and its span, not of a compared value. No product behaviour is wrong. But the test's name says values, the commit presents the arms as giving FCS's error value, and the brief asks for a mutation check on new guards. That fits R3: a test checks less than it claims.

**Fix.** Deleting the arms and renaming the test is enough. Alternatively, compare the trees for these rows, which would also need the decimal arm. To confirm by running, make the three arms panic and run the borzoi-cst suite.

## 3. A failure report cuts the source at byte 400, which drops the appended mutation and can panic inside a character

R4: tidiness. In `7abb76dca`, at `crates/cst/tests/all/preprocessor_queried_symbols.rs:362`.

**What goes wrong.** This matters only when `check` returns Err. (1) If the generated program is longer than 400 bytes and the mutation is `Append("#if EDITING ...")`, the message prints only the generated prefix. The mutation is appended at the end, so it is missing, and `hostile {ToolDefine}` names the dimension and not the entry. The report no longer holds the failing input, where the previous code printed the whole source. (2) If the mutation is `Append("// \u{2028} and \u{85} in a comment\n")` and starts at byte 396, U+2028 occupies bytes 399 to 401. `&case.text[..400]` then panics with 'not a char boundary', and every failure collected so far is lost.

**Evidence.** `&case.text[..case.text.len().min(400)]` is a byte-index slice of a `String`. In hostile/source.rs, `Mutation::Append` writes the source first and the mutation bytes after it, and the LineEnds row appends `"// \u{2028} and \u{85} in a comment\n"`. The removed line was `failures.push(format!("{why}\nsource {text:?}"))`, with the full text.

**Suggested fix.** Print `case.text` whole, as before, and shorten it only for `Dimension::LongRun` cases, whose generated prefix comes first. Cut by `chars().take(n)`, not by a byte index.

**Second reader.** Confirmed by reading, as failure-diagnostics hygiene only: it cannot make the test pass or fail wrongly.

- The report slices `&case.text[..case.text.len().min(400)]`. `Mutation::Append` writes the source first and the mutation after it, so for a program longer than about 400 bytes the hostile tail is cut off. The message then names only the `Dimension`, which has several entries (for example three for ToolDefine), so the failing input is not identified. The code before this commit printed the whole text.
- The slice can also panic. In `// U+2028 and U+0085 ...` the U+2028 takes bytes 3 to 5 of the mutation. If the mutation starts at byte 396, that character covers bytes 399 to 401, so 400 is not a char boundary. The panic would discard the failures already collected.
- No guard prevents either. Nothing in `arb_program` bounds the text at 400 bytes: it draws up to four top-level blocks with nested `#if`/`#elif` bodies and compound conditions.

Not settled by reading: whether the deterministic runner's fixed sequence actually yields an appended mutation past byte 400, or one at an offset that panics. Printing the lengths and mutation offsets of the cases would settle it. The runner is deterministic, so a failure can be reproduced and printed in full by hand, which keeps this at R4.

