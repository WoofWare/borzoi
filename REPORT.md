# Report: #1488, only the lexer decides where a digit separator may stand

Branch `claude/digit-separators-in-the-lexer-1488`: one commit, **`8eba6b5`**,
on `origin/main` at `bf50daf`.

## Has `main` solved it?

No. `separators_well_placed` is still on `main`, in `parser/numeric.rs`
(8 mentions), `parser/expr_atom.rs` (3) and `parser/mod.rs` (1).

## The port

`git cherry-pick 44b99db81` (from `origin/claude/night/train-cst`).

**One conflict**, in the `tests` module of `crates/cst/src/lexer/numeric.rs`.
#1892 (an `#if` condition's names are F# identifiers) has moved the
`ident_char_run` class test and its `use logos::Logos` out of this module.
I kept `main`'s side and added only the `NumericKind` the new test needs
(`use super::{NumericKind, scan_numeric};`). Nothing else in `numeric.rs`
changes, apart from the test below, as the coordinator asked (another
session is changing how non-ASCII digits are read, #1346).

**Does the argument still hold?** It rests on one invariant of
`scan_numeric`: only the malformed literal misplaces a separator. The test
checks that invariant on today's scanner, and it holds. The parser's numeric
texts are still scanner lexemes. The cst suite, which holds the parser's
literal tests (the `1_` FS1156 case among them), and the corpus sweeps both
pass.

## The review's two P3s on the test: both real, both fixed

**1. Memory.** The overnight test built 3,045,261 strings into a `Vec`
before checking any. I counted them by replicating its generator in Python:
same alphabets, depths and heads. Measured as the test binary's peak RSS
(`getrusage` of the child), running only this test:

| | peak RSS |
|---|---|
| overnight test | 300 MiB |
| new test | 13 MiB |

The new test walks depth-first in one `String` (push, recurse, pop) and
checks each text as it is built (`misplaced_separator`). It runs in about
6.5 s.

**2. Unreached suffixes.** Neither alphabet held `N`, `Z`, `Q` or `R`, and
`0x1_lf` or `0x1_LF` needs six characters after the first digit, where the
wide alphabet stops at four. My Python replication confirms none of `1N`,
`1Z`, `1Q`, `1R`, `0x1_lf` or `0x1_LF` was generated. The fix has two
parts:
- The wide alphabet gains `N Z Q R`.
- New `SUFFIXES`, every suffix in `scan_numeric`'s rule table, is crossed
  with 20 literal heads of every radix and form, separators in place and out
  (`1_0`, `1__0`, `1_`, `0x1_f`, `0x_1`, `0b1_`, `1._0`, `1e_1`, `1.0e+_1`
  and so on). Each pairing is tried whole, after a `_`, and followed by a
  digit, a `_` or a letter.

**Mutations:**
- `_N` accepted as a BigNum suffix (`scan_numeric`'s table): the new test
  fails with 430 cells (`"000_N" lexes BigNum "000_N"` …). **The overnight
  test passes with it**, which is finding 2 made concrete.
- `digits_end` taking a trailing `_` (the overnight commit's own mutation):
  the new test fails with 25,560 cells.

Both were restored.

## Commands and results

All under `nix develop --command`; tests under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

| command | result |
|---|---|
| Python replication of the overnight generator | 3,045,261 strings; `1N` … `0x1_LF` not among them |
| the test binary, `only_the_malformed_literal_misplaces_a_separator`, new and overnight | ok, 13 MiB and 300 MiB peak |
| the two mutations | as above |
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings`; `cargo clippy -p borzoi-cst --lib -- -D warnings` | clean, both |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps [--all-features] --document-private-items -p borzoi-cst` | clean, both |
| `cargo test -p borzoi-cst -p borzoi-print -p borzoi-sema` | cst lib 1348, all 4171 (71 ignored); print 55 + 5; sema lib 370, all 1924 (40 ignored) |
| `bash tools/ci/corpus-sweeps.sh cst sema` | all 21 steps ok; no manifest moved |

## Not checked

- The whole-project gate and `cargo test -p borzoi`.
- I did not re-run the overnight commit's second mutation (the binary digit
  test accepting `_`).

The trailer is `Co-Authored-By: Claude Opus 5.5`, the model this session
runs as.
