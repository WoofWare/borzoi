# Report: #2257, as Logos's `state_machine_codegen` (your question answered: the switch)

Commit: **`e333098`** on `claude/identifiers-in-a-loop-2257` (force-pushed
over `89722b4`), one commit on `main` `440c578`, author
`Claude <noreply@anthropic.com>`. 1346 (`6f66f92`) sits on it, and 1059
(`3d22024`) on 1346.

**Which: the switch.** It fixes the overflow and changes no token. Its cost
is about what my loops cost: 0.5 points more in instructions. Release builds
of `borzoi-cst` also take about 10 s longer. Both sets of numbers are in the
message, as you asked.

## Your four measurements (on `main` `440c578`, with only the `Cargo.toml` line changed)

1. **The overflow.** A scratch probe (not committed) parsed, in a debug
   build with full debug information on the test's own 2 MB thread, every
   shape at 25,000, 100,000 and 300,000 characters: the 16 places, plus
   1346's `let x = ٣'…` and `let x = 1…`, with runs of `a`, `é`, `中`,
   `aé中_'1`, `٣` and `３`. **None overflowed.** On `main` without the
   feature, `let x = 1 // é…` overflows at 25,000. As a mutation, the
   committed `long_runs_lex_in_linear_work` with the feature turned off
   overflows.
2. **The cost in release**, from `parse_bench` over the 6,761 UTF-8 corpus
   files, with callgrind for instructions and dhat for allocations:

   | | `main` `440c578` | switch | my loops (`89722b4`, against `a127902`) |
   |---|---|---|---|
   | instructions, one codegen unit | 66,125,139,253 | 67,180,565,572 (**+1.6%**) | +1.07% |
   | instructions, default profile | 63,982,244,001 | 65,628,284,991 (**+2.6%**) | +2.0% |
   | allocations | 9,709,099 blocks | identical | identical |
   | wall time per pass (one codegen unit) | 11.2 / 10.4 / 10.4 s | 10.0 / 9.9 / 10.3 s | within noise |

3. **The tokens.** The scratch dump of `main` and of the switch is
   byte-identical (`cmp`): 6,758 UTF-8 corpus files and 1,523,712
   generated texts, 24 shapes over every BMP scalar.
4. **Compile time** of `borzoi-cst` (the lib, rebuilt after touching its
   sources, twice each):

   | | `main` | switch |
   |---|---|---|
   | release | 23.5 s, 23.4 s | 33.2 s, 34.7 s (**+45%**) |
   | debug | 2.7 s, 2.7 s | 2.4 s, 2.4 s |

   The first measurement run gave nonsense compile times and filled the
   disk. These are the rerun's.

## What the commit is

- The `Cargo.toml` line, with a comment saying why.
- `lexer::work` (a `cfg(test)` count of the bytes Logos matched) and one
  line in the driver to feed it.
- `lexer::tests::long_runs_lex_in_linear_work`: 16 places, runs of 25,000
  and 100,000, on the test's own thread, linear in work.
- The hostile rows: identifiers of 100,000 `a`, `é` or `中` and of mixed
  characters, a line comment, and a backticked module name. Also
  `AppendRun`, and `hostile::source::draw` (a dimension, then one of its
  entries), used by the source sweeps, the lsp's `document_symbol` and the
  harness's `fcs_position`.

**Manifest movement.** `fsyacc_hostile.txt`, from `fsyacc_engine`'s
hostile sweep, which is new on `main`, loses two entries and gains one.
All three are "not-compared: may hold a line directive". Its generated pass
now draws through `draw`, so other texts take the line-directive rows; no
graded result moved. I regenerated it with `BORZOI_UPDATE_MANIFESTS=1`.

The loops, the one-character rules, `read_on`, `scan_backticks`, and the
tests that held them to one-rule references are gone. In 1346, `Int` is
`[\p{Nd}&&\x{0}-\x{FFFF}]+` again. `DecimalDigit` matches one character
by its nature, since `decimal_digit_len` asks it about one character.

## Mutations

| Mutant | Caught by |
|---|---|
| the feature turned off | `long_runs_lex_in_linear_work` overflows its stack |

## Commands and results

All through `nix develop --command`, with tests under `setpriv`, on the
tree of `e333098`. The build and test runs used
`CARGO_PROFILE_{DEV,TEST}_DEBUG=0`, to fit the container's memory.

| Command | Result |
|---|---|
| `cargo fmt --check` | ok |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo clippy -p borzoi-cst --lib` and `-p borzoi-oracle-harness --lib`, `-D warnings` | ok |
| `cargo doc` for `-p borzoi-cst -p borzoi-oracle-harness`, all features, and featureless `-p borzoi-cst` (`-D warnings`, private items) | ok |
| `cargo test -p borzoi-cst` | lib 1372 passed; `all` 4261 passed, 78 ignored. The first run failed on `fsyacc_hostile.txt` alone, which is regenerated as above; the test passes now |
| `cargo test -p borzoi-oracle-harness` | 262 passed, 4 ignored, and its other targets |
| `cargo test -p borzoi-print` | 55; 5 passed, 2 ignored |
| `cargo test -p borzoi --test all -- handlers_document_symbol:: path_equal_buffers:: fsharp_name_lexes_back::` | 27 passed, 1 ignored |
| `cargo test -p borzoi-sema` | lib 370 passed; `all` 1925 passed, 40 ignored |
| `bash tools/ci/corpus-sweeps.sh cst sema` | ok; parser corpus 6769 files, 5965 match, manifests unchanged; the fsyacc engine over the corpus is ok |

## Not checked

- `cargo test -p borzoi` beyond the hostile groups and `fsharp_name_lexes_back`.
- The project-corpus gate, where corpus-diff's `fcs_dump_project` draws
  the source entries. It compiles under `clippy --workspace --all-targets`.
- No codex review.

---

The earlier version of #2257, the loops, follows for reference. It is
superseded.

# Report: #2257 (Logos repeats over no Unicode class)

Commit: **`89722b4`** on `claude/identifiers-in-a-loop-2257`, one commit on
`main` `a127902`. The author is `Claude <noreply@anthropic.com>`. 1346
(`1c7eb02`) now sits on it, and 1059 (`c5d7da2`) sits on 1346.

## Release builds: the measurement you asked for

This is `main`, with a scratch probe that is not committed. It lexes
`let x = ` and then N copies of a character, on a thread of the given stack.

| Build | Character | 2 MB stack | 32 MB stack |
|---|---|---|---|
| debug | `é` | fine at 1,000, **overflows at 2,000** | fine at 10,000, **overflows at 50,000** |
| debug | `a`, `３` | fine up to 300,000 | fine up to 300,000 |
| **release** | `é`, `a` | **fine at 10,000,000** | fine at 10,000,000 |

So only debug builds overflow: every test, and the server under `cargo run`.

## The class, not the case: every Logos repetition over a Unicode class

| Rule | Can a long run reach it? | Before | Now |
|---|---|---|---|
| `Ident` (`…[ident_char]*`) | yes: any identifier | Unicode `*` | start character + ASCII `*`; the driver's loop (`ident_char_run`) reads on after an identifier, or a keyword spelt in identifier characters, that a non-ASCII identifier character follows |
| `IdentChars` (`+`), `IdentLexeme` (`*`) in `ident.rs` | yes: a malformed number's tail, and `#if` symbols (`leading_ident`) | Unicode | one-character rules, with ASCII on a fast path, in a loop |
| `LineComment` `//[^\n\r]*` and `#![^\n\r]*` | yes: `// éé…` overflowed at 25,000 | Unicode `*` | the line's ASCII; the driver reads on to the line end |
| `Whitespace` `#:[^\n\r]*` | yes: a `#:` line | Unicode `*` | the same |
| `QuotedIdent` `` ``(?:[^`\n\r\t]\|`[^`\n\r\t])+`` `` | yes: ``` ``éé…`` ``` | Unicode `+` | ASCII bodies; the driver reads every token at a backtick with a loop that is the old rule's automaton (`scan_backticks`), errors included |
| `Char` | no: one character between quotes | one character | unchanged |
| `[ \t]+`, `[0-9]+`, `Op`, `\$\$+"""`, `\r\n\|\n\|\r` | ASCII only | — | unchanged |
| block comments, strings of each kind, interpolated strings | callbacks, already loops | — | unchanged; the scaling test covers them |

There are no other `derive(Logos)` enums in the crate. 1346's own two
rules, `Int` and `DecimalDigit`, are single characters on top of this.

I tried `(?-u:…)` byte classes for the line rules first, which would have
kept Logos's own loop. Logos refuses them ("can match invalid utf8").

## No token changes

The comparison is a scratch test, not committed. It dumps the token
streams, kinds and byte spans, of this build and of `main`'s:

- every UTF-8 corpus file (6,758 of 6,769; the other 11 are not UTF-8);
- 1,523,712 generated texts: 24 shapes (`x{c}{c}y`, `let{c}`, `_{c}`,
  `{c}qz`, `q{c}z`, ``` ``a{c}`` ```, ``` ``{c} ```, `` `{c} ``,
  `// {c}x`, `#!{c}`, `#: {c}`, `(* {c} *)`, `"{c}"`, `'{c}'`,
  `#if {c}`, `1{c}`, `a.{c}`, `{c}{c}{c}`, `yield{c}!`, `#{c}`, `@{c}`,
  `${c}`, …) over every BMP scalar value.

The two outputs are byte-identical (`cmp` exit 0).

Committed tests hold the same thing:

- `lexer::ident::tests::the_identifier_is_the_one_rule_reference`: the
  lexer's identifier and `leading_ident`, against the old `Ident` rule as
  one Logos rule, over every scalar value in five positions (after `let`
  and `_` among them).
- `generated_words_lex_as_the_reference` (proptest): words of every class
  of identifier character (ASCII, two- and three-byte letters, combining
  mark, connector, format character, non-ASCII digit, letter number,
  non-BMP), after `let x = `.
- `lexer::tests::the_token_at_a_backtick_is_the_one_rule_reference`: every
  text of up to seven characters over `` ` ``, `a`, space, tab, `\n`,
  `\r`, `é` and `中`, against the old `QuotedIdent` rule, error spans
  included.
- `a_line_of_non_ascii_text_is_one_token`: `//`, `#!` and `#:` lines.
- `lexer_ident_class_grid` (against FCS), unchanged and passing.

## Scaling test and hostile sources

- `lexer::tests::long_runs_lex_in_linear_work` covers runs of 25,000 and
  100,000 characters: `a`, `é`, `中`, and `aé中_'1` mixed.
- They stand in 16 places: an identifier (alone, before and after an
  ASCII letter), `//`, `#!`, `#:`, ``` ``…`` ```, `(* *)`, `"…"`, `@"…"`,
  `"""…"""`, `$"…"`, `#if`, `#nowarn "…"`, `#foo …`, and after `'a'`.
- They parse on the test's own thread.
- Four times the run may take at most 4.4 times the counted work.
- `hostile::source` gains `AppendRun(before, run, n, after)`, and long-run
  rows for:
  - identifiers of 100,000 `a`, `é` or `中`;
  - 120,000 mixed identifier characters;
  - a line comment of 100,000 `é`;
  - a backticked module name of 100,000 `é`.

  The model test and the table's own test cover them.
- **Drawing.** Every harness that draws source mutations at random (the
  source sweeps, the lsp's `document_symbol`, the harness's
  `fcs_position`) now draws through `hostile::source::draw`. It picks a
  dimension, then one of its entries. With six more long-run entries the
  old draw, by entry, crowded out the byte-order mark and the not-text
  dimensions, and the lsp sweep failed its "generated pass reached every
  dimension" check. `hostile::sample`, which the nuget, msbuild and lsp
  name generators share, is untouched. The census manifests record
  dimensions only and did not change.

## Not slower

`parse_bench` (release) over the 6,761 UTF-8 corpus files. The first three
rows are instruction counts from callgrind.

| | `main` `a127902` | this | change |
|---|---|---|---|
| instructions, one codegen unit | 65,949,006,161 | 66,652,490,946 | **+1.07%** |
| instructions, default profile | 63,845,306,175 | 65,121,206,218 | +2.0% |
| first version, rare paths inline (default profile) | | 66,488,683,990 | +4.1% |
| allocations (dhat) | 9,709,099 blocks, 8,397,076,708 B | 9,709,099 blocks, 8,397,076,704 B | none |
| wall time per pass (3 passes, one codegen unit) | 9.50 / 9.58 / 9.49 s | 9.55 / 9.39 / 9.42 s | within noise |

The first version's +4.1% came from the new checks inline in the driver's
per-token path, not from the narrowed rules. With the old comment rules and
the new driver code it was the same 66.49G. Moving the rare paths into one
`#[cold] #[inline(never)]` function behind a test of two bytes took it back
to +2.0%.

With the default profile, a per-function diff is noise. Codegen-unit
partitioning moves inlining across the whole crate: `TreeBuilder`'s and
`flat::Builder`'s costs trade places, though no code there changed. So the
one-codegen-unit figure is the fairer one.

## Mutations

Each mutant was applied, then restored with `git checkout`. The tests run
were the cst lexer's unit tests.

| Mutant | Caught by |
|---|---|
| `Ident`'s continuation back to the Unicode class | `long_runs_lex_in_linear_work` overflows its stack |
| `//` back to `[^\n\r]*` | `long_runs_lex_in_linear_work` overflows its stack |
| no identifier read-on (`word_token` arm off) | `the_identifier_is_the_one_rule_reference`, `generated_words_lex_as_the_reference`, the class tests in `ident.rs`, `identifier_class_is_fcs_ident_char`, and the BOM test (6 tests) |
| no line read-on | `a_line_of_non_ascii_text_is_one_token` |
| backtick automaton: `` ` `` after the opener counts as a body character | `the_token_at_a_backtick_is_the_one_rule_reference` |

## Commands and results

All through `nix develop --command`, with tests under `setpriv`, on the
tree of `89722b4`; `7d0b877` differs only in its message. The build and
test runs used `CARGO_PROFILE_{DEV,TEST}_DEBUG=0`, to fit the container's
memory.

| Command | Result |
|---|---|
| `cargo fmt --check` | ok |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok, after fixing one collapsible `if`. The first run, on the first push `35406a6`, failed; `7d0b877` fixed it |
| `cargo clippy -p borzoi-cst --lib` and `-p borzoi-oracle-harness --lib`, `-D warnings` | ok |
| `cargo doc` for `-p borzoi-cst -p borzoi-oracle-harness`, all features, and featureless `-p borzoi-cst` (`-D warnings`, private items) | ok, after two fixes: a link to a private item, and a regex that rustdoc read as a footnote |
| `cargo test -p borzoi-cst` | lib 1374 passed; `all` 4237 passed, 73 ignored |
| `cargo test -p borzoi-oracle-harness` | 262 passed, 4 ignored, and its other targets |
| `cargo test -p borzoi-print` | ok |
| `cargo test -p borzoi --test all -- handlers_document_symbol:: path_equal_buffers:: fsharp_name_lexes_back::` | 27 passed, 1 ignored |
| `cargo test -p borzoi-sema` | lib 370 passed; `all` 1925 passed, 40 ignored |
| `bash tools/ci/corpus-sweeps.sh cst sema` | ok; parser corpus 6769 files, 5965 match, manifests unchanged |

## Not checked

- `cargo test -p borzoi` beyond the hostile groups and `fsharp_name_lexes_back`.
- corpus-diff's `fcs_dump_project` census, which draws source entries. It
  runs in the project-corpus gate, which I did not run. It compiles
  (`clippy --workspace --all-targets`).
- The project-corpus gate.
- No codex review.
