# Report for #1346: parked until 6 January. Which version, and the #2459 text

The branch is unchanged at faa630a. I changed nothing and ran nothing for this note.

## Which of the two I'd prefer: c861dc1

**c861dc1** is the version before the directive-line rule, with the gaps on directive lines left
as main has them for ASCII numbers. Of the two, I'd take it:

- **What's left is the same as ASCII.** Every file where c861dc1 differs from F# on a directive's
  line involves a big integer, and the ASCII `3I` differs in the same places, number for number
  (table below). So #1346 adds no new kind of difference: it lets `٣I` read as `3I` already does,
  and #2459 covers both.
- **Leaving big integers out costs correct code.** Without them, big integers stay misread as
  on main, though F# reads them as numbers. `let x = ٣I` parses with `٣I` as an identifier (a
  wrong tree, and a name that resolves to nothing). `let f (x: #seq<int>) = 1٣I` (round 3's case)
  is rejected as one malformed token. That's ordinary code anywhere in a file, against a corner
  of directive lines that nobody writes. It also leaves the lexer with two ideas of a digit, one for big integers and
  one for the rest, which #1346 exists to remove.
- **Smaller claim to review.** c861dc1 had no finding in the literals; its one finding (round 6)
  was a directive-line gap that `3I` has on main. The rule added since is what drew round 7's
  findings.

If you'd rather nothing new be accepted anywhere, leaving big integers out is the safe choice:
it is main's behaviour for them (including `٣I` read as a name), and the rest of #1346 stands. But I'd name it in #1346 as left
open, since it is a correct literal we'd still reject.

## Round 7 as it stands (faa630a)

Branch `claude/bmp-digits-everywhere-1346` = **faa630a**, one commit on
`claude/numbers-after-a-directives-argument` 152bd09, which is one commit on `origin/main` 1375e0e.
It replaces c861dc1. I did not run codex.

## The rule

In the lexical pass that already reports the other `٣` literals' errors
(`numeric_lexeme_diagnostics`, `parser/mod.rs`), one more arm. A `BigNum` with a non-ASCII digit
gets an error ("a big integer with a digit outside ASCII can't stand on a directive's line")
when `big_integer_is_rejected_on_its_line` says so:
- the first non-blank character of its line (after the last LF, as in F#) is `#`;
- the directive isn't `#light` followed by blanks and a string.

No list of directives or positions. The change to production code is 37 lines added and 3
removed in `mod.rs`, most of them comments; the helper is 14 lines. `numeric_lexeme_diagnostics`
now takes the source.

With the lexical error at the number, #2152's directive error sees another error start between
the `#` and the number's end and stays out, so there's still one error.

## The test

`a_directive_line_with_a_non_ascii_number_is_rejected`, 5,400 files in about 7 s:
- **Heads:** every head of the grid plus `#r`, `#line`, `#line 1`, `#nowarn`, `#nowarn "40"`.
- **Numbers:** `٣`, `٣I`, `٣N`, `٣L`, `٣uy`, `1.٣`, `٣m`, `٣.0f`, `-٣I`.
- **Ends:** LF, ` "s"` and LF, or nothing; every context of both file kinds.

For every head but `#light "on"`, F# and we both reject every file: asserted outright. For
`#light "on"`, the differences are pinned: F# accepts and we reject 15; F# rejects and we accept 9.

**Undo checks:**
- Without the `#light` exception, the pin fails: "F# accepts, we reject": 42.
- Without the new arm, "216 of 5400 files are not rejected by both". Those are exactly the 216
  of the six heads (`#foo 1l`, `#foo "s"B`, `#foo do`, `#light`, `#indent`, `#indent "off"`).

**Other grids:** the `٣I` cells are now rejected by the lexical error, not by the directive error
or not at all. Only the pinned counts moved; every assertion holds:
- full grid: our error alone 3,040 → 2,800; byte string 1,040 → 976; lone CR 3,440 → 3,216;
  tab 3,648 → 3,424; after `1l` 1,368 → 1,272; after `do` 1,264 → 1,184; after `light`/`indent`
  8,342 → 8,022;
- later-argument grid: our error alone 2,496 → 2,304;
- quick grid: unchanged; it has no `٣` numbers;
- `hash_line_numeral_grid.txt`: didn't move.

## Checks

On faa630a's tree, in `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`:

| Command | Result |
|---|---|
| `cargo fmt --all --check` | passed |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | passed |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` (featureless) | passed |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst` | passed |
| `cargo test -p borzoi-cst --lib` | 1394 passed |
| `cargo test -p borzoi-cst --test all -- parser_diff_directive_numbers:: --include-ignored` | 4 passed (the full grid included) |
| `cargo test -p borzoi-cst --test all -- lexer_numeric_glued_grid:: fsyacc_units:: parser_diff_hash_directive:: all_case_groups` | 32 passed |
| `cargo test -p borzoi-sema --test all -- infer_literals_diff::` | 34 passed |

## Not checked

- The rest of the cst integration tests, sema, print and the sweeps on this commit: left to CI.
  The whole cst suite passed on c861dc1; this adds one lexical error and one test.
- Codex: you do that.

## Issue text for #2459

Big integers on a directive's line (the ASCII forms; #1346 makes the non-ASCII ones errors,
except after `#light "on"`).

F# never takes a big integer (`3I`) as a directive's argument. We still accept a directive's
line holding one in these places, measured against F# on `main` plus
`claude/numbers-after-a-directives-argument`. The setup: every context of a `.fs` and a `.fsi`
(nothing, `module M`, a `let`/`val`, an abandoned type body, an unfinished `let a =` /
`val a :`), the head, a space, `3I`, and an ending (LF, ` "s"` and LF, or nothing).

| Head | F# | we | files |
|---|---|---|---|
| `#foo 1l 3I` | rejects | accept | 12 |
| `#foo "s"B 3I` | rejects | accept | 12 |
| `#foo do 3I` | rejects | accept | 12 |
| `#indent 3I` | rejects | accept | 12 |
| `#indent "off" 3I` | rejects | accept | 12 |
| `#light 3I` | rejects | accept | 12 |
| `#light "on" 3I` | rejects | accept | 3 (some contexts) |
| `#light "on" 3I` | **accepts** | reject | 5 |

Why, head by head:
- `#foo 1l 3I`: we stop the arguments at `1l`, which F# takes as an `INT32`, so we don't reach `3I`.
- `#foo "s"B 3I`: we take the byte string as an argument; F# rejects it, and we report nothing
  after one.
- `#foo do 3I`: we end the directive at `do`.
- `#light`, `#indent`, `#indent "off"`: we report nothing after these names, as F#'s lexer reads
  some forms of them itself.
- `#light "on"`: F#'s lexer reads it whole, and what follows is code. We don't match where F#
  accepts and rejects what follows.

`#line`, `#nowarn`, `#r`, `#`, `# foo`, `#foo type` and directives with only strings,
identifiers or `INT32`s before the number agree with F#.

## PR text

TITLE: Read every BMP decimal digit as a digit in numeric literals (#1346)

F#'s lexer reads `digit` as `\Nd`: every Unicode decimal digit in the Basic Multilingual Plane,
not only 0-9. We took ASCII digits alone, so we read `let x = ٣` or `let x = 1.٣` as something
F# never sees: an identifier, or a number followed by an identifier.

**What changes**

- The lexer's `Int` token, and the digit runs of float, decimal and big-integer literals, accept
  any BMP `\Nd` character. Hexadecimal, octal and binary digits stay ASCII, as in `lex.fsl`.
  Where `_` may stand is decided with the same digits, so `٣_٣I` is accepted, as in F#.
- .NET's number parsers read ASCII digits only, so F# can't read the value of such a literal
  (except a big integer, whose text it keeps). F#'s lexer reports an error over it wherever it is
  used and takes the value as zero. We do the same, in the pass over the raw tokens that already
  reports malformed numbers, and the parser's own value checks skip these literals:
  - `1.0<1٣>` and `c.( :: ).1٣` report their error;
  - a unit of measure's `1`, exponent and denominator read such a literal as zero, so
    `1.0<m^(1/1٣)>` also reports a zero denominator;
  - a suffixed literal is a constant of the kind its suffix names, as in F#, not an `ERROR` node.
- In a directive's arguments, `#foo ٣L` keeps its one lexical error. A big integer with a
  non-ASCII digit (`٣I`) has no error of its own, and F# never takes one as a directive's
  argument, so on a directive's line we report it wherever it stands: `#foo "hi" ٣I`,
  `#foo 1l ٣I`, `#light ٣I`, `#indent ٣I`.
- The exception is `#light` with a string after it (`#light "on"`). F#'s lexer reads that
  itself, and what follows is code, so there `٣I` reads as `3I` does. After `#light "on"`, with a
  big integer, we accept 9 files of the grid that F# rejects and reject 15 that F# accepts,
  exactly as for `3I` (#2459). The grid pins both counts.
- The test harness's tree normaliser reads these literals as F# does: the value zero (`-0.0`
  after a `-`), and the field number of `.( :: ).٣`.

**Tests**

- New differential tests compare these literals with F# in every digit position, in every
  grammar rule that takes a number, on lines with a `#`, and around other declarations.
- The directive cells that still differ from F# (#2459) are listed in
  `hash_line_numeral_grid.txt`. None differs in verdict. Each line records every way its cell
  differs, so any new difference moves it.
- A unit test checks that long runs of digits don't overflow the stack.
- The hostile inputs every source sweep draws include long runs of ASCII, Arabic-Indic and
  fullwidth digits. With more inputs to draw from, `fsyacc_units_hostile.txt` records a different
  long run after one generated source, with the same difference.
- The directive grids' numbers include `٣I` and `٣L`, first and after other arguments.
- `a_directive_line_with_a_non_ascii_number_is_rejected` asserts outright that F# and we reject
  every directive's line holding a number with a non-ASCII digit. The heads are every head of the
  grid plus `#r`, `#line`, `#line 1`, `#nowarn` and `#nowarn "40"`, with nine kinds of number,
  every context and three endings: 5,400 files. `#light "on"`'s differences are pinned.
- `no_types_after_a_directive_with_a_number_fsharp_rejects` (sema) covers `#foo ٣I` and
  `#foo ٣L`: no expression or name gets a type, as in F#.

This restarts `claude/bmp-digits-in-numerals-1346`, which kept main's ASCII-only digits on a line
with a `#` and so rejected code that F# accepts, such as `let f (x: #seq<int>) = 1٣I`.

Fixes #1346.

🤖 Generated with [Claude Code](https://claude.com/claude-code)

https://claude.ai/code/session_01PDQgwMKKt6B7ymXjDDtW9D
