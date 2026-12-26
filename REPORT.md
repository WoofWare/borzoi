# Report: #1053, an uppercase-led name is .NET's Lu, Lt, Lm or Lo at Unicode 16.0

Branch `claude/uppercase-led-names-1053`: one commit, **`95370b5`**, on
`origin/main` at `bf50daf`.

## Has `main` solved it?

No. `main`'s `ident_text_leads_uppercase` (`parser/classify.rs`) still reads
Rust's `is_uppercase`, `is_lowercase` and `is_alphabetic` less hand-copied
exception lists. There is no `leads_uppercase.rs`, and no commit on `main`
since the overnight run touches the classifier.

## The port

`git cherry-pick 859d13276` (from `origin/claude/night/train-cst`).

**One conflict**, in `crates/cst/tests/all/parser_diff_let_bindings.rs`. Since
the overnight run, #951 (#1836) added its `LET_WITHOUT_IN` grid at the same
place as this commit's tests, and widened the imports. I took the union of
the imports (`normalised_ast::{self, NormalisedDecl, NormalisedPat,
NormalisedRoot}` beside `main`'s `assert_asts_match_projecting` and
`par_map`) and kept both sets of tests.

**Does the argument still hold?** The claim is about one function,
`ident_text_leads_uppercase`, and its callers. On `main` it is unchanged
apart from where it sits in the file. Every caller still goes through it
(through `ident_leads_uppercase` for the public one). The BMP differential
passes against today's FCS oracle, 0 divergent of 63,484 characters.

## The review (P3): the BMP differential needs a row in `boundaries.tsv`

The overnight commit said the file "has no generator marker, so
boundaries.tsv needs no row". That much is true of CI:
`hostile::coverage::scan` finds generators by markers (proptest, the
hand-rolled RNGs, the perturbation engines, a `_grid`/`_sweep` name), and
this file has none, so the lint would not fail. But `AGENTS.md` asks for a
row for each generative differential, and `coverage.rs` says a grid built
from loops over tables "can be given a row by hand".

So the finding is real as a policy point, not as a CI failure. On `main` the
file already has a `not-applicable` row, added by #951, but its reason
describes only the `let`-without-`in` grid. I widened that reason to name the
every-BMP-character sweep too (each character drawn, so no hostile alphabet
applies). No new row, since a path may have only one.

## Mutation

I made `ident_text_leads_uppercase` answer U+0295 from Rust's properties
(`is_alphabetic() && !is_lowercase()`, which says upper-case at Unicode 17)
instead of the table. Three tests failed:
- `parser::leads_uppercase::tests::unicode_16_categories_decide` (unit);
- `parser_diff_let_bindings::diff_ast_let_quoted_unicode_16_lower_letter_value_head`
  (FCS);
- `parser_diff_let_bindings::diff_ast_let_quoted_head_every_bmp_character`
  (FCS, naming U+0295).

Restored. I did not repeat the overnight commit's "lower bound removed"
mutation.

## Commands and results

All under `nix develop --command`; tests under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

| command | result |
|---|---|
| `cargo fmt --check` | clean |
| `cargo test -p borzoi-cst -- leads_uppercase parser_diff_let_bindings:: parser_diff_active_patterns::` | lib 2 passed; all 271 passed |
| the mutation above (`--no-fail-fast`) | 3 FAILED as described |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings`; `cargo clippy -p borzoi-cst --lib -- -D warnings` | clean, both |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps [--all-features] --document-private-items -p borzoi-cst` | clean, both |
| `cargo test -p borzoi-cst -p borzoi-print -p borzoi-sema` | cst lib 1349, all 4174 (71 ignored); print 55 + 5; sema lib 370, all 1924 (40 ignored) |
| `bash tools/ci/corpus-sweeps.sh cst sema` | all 21 steps ok; no manifest moved |

## Not checked

- The whole-project gate and `cargo test -p borzoi`.
- The classifier for a .NET runtime at another Unicode version (the claim
  is .NET 10's, as the oracle runs).
- `crates/print`'s name rules, left alone as in the overnight commit (#1053
  suggests a follow-up).

## For the reviewer

- `leads_uppercase.rs` is 1,000 lines of ranges printed from .NET. The unit
  test pins its shape (sorted, disjoint, BMP); the FCS sweep pins every
  value.
- The trailer is `Co-Authored-By: Claude Opus 5.5`, the model this session
  runs as.
