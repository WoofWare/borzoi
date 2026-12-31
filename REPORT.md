# Report: #2457 part 1, Codex rounds 2 to 4

Branch `claude/prefix-after-type-application-2457`: one commit, **`800a260`**,
on `origin/main` at `6aaa6c4` (which has #1639's FS1208). It replaces
`f00c30f`: the same change, rebased, with the round-2 fixes and the
round-3 and round-4 fixes below.

## Round 4 finding

`let a = f<int>+"unfinished`: our lexer reads the unfinished string as an
error token straight after the `+`, so we read a prefix. F#'s lexer reads
nothing there but the end of the file, so its `+` is infix. Now:

- **One property of the error kind.** `LexError::runs_to_end_of_file` is
  true for `UnterminatedString` and `UnterminatedComment`, and false for
  `Unknown`. The lex filter's `is_adjacent` treats a token with such an
  error as the end of the file, just as it treats the end itself.
- **Which kinds run to the end.** Every place the lexer makes those two
  errors (all the plain, verbatim, triple-quoted and interpolated string
  forms, and block comments) consumes the rest of the input. For nine
  unfinished forms after `f<int>+`, our lexer gives one error token to the
  end and F# gives `+` then the end. `Unknown` covers a single character.
- **Grid column.** `UNFINISHED_RIGHTS` holds an unfinished string, a
  triple-quoted string and a block comment, after each left × prefix
  operator × spacing (864 cells). A verbatim or interpolated string starts
  with `@` or `$`, which both lexers join to the operator before it
  (`+@`), so no operator can touch one; those cells would miss their aim.
  The grid asserts that our lexer reads each right side as the operator,
  then one error that runs to the end; with `@"abc` added, it fails.
- **Results.** The manifest doesn't move. With the rule switched off, more
  than 200 cells differ in prefix reading, across all three kinds.

Checks on `800a260`: formatting, Clippy (all features and featureless),
the cst lib tests (1380) and the grid pass.

## Round 3 finding

Two keyword templates in the grid missed their aim. `fun x ->-1` is one
token `->-` in F#, and `begin x end-1` has a real `END`, not the `OEND`
the lex filter makes. Now:

- Each template names its keyword and the terminal F# should read for it.
  The grid asserts that FCS's terminals hold that terminal with the
  keyword's text, for every operator. Put back the old templates, and the
  check fails on all 16 of their cells (`has no RARROW`, `has no OEND`).
- The arrow has a space after it (`fun x -> -1`). No tight form exists:
  every operator F# can read as a prefix joins a `->` before it into one
  operator.
- `end` is an augmentation's (`type T with member x.M = 1 end-1`), which
  F# reads as `OEND`. `begin x end-1` stays as `begin-end`, whose `END`
  ends an atomic expression, so the operator after it is infix.
- The manifest doesn't move: the new cells agree with F#.

Checks on `bef218c` (round 3): formatting, Clippy (all features and featureless),
the cst lib tests (1380) and the grid pass. As agreed, nothing longer.

## Round 2 findings

1. **The prefix list was lost when the parser starts over.** `Parser::new`
   now takes the lex filter's `adjacent_prefix_ops` and the stop height as
   arguments. `restart` passes its own on, so no parser can be built
   without them. Nothing else was set after `new`.
   - New test `a_redone_parse_reads_prefix_operators_as_the_first`: 70
     nested modules and 340 repeats of ` -x a b`, which forces a second
     parse (two depth attempts). No `-` may read as a subtraction.
   - New test `an_operator_reads_the_same_in_a_redone_parse`: 72 operator
     cells (6 lefts × 12 operators × 2 spacings) as `let c = …` at the top
     of that file. Each must give the same nodes and tokens as the cell
     parsed alone, so it catches any filter fact that a restart drops.
   - Undo check: with `restart` passing an empty list, both tests fail
     (`f<int>-x` reads otherwise).
2. **The grid hid a prefix difference behind a verdict difference.** Each
   cell now carries both facts: the outcome (`we-accept`, `we-reject`,
   `tree`) and whether the prefix reading differs. The manifest line joins
   whichever differ. Regenerating added no line, so none was hidden.
   - It removed 60 lines: every `.!` cell outside a close. `.!` is a
     prefix operator whose spelling F# rejects with FS1208, and since #1639
     merged we report FS1208 too, so both sides reject.
3. **`tools/cst-grid-base.sh` didn't build.** The grid is behind a new
   test-only marker feature, `filter-prefix-record`, declared in
   `Cargo.toml` and turned on by the self-reference in
   `[dev-dependencies]`, as `fsyacc_units.rs` is. I ran `bash tools/cst-grid-base.sh origin/main`:
   it builds and every grid writes its base (exit 0). I then restored the
   base files it rewrote, which had moved only because main has moved since
   they were last written.

## Checks on `bb63343` (round 2)

| command | result |
|---|---|
| `cargo fmt --all -- --check` | pass |
| `cargo clippy -p borzoi-cst --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` (featureless) | pass |
| strict rustdoc for cst, featureless and `--all-features` | pass |
| `cargo test -p borzoi-cst` | lib 1380, `all` 4360, doc 17: all pass |

Left to CI, as agreed: the workspace clippy, the sema and lsp tests, the
sweeps and `project-corpus-gate.sh`. The round-1 results for `f00c30f`
are below.

# Round 1 (for `f00c30f`)

## The finding

`let b = $"abc"B+getBytes()`: F#'s lexer reports FS3377 and turns the
string into a `BYTEARRAY`. That ends an atomic expression, so the `+` is
an addition. We read a prefix and added an FS0597. I confirmed with
`fcs-dump tokens-filtered` that F# makes a `ByteArray` of every
byte-suffixed interpolation: bare, the closing piece after a hole
(`}b"B`), triple-quoted and verbatim (`$@`, `@$`). Those are exactly our
four `*Bytes` token kinds, which `kind_is_atomic_expr_end` now includes.
With `$$"""…"""B` the `B` is a separate name in F#, and we agree.

## Checking the rest of `isAtomicExprEndToken`

Compared with F#'s list (LexFilter.fs:407), ours lacked only `BYTEARRAY`.
Ordinary byte strings are already `String` for us, and our one extra
entry, `MalformedNumeric`, is F#'s repaired `INT32`. To make this
systematic rather than read once, the grid now compares the prefix decision
itself in every cell, including files F# rejects. That decision is our
`FilterRun::adjacent_prefix_ops` against F#'s `ADJACENT_PREFIX_OP`
terminals, plus a sign F# joins to a number. Until now the grid compared
trees only when both sides accepted, which is why it missed this. The
grid also has new left-hand sides that F#'s lexer repairs: all seven
byte-suffixed interpolation forms, `300uy`, `0x`, `1e`, `"\u0100"B`,
`'\999'`, `process`, and the non-atomic `(*)`, `__LINE__`, `base`,
`1..`, `x!`, `x#` and `` ` ``.

- Before the fix: 168 cells differ in the prefix decision, 24 for each of
  the seven byte-suffixed forms (the tight spacing). After it: none.
- A unit test beside the existing byte-interpolation ones
  (`plus_after_byte_interp_is_an_addition`, bare and triple) fails without
  the fix with the extra FS0597, and passes with it. The form with a hole
  isn't in it, because there F# also reports FS0010 and we don't. That
  difference was already known (`byte_interp_with_fill_emits_error`).

## What's pinned rather than fixed (all files F# rejects)

- **`x#-x`, `` `-x ``** (tight; 48 cells): F#'s lexer repairs `x#` and a
  lone backtick into one IDENT (lex.fsl:364, 729-737). That's an atomic
  end, so F# reads infix. Our lexer splits `x#` into a name and `#`, and
  doesn't read `` ` `` as a name, so we read a prefix. On main the parser
  read infix by accident, because it treated every token as an atomic end.
  This branch makes the parser use the lex filter's answer, so the lexer
  gap now shows. The fix belongs in the lexer (the `ident '!'`/`ident '#'`
  gap that `parser/mod.rs` already records). The grid names these lefts
  (`SPLIT_BY_OUR_LEXER`) and fails once they agree. **Worth an issue.**
- **`x!`** (50 cells): we accept and F# rejects (FS1141), the same gap. The
  prefix decision agrees. It's the same on main.
- **`'\999'`** (87 cells): we accept and F# rejects ("This is not a valid
  character literal"). Our lexer doesn't check a trigraph's range. Not
  about operators, and the same on main. **Worth an issue.**

## The subagent

A fresh subagent got the commit and F#'s source and tried to break it
across about 250 cases. Each case compared our prefix list, verdict and
tree with F#'s:

- every byte-suffix form;
- character and byte literals;
- every numeric suffix and malformed number;
- keywords;
- the ML operators;
- quotation and anonymous-record closers that F# splits;
- offside re-processing;
- Unicode;
- end of file;
- `#line` directives.

It found no file F# accepts where we differ. It found the `x#`/`` ` ``
prefix difference above, which this commit exposes. It also found `x!`
and `~-1` (we accept, F# rejects with FS1208), both already on main and
unrelated. I pinned `x#`, `` ` `` and `x!` in the grid. `~-1` isn't
pinned. **Worth an issue.**

## Checks on `f00c30f` (round 1)

| command | result |
|---|---|
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` (featureless) | pass |
| strict rustdoc, cst featureless and workspace `--all-features` | pass (both) |
| `cargo test -p borzoi-cst` | lib 1375 pass; `all` 4339 pass, 7 `generator::package` failed with "No space left on device" (the disk filled up); after freeing space, rerun alone: 8 of 8 pass |
| `cargo test -p borzoi-sema` | lib 374 pass; `all` 1930 pass |
| `bash tools/ci/corpus-sweeps.sh cst print sema lsp` | all pass, no manifest movement |
| `cargo test -p borzoi` (lsp) | lib 1262 pass; the `all` binary was stopped by a 2-hour time limit partway through, with no failure so far |

Left to CI: the rest of the lsp `all` tests and `project-corpus-gate.sh`.
