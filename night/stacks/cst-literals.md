# Character classes and numeric literals, then two scanner tests

Stack `cst-literals`. Branch: `claude/night/cst-literals`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** 1488 and 1346 both edit the parser's numeric validators and the same arms of parse_const_payload, and 1488 first makes 1346 smaller. 1489 uses the sign splitter in the same file. 1053 and 1346 are the same kind of fix: a Unicode class that must be .NET's, checked over the whole BMP. 1705 and 1244 are pure Rust tests of the directive scanners and go last.

**Watch out for:**

- cst-lexical-diagnostics: 98 there edits the byte-character warning inside parse_const_payload and report_unmatched_warnons in warn_directives.rs; 1488, 1346 and 1705 here edit other arms and another function. 1381 there and 1346 here each remove one exception from lexer_ident_class_grid::diff_identifier_class_every_bmp_character. Keep both edits when merging.
- cst-lexical-diagnostics also changes the Ident, Whitespace and LineComment patterns of the Token enum that 1346 edits at Int. After both land, rerun the lexer grids for `٣foo!`.
- Tooling issue 1119 edits the property tests in warn_directives.rs and adds the first files under crates/cst/tests/manifests/hostile, as 1244 does.
- Print issue 1562 edits normalised_ast/decode.rs, where 1346 changes decode_int_body only.

## 1. Uppercase-led names use FCS's Unicode categories

Issue: [1053](https://github.com/WoofWare/borzoi/issues/1053). Size M. Value: wrong answer contrived.

**Claim.** For every BMP character c, ident_leads_uppercase of a name starting with c equals FCS's String.isLeadingIdentifierCharacterUpperCase as evaluated on the oracle's .NET runtime (true exactly for general categories Lu, Lt, Lm, Lo). Characters outside the BMP stay false. For a user's compiler on a runtime with another Unicode version, characters that changed category are a stated non-claim.

**First test.** In crates/cst/tests/all/parser_diff_let_bindings.rs, beside diff_ast_let_nl_roman_numeral_value_head: assert_asts_match("let ``\u{0295}`` = 0\n"). By the code and the issue, we give SynPat.LongIdent (Rust reads U+0295 as an uncased letter) and FCS gives SynPat.Named: the issue reports FS0053 for it as a case name, and pars.fsy:3877 uses the same predicate for patterns. Same for U+A7CE. Then the guard: a sweep of every BMP character a quoted identifier can hold, as ``let ``{c}`` = 0``, many bindings per file and chunked over the oracle pool as lexer_ident_class_grid::sweep_lines does, comparing Named with LongIdent.

**Files.** `crates/cst/src/parser/classify.rs`, `crates/cst/src/parser/mod.rs`, `crates/cst/tests/all/parser_diff_let_bindings.rs`, `docs/fcs-divergences.md`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi-cst, borzoi-print

**Note.** Suggested shape: one checked-in, sorted BMP range table of 'Lu, Lt, Lm or Lo', replacing all six helpers, so no Rust char property is consulted. The data need not come from .NET: regex-syntax's general_category.rs (already in the lock through logos) is headed 'Unicode version: 16.0.0' in 0.8.10 and has U+A7CE unassigned. Check the version in the locked 0.8.11. The FCS sweep is what proves the table; a pure Rust unit test can pin the two named characters on a machine without .NET.

Leave crates/print alone: its conservative name rules stay sound and another session is changing the printer. The boundaries.tsv row is needed only if the lint counts the sweep as a generator, and it can't be `pending`.

**What the first reader found on 1053.** The classifier still derives Lu/Ll/letter from Rust's char methods, which are at a newer Unicode version than the .NET 10 runtime fcs-dump runs on, and patches them with hand-kept Unicode 16.0 exclusion lists. So for U+0295, U+A7CE and other characters the two versions disagree on, our tree says LongIdent where FCS says Named. That is a wrong parse, not a decline, and no foundation touches this function. Root cause: crates/cst/src/parser/classify.rs::ident_text_leads_uppercase (with dotnet_is_upper, dotnet_is_lower, is_letter_number, is_other_uppercase, is_other_lowercase and is_other_alphabetic_non_letter) computes general categories as Rust's derived properties minus hand-copied Unicode 16.0 exclusions. Rust's tables follow the toolchain's Unicode version, so the subtraction is exact only when both versions match. Suggested shape: one checked-in, sorted BMP range table of 'Lu, Lt, Lm or Lo', replacing all six helpers, so no Rust char property is consulted. The data need not come from .NET: regex-syntax's general_category.rs (already in the lock through logos) is headed 'Unicode version: 16.0.0' in 0.8.10, has U+A7CE unassigned, and the lexer built on it is already held to FCS over the BMP. Check the version in the locked 0.8.11. The FCS sweep is what proves the table. A pure Rust unit test can pin the two named characters on a machine without .NET, but it does not prove the claim. Leave crates/print alone: its conservative name rules (leads_stably_uppercase, VarName) stay sound, another session is changing the printer, and widening them is a follow-up. The boundaries.tsv row is needed only if the lint counts the new sweep as a generator.
- crates/cst/src/parser/classify.rs:994: c.is_alphabetic() && !is_letter_number(c) && !is_other_alphabetic_non_letter(c)
- crates/cst/src/parser/classify.rs:1006: c.is_uppercase() && !is_other_uppercase(c)
- crates/cst/src/parser/mod.rs:434: versions disagree on (U+0295, U+A7CE) it is an approximation (#1053)
- crates/print/src/names.rs:317: matches!(c, 'A'..='Z' | 'À'..='Þ' | 'Α'..='Ω' | 'Ѐ'..='Я') && c.is_uppercase()
- tools/fcs-dump/fcs-dump.fsproj:5: <TargetFramework>net10.0</TargetFramework>
- crates/cst/tests/all/lexer_ident_class_grid.rs: diff_identifier_class_every_bmp_character sweeps the lexer's class only, not the case classifier

## 2. Only the lexer decides where a digit separator may stand

Issue: [1488](https://github.com/WoofWare/borzoi/issues/1488). Size S. Value: cleanup.

**Claim.** The parser does not check separator placement; the lexer alone decides it. Behaviour is unchanged for every source text. Covers exactly the parser's uses of separators_well_placed and DecimalIntError::Malformed; the value-range checks stay.

**First test.** No test can fail today, because this preserves behaviour, so the brief's failing-test step doesn't apply. Write the invariant that licenses the deletion first, as a pure Rust unit test in crates/cst/src/lexer/numeric.rs `mod tests`: over every string of up to about 6 characters from the alphabet `0 1 _ . e x f m I L u` that starts with a digit, whenever scan_numeric's kind is not Malformed, every `_` run in the lexeme has a digit of its radix on both sides (move the body of separators_well_placed into the test as the oracle). It must pass before and after the deletion, and fail if scan_numeric is made to accept a trailing `_`. The existing `1_` test in crates/cst/src/parser/tests/literals.rs must still pass, with FS1156 as the only error.

**Files.** `crates/cst/src/parser/numeric.rs`, `crates/cst/src/parser/expr_atom.rs`, `crates/cst/src/parser/types.rs`, `crates/cst/src/parser/mod.rs`, `crates/cst/src/lexer/numeric.rs`, `docs/fcs-divergences.md`

**Suites.** borzoi-cst

**Note.** It comes before 1346 because it deletes the ASCII-only separator check that 1346 would otherwise have to change. With Malformed gone, DecimalIntError has one variant: return Result<(), ()> as validate_xint_int32 does, or keep the enum with only OutOfRangeInt32. Texts may carry a sign folded by sign_fold, which split_fold_sign strips. The remaining f32/f64 parse checks probably can't fail either, but the issue asks to keep the value checks. Also remove the stale bullet 'Trailing-separator numerals accepted' in docs/fcs-divergences.md. Corpus manifests must not move.

**What the first reader found on 1488.** The lexer's numeric scanner only ends a numeric token on a digit, a dot or a suffix, and gives every misplaced separator to Token::MalformedNumeric. The parser still runs separators_well_placed at nine sites with comments saying the lexer over-accepts. The check is dead but still there. Root cause: crates/cst/src/parser/numeric.rs::separators_well_placed and its callers (validate_decimal_int, validate_xint_int32, float32_body_parses, validate_xieee32, validate_xieee64, classify_int_suffixed, classify_xint_suffixed, and the Float64, BigNum and Decimal arms of parse_const_payload): a second mechanism for a shape lexer::numeric::scan_numeric already excludes. With Malformed gone, DecimalIntError has one variant: return Result<(), ()> as validate_xint_int32 does, or keep the enum with only OutOfRangeInt32. Texts may carry a sign folded by sign_fold, which split_fold_sign strips. The remaining f32/f64 parse checks probably cannot fail either, but the issue asks to keep the value checks. Also remove the stale ledger bullet at docs/fcs-divergences.md:61 ('Trailing-separator numerals accepted'), which #1332 made false. Corpus manifests must not move.
- crates/cst/src/lexer/numeric.rs:215 (approx) `fn digits_end` - end moves only past a digit, never past a trailing `_`
- crates/cst/src/lexer/numeric.rs:92 `NumericKind::Malformed => Token::MalformedNumeric(text)`
- crates/cst/src/parser/numeric.rs:16 `pub(super) fn separators_well_placed`
- crates/cst/src/parser/numeric.rs:58, 94, 115, 132, 155, 305, 332 `if !separators_well_placed(`
- crates/cst/src/parser/expr_atom.rs:2998, 3164, 3181 `separators_well_placed` in the Float64, BigNum and Decimal arms
- crates/cst/src/parser/types.rs:2211 `Err(DecimalIntError::Malformed) =>`

## 3. Every BMP decimal digit is a digit in a numeric literal

Issue: [1346](https://github.com/WoofWare/borzoi/issues/1346). Size M. Value: wrong answer contrived.

**Claim.** Every BMP `\p{Nd}` character is a decimal digit in `lex.fsl`'s `integer`, `floatp` and `floate`, and in the suffixed, `..` and malformed forms built on them. Such a literal lexes to FCS's token and span, and the parser reports one error over the whole literal for every kind except BigNum, which it accepts. Radix bodies stay ASCII, as FCS's do. Out of the claim: supplementary-plane digits (still an unexpected character), the char trigraph and the `#line` number, which also use `digit`.

**First test.** Pure Rust, in crates/cst/src/lexer/tests.rs: lexing `٣` (U+0663) should give one `Token::Int("٣")` over 0..2; today it is a lex error. Add `1٣`, which should be `Int` and is `MalformedNumeric` today; `٣x`, which should be one `MalformedNumeric`; and `٣I`, which should be `BigNum` and parse with no error. The FCS-side test is lexer_numeric_glued_grid.rs with its pin removed: FCS reads `1٣` as one Int32 token with no FS1156, which the pinned grid already observes. FS1147 for the value is inferred from lex.fsl's `try int32 s with _ -> fail`, since .NET's Int32.Parse takes ASCII digits only.

**Files.** `crates/cst/src/lexer/mod.rs`, `crates/cst/src/lexer/numeric.rs`, `crates/cst/src/lexer/tests.rs`, `crates/cst/src/parser/expr_atom.rs`, `crates/cst/src/parser/numeric.rs`, `crates/cst/src/parser/tests/literals.rs`, `crates/cst/tests/all/lexer_ident_class_grid.rs`, `crates/cst/tests/all/lexer_numeric_glued_grid.rs`, `crates/cst/tests/all/common/normalised_ast/decode.rs`, `crates/cst/tests/all/common/normalised_ast/from_cst.rs`

**Suites.** borzoi-cst, borzoi-sema, borzoi

**Note.** Keep the ASCII fast path, and extend the in-file `reference` scanner and its SYMBOLS. The Decimal arm of parse_const_payload never checks the value, so it would silently accept a non-ASCII decimal: it must report.

The tests that pin the divergence fail by design and must become agreement checks: diff_identifier_class_every_bmp_character, diff_identifier_class_by_category, diff_numeric_glued_every_bmp_character and diff_numeric_glued_identifier_grid (delete CATEGORY_KNOWN, pin_digits, CellGrade::Pinned and pinned_digit_reading). Leave the first one's MID_FILE_BOM exception alone: 1381 in another stack removes it.

decode_int_body in the test normaliser panics on a non-ASCII digit, so decode such a literal as FCS's 0. Also check feature_gates.rs::dotless_float32_span, which tests ASCII digits, for `٣f` at old language versions.

**What the first reader found on 1346.** Our numeric rules take ASCII digits only, so `٣` at the start of a lexeme is an unexpected character and `1٣` is the malformed literal (FS1156), where FCS lexes one ordinary numeric token and reports that literal kind's value error. The verdicts mostly agree (both reject). A big-number literal such as `٣I` is different: FCS's lexer never parses its value, so FCS's parser accepts it and ours rejects it. Root cause: `crates/cst/src/lexer/mod.rs::Token::Int`'s start regex and `crates/cst/src/lexer/numeric.rs::scan_numeric` / `digits_end` test one ASCII byte per digit, where FCS's class is `\Nd`. `numeric.rs::is_malformed_numeric` also requires an ASCII first byte. In the parser, the Decimal arm of `parser/expr_atom.rs::parse_const_payload` never checks the value, so it would silently accept a non-ASCII decimal, and the BigNum arm's `separators_well_placed(.., is_ascii_digit)` would wrongly reject `٣_٣I`. Low value: only contrived source reaches it, so schedule it late. Keep the ASCII fast path, and extend the in-file `reference` scanner and its SYMBOLS (U+0663 is already there, currently as an identifier character). The tests that pin the divergence fail by design and must become agreement checks: `diff_identifier_class_every_bmp_character`, `diff_identifier_class_by_category`, `diff_numeric_glued_every_bmp_character` and `diff_numeric_glued_identifier_grid` (delete CATEGORY_KNOWN, `pin_digits`, `CellGrade::Pinned` and `pinned_digit_reading`). `decode_int_body` in the test normaliser panics on a non-ASCII digit, so decode such a literal as FCS's 0. Also check `feature_gates.rs::dotless_float32_span`, which tests ASCII digits, for `٣f` at old language versions. Issue 1488 deletes the parser's separator checks; doing it first makes this smaller, but it isn't required.
- crates/cst/src/lexer/mod.rs:458 `#[regex(r"[0-9]+")]` on `Int`, where every numeric literal starts
- crates/cst/src/lexer/numeric.rs:113 `let decimal = |c: u8| c.is_ascii_digit();`
- crates/cst/src/lexer/numeric.rs:19 `digit` is `lex.fsl`'s `\Nd`, of which this reads the ASCII digits alone ... (#1346)
- crates/cst/tests/all/lexer_ident_class_grid.rs:372 `const CATEGORY_KNOWN: ... ("Nd", "let y = @z\n")`
- $BORZOI_CORPUS/src/Compiler/lex.fsl:224 `let digit = '\Nd'`
- $BORZOI_CORPUS/src/Compiler/lex.fsl `| bignum { let s = lexeme lexbuf BIGNUM (removeUnderscores ...` with no parse of the digits

## 4. A signed cons-field number has its value

Issue: [1489](https://github.com/WoofWare/borzoi/issues/1489). Size S. Value: missing answer.

**Claim.** For every INT32_LIT spelling the parser accepts as a cons-field number (decimal, 0x, 0o or 0b, optional l suffix, underscores, with no sign or a folded + or -), field_num is FCS's fieldNum: the 32-bit magnitude read as i32, negated with wrapping when the sign is '-'. The malformed literal stays 0, and a magnitude wider than 32 bits stays None.

**First test.** Pure Rust, in crates/cst/src/parser/tests/expressions.rs beside malformed_cons_field_number_is_zero: `let f c = c.( :: ). -1` must give field_num() == Some(-1). Today it is None. FCS answers -1 (the issue checked it with fcs-dump ast). Further rows, with FCS's answers inferred from LexFilter.fs:2754: -0x1 gives -1, +0x1 gives 1, -0xFFFFFFFF gives 1, -0x80000000 and -2147483648 give -2147483648, -1l gives -1. Then the differential in parser_diff_dot_access.rs, beside diff_cons_field_get_high_bit_field: assert_asts_match_with_diagnostic(source, 42) over each sign crossed with each INT32 spelling, in the get and the set form.

**Files.** `crates/cst/src/syntax/union.rs`, `crates/cst/src/parser/tests/expressions.rs`, `crates/cst/tests/all/parser_diff_dot_access.rs`

**Suites.** borzoi-cst

**Note.** parser/numeric.rs::split_fold_sign already splits the sign but is pub(super): widen its visibility or strip the prefix locally. decode_rational_int in from_cst.rs shows the right arithmetic (wrapping_neg on the i32). The space before the sign is needed: `.-1` lexes as one operator and is not a field get, which must stay so. In the differential, +2147483648 is out of range in FCS, so leave it out of the FS0042 rows. If 1346 is done, a non-ASCII digit here should give None or 0 as FCS does: decide it by one FCS case. The accessor's type doesn't change, so the facade locks should not move.

**What the first reader found on 1489.** field_num strips the suffix and radix prefix but never the folded sign, so '-1' reaches u32::from_str_radix and gives None, as the issue says. By the same code '+0x1' and '-0x1' also give None, because the sign hides the radix prefix. FCS folds the sign into the INT32 and carries the value. Root cause: crates/cst/src/syntax/union.rs::LibraryOnlyFieldGetExpr::field_num does not split the sign that parser/sign_fold.rs merges into the token's text before it reads the suffix, radix and digits. parser/numeric.rs::split_fold_sign already splits the sign but is pub(super), so either widen its visibility or strip the prefix locally. The test projection decode_rational_int in from_cst.rs shows the right arithmetic (wrapping_neg on the i32). The space before the sign is needed: `.-1` lexes as one operator and is not a field get (signed_cons_field_number_is_not_a_field_get), which must stay so. In the differential, +2147483648 is out of range in FCS, so expect a different diagnostic there and leave it out of the FS0042 rows. The accessor's type does not change, so the facade locks should not move. Update the doc comment on field_num to mention the sign.
- crates/cst/src/syntax/union.rs:2917: let (radix, digits) = match text.get(..2) {
- crates/cst/src/syntax/union.rs:2923: u32::from_str_radix(digits, radix).ok().map(|n| n as i32)
- crates/cst/tests/all/common/normalised_ast/from_cst.rs:3932: .field_num() followed by .expect("LIBRARY_ONLY_FIELD_GET_EXPR must contain a field number")
- fsharp/src/Compiler/SyntaxTree/LexFilter.fs:2754: INT32((if plus then v else -v), (plus && bad))
- fsharp/src/Compiler/pars.fsy:5520: LPAREN COLON_COLON rparen DOT INT32

## 5. The warn-directive matcher's linear time is a tested count

Issue: [1705](https://github.com/WoofWare/borzoi/issues/1705). Size S. Value: test gap.

**Claim.** On the long-run inputs that defeat every candidate (a run of `#`, a run of arguments, a run of spaces, each ending in `/`), the number of bytes `match_directive` reads is at most a constant times the directive's length, and a test asserts it.

**First test.** Pure Rust, in parser::warn_directives::tests, replacing or extending a_defeated_match_is_found_in_linear_time: for `#nowarn ` + `#` repeated n + ` /`, `#nowarn ` + `#a ` repeated n + `/`, and `#nowarn ` + n spaces + ` x/`, at n of about 2,000, assert that the matcher returns None and that its count of bytes read is at most c times the text's length. It can't be written today because there is no count. Once the seam exists, see it fail with `resume = ident_max` changed to `resume = ident_start`: by reading the code, the shorter-identifier fallback then reads about n*n/2 bytes on the first input.

**Files.** `crates/cst/src/parser/warn_directives.rs`

**Suites.** borzoi-cst

**Note.** Use n in the low thousands so that the mutant fails at once; with today's 200,000 it runs for over 30 minutes. Count every place bytes are read: the two reverse table passes, the chain_end pass, the backward scan for indentation, the `\S+` scan and the shorter-identifier loop. Keep the counter out of release builds, for example a counting parameter that the product call instantiates with a no-op, or a cfg(test) thread-local; a process-wide counter would see other tests' threads. The filtered run `cargo test -p borzoi-cst --lib warn_directives` is pure Rust.

**What the first reader found on 1705.** `match_directive` is still written to be linear by way of `resume = ident_max`, and its test still says it can see a quadratic reading only as its own running time. No step count exists. Root cause: `crates/cst/src/parser/warn_directives.rs::match_directive` exposes no count of its work, so replacing `resume = ident_max` with `resume = ident_start`, which makes it quadratic on a run of `#`, changes no answer any test sees. Use n in the low thousands so that the mutant fails at once; with today's 200,000 it runs for over 30 minutes.
Count every place bytes are read: the two reverse table passes, the chain_end pass, the backward scan for indentation, the `\S+` scan and the shorter-identifier loop. Keep the counter out of release builds, for example a counting parameter that the product call instantiates with a no-op, or a cfg(test) thread-local; a process-wide counter would see other tests' threads.
The filtered run `cargo test -p borzoi-cst --lib warn_directives` is pure Rust; only the crate's wider suite needs FCS.
- crates/cst/src/parser/warn_directives.rs:415 `resume = ident_max;`
- crates/cst/src/parser/warn_directives.rs:402 `if hash < resume {`
- crates/cst/src/parser/warn_directives.rs:496-499 `this test sees a quadratic reading only as its own running time (minutes rather than milliseconds), since the matcher exposes no count of its steps`
- crates/cst/src/parser/warn_directives.rs:501 `fn a_defeated_match_is_found_in_linear_time()`

## 6. The queried-symbols property draws hostile source text

Issue: [1244](https://github.com/WoofWare/borzoi/issues/1244). Size M. Value: test gap.

**Claim.** The queried-symbols property also holds over its generated sources changed by every UTF-8 mutation of `hostile::source`, with EDITING, COMPILED and INTERACTIVE varied between the two symbol sets as A to F are, and a census pins which source dimensions the preprocessor ran on.

**First test.** In preprocessor_queried_symbols::. There is no wrong answer today, so the failing test is a perturbation of the subject. Make QueriedSymbols::contains skip recording the name `EDITING`; today a_set_agreeing_on_the_queried_names_preprocesses_alike still passes, because no generated source mentions EDITING. With the widening it must fail on a source ending `#if EDITING\nmodule HostileOnlyWhenEditing =\n    let x = 1\n#endif`, whose two runs differ only in EDITING. Repeat for COMPILED and INTERACTIVE, then restore the driver. The row change to `draws queried_symbols=source` is checked by hostile::coverage's own test.

**Files.** `crates/cst/tests/all/preprocessor_queried_symbols.rs`, `crates/oracle-harness/src/hostile/boundaries.tsv`, `crates/cst/tests/manifests/hostile/queried_symbols.txt`, `crates/cst/tests/all/main.rs`, `.gitattributes`

**Suites.** borzoi-cst, borzoi-oracle-harness

**Note.** The least valuable ticket here: a widening of inputs, not a suspected defect. An earlier attempt was reverted in review for two faults to avoid: the tool-defined names were never varied, and the sampling was skewed. Enumerate each alphabet entry once, then mix at hostile::RATE.

Mutation::apply returns bytes and one NotText entry holds \xff, while the preprocessor takes &str: exclude that entry explicitly with a reason. The two LongRun entries are large, so draw them only in the enumerated pass. crates/lsp/tests/all/path_equal_buffers.rs (coverage::open, census.reached, census.finish) is the pattern to copy.

**What the first reader found on 1244.** The property still draws only its own closed language of directives over the names A to F, and its boundaries row is `not-applicable`. The widening the issue describes has not been made. It is pure Rust and fully specified, but its worth is low: the driver can reach the symbol set only through `QueriedSymbols::contains`, so no defect is expected. Root cause: `crates/cst/tests/all/preprocessor_queried_symbols.rs::a_set_agreeing_on_the_queried_names_preprocesses_alike` draws only from `arb_program`, and `check` builds the second symbol set from `NAMES` alone, so a tool-defined symbol the recording missed could not change the result. Low priority: a widening of inputs, not a suspected defect. An earlier attempt was reverted in review for two faults to avoid: the tool-defined names were never varied, and the sampling was skewed. Enumerate each alphabet entry once, then mix at hostile::RATE.
`Mutation::apply` returns bytes and one NotText entry holds \xff, while the preprocessor takes &str. Skip or exclude that entry explicitly with a reason; the NUL entry of the same dimension is valid UTF-8 and can be drawn.
The two LongRun entries append 32,768 blanks and 100,000 newlines, and each check preprocesses several times and formats the parse tree with Debug, so draw them only in the enumerated pass.
It would be the first census under crates/cst/tests/manifests/hostile. crates/lsp/tests/all/path_equal_buffers.rs (coverage::open, census.reached, census.finish) is the pattern to copy. #1119 is the wider retrofit, but its acceptance is about `pending` rows and this row is not pending, so it would not cover this.
- crates/cst/tests/all/preprocessor_queried_symbols.rs:10 `It draws no hostile source text: that is the lexer's`
- crates/cst/tests/all/preprocessor_queried_symbols.rs:28 `const NAMES: [&str; 6] = ["A", "B", "C", "D", "E", "F"];`
- crates/oracle-harness/src/hostile/boundaries.tsv:104 `preprocessor_queried_symbols.rs not-applicable relates two preprocessings of one generated text`
- crates/cst/src/directives/driver.rs, mod queried: `nothing else in the driver can reach the set past [QueriedSymbols::contains]`
- crates/oracle-harness/src/hostile/mod.rs:72 `pub const RATE: u64 = 4;`
