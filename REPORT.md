# Report: #1346 (BMP decimal digits in numeric literals), review round 2

Commit: `76aef1e` on `claude/bmp-digits-in-numerals-1346`. It is one commit on
`origin/main` `0dd33a3`. It is your round-2 copy (`f66eeab` on `5041286`)
with the three fixes below amended in. It keeps both credit lines, and its
author is `Claude <noreply@anthropic.com>`. The branch replaces `2a870ac`
(force-pushed). I pushed it once fmt, clippy and the cst tests had passed after the rebase; the sema rerun finished, ok, just after.

The 1059 branch (`1b5edbc`, pushed earlier) still sits on `2a870ac`. I rebase
it onto this commit next.

## Review round 2 (three findings)

I started from your copy, `f66eeab` (my round-1 commit rebased onto
`5041286`), and kept its two credit lines.

### 1. P2: `#foo 1٣l "hi"`, the hash directive's `INT32`

- **Reproduced.** I gave the grid's directive row a string after the number
  (`#foo N "hi"`) and the `INT32` set, which includes `٣l`. At first that cell
  passed even with the old directive code. Our const arm recovered a non-ASCII
  suffixed int as `ERROR`, so its tree never normalised, and the suffixed-int
  exemption excused it. The excuse had hidden the very cell the finding names.
- **Fix in the parser.** `parse_hash_directive` now takes an argument by
  `token_is_int32_exponent`, the predicate the measure exponent and the cons
  field use, not by its own token list.
- **The excuse.** In the const arm, a non-ASCII `IntSuffixed` is now a constant
  of the kind its suffix names (`split_int_suffix`), not an `ERROR`. FCS keeps
  that constant with the kind's error value, 0. With that, no cell needs the
  suffixed-int exemption, so I deleted it (`is_unrecovered_suffixed_int`,
  `twin_normalises`, the ASCII twins) from both grids, and every cell's tree is
  compared. The #2121 gap itself (ASCII out-of-range suffixed ints such as
  `300y`) is untouched, and no grid here meets it any more.
- **ASCII.** `main` gets `#foo 1l "hi"` wrong too. The new test
  `hash_directive_arguments_are_int32_literals` holds `1`, `1l`, `0x1`,
  `0x1l`, `0o7l`, `0b1l`, `1_0l` and `-1l` to FCS's verdict, diagnostics and
  tree. With the old directive code, the six `l` spellings fail ("tree
  differs"). The predicate fixes both, as the commit message says.
- **Not fixed, existing.** `#foo 1L "hi"`, `#foo 1u "hi"`, `#foo 1y "hi"` and
  `#foo 1.0 "hi"`: FCS rejects them and we accept. The directive's loop never
  took those tokens, on `main` or here, so it ends and the rest parses as an
  expression. This is outside the claim. The test's doc says so, and it wants
  an issue.

**Every rule in `pars.fsy` that uses `INT32`, checked against our parser.**
FCS's lexer makes `INT32` from `int`, `xint`, `int 'l'` and `xint 'l'`, from
the integer half of `INT32_DOT_DOT` (which LexFilter splits off), and from
every malformed numeric literal (`(int | xint | float) ident_char+`).
`token_is_int32_exponent` is exactly `Int`, `XInt`, `MalformedNumeric`, and an
`IntSuffixed` or `XIntSuffixed` whose suffix is `l`.

| `pars.fsy` rule | Our production | How it takes the token |
|---|---|---|
| `hashDirectiveArg: INT32` (l. 503) | `parse_hash_directive` | was its own list (no `l`); now `token_is_int32_exponent` |
| `rawConstant: INT32` (l. 3504) | `parse_const_payload` | every numeric kind, each to its own kind |
| `rationalConstant: INT32 INFIX_STAR_DIV_MOD_OP INT32`, `MINUS INT32 …`, `INT32`, `MINUS INT32` (l. 3553-3569) | `peek_is_int32_exponent`, `bump_rational_int` (`types.rs`) | `token_is_int32_exponent` |
| `atomicUnsignedRationalConstant: INT32` (l. 3574) | the same | `token_is_int32_exponent` |
| `atomicExprQualification: LPAREN COLON_COLON rparen DOT INT32` (l. 5521) | `at_cons_field_get` (`expr_atom.rs`) | `token_is_int32_exponent` |
| `measureTypePower: INT32` (l. 6957) | `at_measure_one` (`measure.rs`) | `token_is_int32_exponent` |

`INT32_DOT_DOT` appears in no rule: LexFilter splits it into `INT32` and
`DOT_DOT` first. The directive was the only rule with a list of its own. The
grid has a row for each rule, each with `٣l`, and all agree with FCS.

### 2. P2: quadratic separator check

- **Order.** In `parse_const_payload`'s `Int` arm, the guard comes first:
  `validate_decimal_int` is called only when the value error is not the
  lexeme's. The other arms (`bump_rational_int`, Float64, Decimal, Float32)
  already tested the guard first.
- **One pass.** `separators_well_placed` makes one pass, through
  `separators_well_placed_counted`. That function calls a step hook once per
  character it visits. Each maximal run of `_` needs a digit straight before
  and after it.
- **The old rule is kept as a reference.** A new unit test,
  `separators_well_placed_is_the_reference`, holds the new function to it. It
  checks every string of up to 7 characters over `1`, `٣`, `_`, `a` and `.`
  (97,655 strings) with the decimal digit class and with hex's.
- **Bounded by a count.** `separators_well_placed_visits_each_character_once`
  counts the steps for `1`, n underscores and `٣`, with n = 1, 16 and 16,384,
  and requires exactly n + 2.
- This was quadratic on `main` already for an ASCII `1____…2`. Big numbers
  reach the function too, and are linear now.

### 3. P3: binder tests parse three times

`resolve_and_infer` and `resolve_and_infer_recovered` both go through the new
`resolve_and_infer_parsed(Parse)`, which takes the parse. `assert_binder_sound`
and `assert_binder_sound_recovered` both call the new
`assert_inferred_sound(source, (resolved, inferred))`. A clean source is now
parsed once and inferred once.

### Round 2 mutations

Each was undone afterwards, and `git status` was clean.

| Mutation | Caught by |
|---|---|
| The directive back to its own list (`Int`, `XInt`, `MalformedNumeric`) | `hash_directive_arguments_are_int32_literals` (the six `l` spellings) and `non_ascii_digits_in_every_numeric_production` (`#foo ٣l "hi"`) |
| A non-ASCII suffixed int back to `ERROR` | `non_ascii_digits_in_every_numeric_production` and `non_ascii_digit_literals_recover_fcs_trees` |
| The separator scan rescans the run at each `_` | `separators_well_placed_visits_each_character_once` |
| The separator scan accepts a trailing run (`true` at the end) | `separators_well_placed_is_the_reference` |

The guard order in the `Int` arm has no test of its own: it only changes the
work done, and the separator pass it skips is now linear. I did not mutate it.

### Round 2 commands and results

All ran through `nix develop --command`, with the tests under
`setpriv --bounding-set=-dac_override,-dac_read_search`. First run on the
squashed commit on `5041286`:

| Command | Result |
|---|---|
| `cargo fmt --check` | ok |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | **failed**: `c.is_digit(16)` in the new reference test (`is_digit_ascii_radix`), and `UNSUFFIXED` in the grid, unused once the directive row took `INT32S`. Fixed both (`is_ascii_hexdigit`, the constant removed and its doc moved to `INT32S`) and amended. |
| featureless `cargo clippy -p borzoi-cst --lib`, `-p borzoi-sema --lib` | ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst` and `-p borzoi-sema`; featureless doc for cst | ok |
| `cargo test -p borzoi-cst` | ok: 1347 unit, 4173 integration (70 ignored) |
| the touched grids, with `--include-ignored`: `lexer_numeric_glued_grid::`, `lexer_ident_class_grid::`, `parser_diff_feature_gates::` | ok: 22 |
| `cargo test -p borzoi-sema` | ok: 370 unit, 1924 integration (40 ignored) |
| `cargo test -p borzoi-print` | ok: 55 + 5 (2 ignored) |
| `bash tools/ci/corpus-sweeps.sh cst sema` | ok, every step. Parser differential: 6769 files, 5964 match, 22 we-accept/fcs-reject, 17 we-reject/fcs-accept, as the manifests pin |

Then `main` had moved to `0dd33a3` (#2133 and #2135, lsp tests, the lsp
watcher and one `boundaries.tsv` row, nothing in cst or sema). I rebased with
no conflicts and reran:

| Command | Result |
|---|---|
| `cargo fmt --check` | ok |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok (with the two fixes) |
| `cargo test -p borzoi-cst` | ok: 1347 unit, 4173 integration (70 ignored) |
| `cargo test -p borzoi-sema` | ok: 370 unit, 1924 integration (40 ignored) |

The docs, featureless clippy, print tests, grids and sweeps were not rerun
after the two fixes, which touch only a test closure and a test constant.

# Round 1 (previous report)

## The four review points

### 1. P2: a non-ASCII value error belongs to the lexeme

In lex.fsl, every numeric rule except `bignum` parses its value with .NET,
which reads ASCII only. When that fails, the rule calls `fail args lexbuf …`
at the lexeme's range, with the kind's error value (0). So in FCS, `1٣` is a
value error in every production that reads it. This now holds here too.

- `parser/mod.rs`: `malformed_numeric_diagnostics` is now
  `numeric_lexeme_diagnostics`, run over the raw tokens. It still reports
  FS1156 for `MalformedNumeric`. It now also reports FCS's value error, at the
  unsigned lexeme span, for any non-ASCII literal:
  - `Int`, `IntDotDot` and `IntSuffixed`: "This number is outside the
    allowable range for its type";
  - `Float64` and `Float32`: "This is not a valid floating point literal";
  - `Decimal`: "This number is outside the allowable range for decimal
    literals".
- `parser/numeric.rs`: the new `numeric_value_is_lexical(text)`
  (`!text.is_ascii()`) names when this holds.
- The productions that already checked values skip the check on such text, so
  nothing is reported twice. These are the const arms in `expr_atom.rs` (Int,
  out-of-range IntSuffixed, Float64, Decimal, Float32) and `bump_rational_int`
  in `types.rs`.
- `int32_exponent_is_zero` treats a non-ASCII INT32 as 0, as FCS does, and
  `int32_exponent_is_one` treats it as not 1. `token_is_int32_exponent` accepts
  a non-ASCII `IntSuffixed` whose suffix is `l`. FCS lexes that as INT32
  whatever its value, and so `m^٣l` and `.( :: ).٣l` parse as FCS parses them.
  The cons field-get lookahead (`at_cons_field_get`) uses the same predicate.

The productions that take a number, each now in the grid with a non-ASCII
digit (`NUMERIC_PRODUCTIONS` in `lexer_numeric_glued_grid.rs`):

- with every literal kind (`٣`, `1٣`, `٠`, `١`, `１`, `٣l`, `٣u`, `1.٣`, `٣I`):
  - a constant expression;
  - a match pattern;
  - an application argument (`id N`);
  - an attribute argument;
  - an enum case value;
  - a static type argument `T<N>`;
  - range bounds `[N..2]` (the `IntDotDot` token), `[N .. 2]` and `[1..N]`;
  - a measure literal `N<m>`;
- with unsuffixed ints only: a hash directive argument, `#foo N`;
- with INT32s (the unsuffixed set plus `٣l`):
  - a measure constant `1.0<N>` and a measure type `float<N>`;
  - exponents `m^N` and `m^-N`;
  - rational exponents `m^(N/2)`, `m^(1/N)` and `m^(-1/N)`;
  - a rational exponent in a type, `float<m^(1/N)>`;
  - the cons field get `c.( :: ).N` and set `c.( :: ).N <- 1`.

The new test `non_ascii_digits_in_every_numeric_production` builds 155 cells.
It holds each one to FCS's verdict, diagnostics (span and severity) and
normalised tree. It asserts no failures and that some cells are rejected.
Every cell agrees. Each literal set was chosen so that its ASCII twin is
accepted in that position. Before that, 31 ASCII twin cells failed because a
literal of the wrong kind stood where only an INT32 is allowed, and those
cells said nothing about this change.

Two productions are left out:

- **Line directives** (`# ٣`, `#line ٣`, `# ٣ "a.fs"`, `# 1٣`). Here FCS reads
  only the ASCII prefix of the digit run as the line number. An empty prefix
  gives lexInvalidLineNumber and line 0. We diverge from FCS, and **`main`
  diverges in the same way**. I probed it in a throwaway worktree of `main`:
  `# ٣` errors at 2..4 twice, and `# 1٣` is an error where FCS accepts it.
  `directives/line.rs` scans ASCII digits only, reports no
  lexInvalidLineNumber and parses the tail after the ASCII prefix. This is an
  existing gap, which wants its own issue. I did not file one (the brief says
  not to).
- **`#nowarn`**: both sides reject a non-ASCII number (FCS's `Int32.TryParse`,
  our Rust parse). This change does not touch it.

### 2. P2: zero denominators (FS0625), in the parser and inference

- **Parser.** `1.0<m^(1/1٣)>` now reports the zero denominator, as FCS and main
  do: `int32_exponent_is_zero` reads `1٣` as 0. The grid holds it, in
  expressions and in types, with `m^(1/N)`, `m^(-1/N)` and `float<m^(1/N)>`.
- **Inference.** Sema has no model of measures: `Expr::MeasureLit` declines,
  and nothing reads an exponent's value. So the job here is to show that a
  non-ASCII exponent leads to a decline and not a wrong type. The new test
  `infer_binder_types_diff::non_ascii_measure_exponents_defer` does this. It
  covers the measures `٣`, `m^٣`, `m^-٣`, `m^(1/٣)`, `m^(٣/2)` and `m^٣l`, each
  in a literal and in an annotation. It asserts:
  - the parse has errors;
  - `x` and `z` are not published (`SyntaxRecovery::of` is `Reported([])`);
  - `y`, before the recovery, is `System.Int32`;
  - every published binder is sound.

  It also covers the cons field case. `resolve_and_infer_recovered` and
  `assert_binder_sound_recovered` are new variants of the helpers that accept
  a parse with errors.

The ticket text says #2122 is closed with this. Whether this test is enough
for #2122 is for you to judge: I did not read #2122.

### 3. P2: the suffixed-int exemption in the tree grid

`grade_tree` now grades in this order, and the first failure is returned as a
`TreeFailure`:

1. the verdict (`Verdict`);
2. diagnostics, span and severity, warnings included (`Diagnostics`);
3. whether our tree normalises (`Unnormalisable`);
4. tree equality (`Differs`).

The exemption, in `non_ascii_digit_literals_recover_fcs_trees` and in the new
production grid, now matches only `TreeFailure::Unnormalisable`. It also needs
both of these:

- `is_unrecovered_suffixed_int(source)`: an ERROR token anywhere whose text,
  without its sign, starts with a numeric character and ends with an ASCII
  letter not in `mMfFeE`;
- the ASCII twin also fails to normalise (`twin_normalises` now checks only
  that).

A wrong verdict, different diagnostics or an unequal tree always fails. The
doc names #2121 as the recovery gap. `diagnostics_agree` is factored out of
`grade_cell` so that both grids compare the same way.

### 4. P3: warnings, with their severity

`parser_diff_feature_gates.rs`: the dotless float32 test now compares every
diagnostic, warnings included, with its severity. It also adds `let z = -٣f`.

## Other changes

- `field_num` in `syntax/union.rs` declines (`None`) on non-ASCII text, as its
  doc says it does. I changed it and then put it back. The test normaliser
  (`common/normalised_ast/from_cst.rs`) gained `library_only_field_num`. It
  reads a declined field number as FCS's 0, after asserting that an INT32_LIT
  child exists. Without it, 12 cons-field cells did not normalise.
- `lexer/numeric.rs`: the `is_malformed_numeric` doc now says that decoders
  also read a non-ASCII literal as 0.

## Gaps on ASCII text (existing, not changed here)

For ASCII text, every path this change touches behaves as before. To see what
the grid would say about ASCII values that are out of range, I temporarily
ran it with `99999999999` and `99999999999l` and then reverted. 30 of 51 cells
diverge from FCS, and they diverge on `main` too:

- **14 cells, "tree differs":**
  - the const, pattern, `id N`, attribute, enum, `T<N>`, range, `N<m>`,
    `#foo`, `float<N>`, `m^N`, `m^-N` and `m^(N/2)` cells;
  - FCS's tree holds 0. Our normaliser decodes the text as a truncated u32
    (1215752191). This is a decoding gap in the test harness's normaliser;
    whether the product's tree means anything here is a separate question.
- **16 cells, "diagnostics differ":**
  - FCS reports the error at a different place or with a different severity;
  - the cells are `1.0<N>`, `l` exponents, denominators (`m^(1/N)` and so on),
    the four cons field cells and `[N..2]` (the `IntDotDot` span).

FCS checks bad-max values (`2147483648`) production by production against the
sign. So moving every ASCII value error into the lexical pass is a separate
change, not part of this one. These 30 cells want their own issue.

## Commands and results

Everything ran through `nix develop --command`. Tests ran under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

| Command | Result |
|---|---|
| production grid, first run | failed 59/189: 31 ASCII twin cells (wrong literal kind for the position), 12 cons field cells that did not normalise, and the rest real. Literal sets were then chosen per production, `library_only_field_num` was added, and the code was fixed |
| production grid, with line-directive cells | `# ٣` etc. diverge. Main diverges the same way (worktree probe), so I removed the cells (see above) |
| sema `non_ascii_measure_exponents_defer`, first runs | failed: the clean-parse assertion rejected the sources, so I added the recovered variants. Then `y` was unpublished because it came after the recovery, so I moved it first. Now passes |
| `cargo test -p borzoi-sema --test all infer_binder_types_diff::` (before the last test fix) | 58 passed, 1 failed (the test above, since fixed) |
| grids with the ASCII out-of-range literals (temporary) | 30/51 diverge, all existing (above) |
| `cargo fmt --check` | ok |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` | ok |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst` / `-p borzoi-sema` | ok / ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --document-private-items -p borzoi-cst` / `-p borzoi-sema` (featureless) | ok / ok |
| `cargo test -p borzoi-cst` | lib 1345 passed; all 4172 passed, 70 ignored; exit 0 |
| `cargo test -p borzoi-cst --test all -- --include-ignored lexer_numeric_glued_grid:: lexer_ident_class_grid:: parser_diff_feature_gates::` | 21 passed |
| `cargo test -p borzoi-sema` | lib 370 passed; all 1924 passed, 40 ignored; exit 0 |
| `cargo test -p borzoi-print` | 55 + 5 passed (2 ignored); exit 0 |
| `bash tools/ci/corpus-sweeps.sh cst sema` | every step ok, exit 0. The "killed by …" lines in `infer-incremental` are the sweep's expected mutant kills |

After the rebase onto `fa9e47c`:

| Command | Result |
|---|---|
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo test -p borzoi-cst` | lib 1345 passed; all 4172 passed, 70 ignored; exit 0 |
| `cargo test -p borzoi-cst --test all -- --include-ignored lexer_numeric_glued_grid:: parser_diff_feature_gates::` | 16 passed |
| `cargo test -p borzoi-sema` | lib 370 passed; all 1924 passed, 40 ignored; exit 0 |

Not rerun after the rebase: fmt, featureless clippy, rustdoc, print, sweeps.

## Mutations

Each mutation was applied by a script, and then the script ran
`cargo test -p borzoi-cst --test all -- --include-ignored lexer_numeric_glued_grid:: parser_diff_feature_gates::`
and reverted it with `git checkout`. `git status` was clean afterwards.

| Mutation | Caught by |
|---|---|
| (a) `numeric_lexeme_diagnostics` without its non-ASCII value arms (`if false && …`) | 5 tests: `non_ascii_digits_in_every_numeric_production`, `diff_non_ascii_digit_literal_values`, `non_ascii_digit_literals_recover_fcs_trees`, `diff_numeric_glued_identifier_grid` ("FCS rejects, we do not", e.g. `let x = 1٣`), `dotless_float32_with_a_non_ascii_digit_matches_fcs_at_every_version` |
| (b) `int32_exponent_is_zero` returns false for non-ASCII | `non_ascii_digits_in_every_numeric_production`: 18 denominator cells (`m^(1/٣)`, `m^(-1/1٣)`, …) lose the FS0625 diagnostic |
| (c) the const Int arm reports its own value error again (`_ if false => {}`) | 4 tests, including the production grid (the double report shows up as "diagnostics differ" on `let x = ٣`, `[1..٣]`, …) |
| (d) `token_is_int32_exponent` without the non-ASCII `IntSuffixed` arm | `non_ascii_digits_in_every_numeric_production`: 9 `٣l` cells (`1.0<٣l>`, `m^٣l`, `m^(1/٣l)`, `c.( :: ).٣l`, …) |

The earlier round's three mutations (separator predicates, the Decimal arm and
`Token::Int` regex) are not repeated. They are in the previous report, and the
code they cover has not changed.

## What I did not check

- `cargo test -p borzoi` (the LSP), `corpus-sweeps.sh lsp` and the
  whole-project gate (`tools/ci/project-corpus-gate.sh`).
- The workspace-wide `cargo test` and `cargo doc`.
- macOS.
- Whether the four review points fully cover #2122 and #2121. I worked from
  your message, not from those issues.

## For a reviewer

- The value error for a non-ASCII literal is now lexical, but only for
  non-ASCII text (`numeric_value_is_lexical`). ASCII value errors stay at the
  productions, as on main, because of the bad-max rule. So the same message
  comes from two places, which are kept apart by that one predicate. Mutation
  (c) shows that the grid sees a double report.
- `library_only_field_num` reads a declined `field_num` as 0 in the test
  normaliser. The product's `field_num` still declines, which is its documented
  contract.
- The line-directive gap and the 30 ASCII cells need issues.
- `boundaries.tsv` is untouched. The production grid is a fixed grid held to
  FCS, not a generator that draws hostile inputs.
