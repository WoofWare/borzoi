# Report: 2d round 4, FsYacc's engine (#2)

**Branch: `claude/fsyacc-engine-port`** (the new name), one commit `1cfb6b88` on `main` at
`1880a1e7`. It starts from `17b734f4`, the parent of `refs/reviews/claude/fsyacc-engine-port/1`, and
keeps both credit lines. It was pushed with a lease over your `6b7d8b97`.

## P2: a report inside a returned function was called "value-dependent"

As you asked, this doesn't track the functions. It renames the category to say why we decline.

**The rename:**

| Was | Now |
|---|---|
| `Reports::DependsOnValues` | `Reports::NoClaim` |
| `Reports::UnlessError { value_dependent, .. }` | `{ no_claim, .. }` |
| `Run::value_dependent` | `Run::no_claim` |
| `a_deprecated_operator_name_is_value_dependent` | `a_deprecated_operator_name_makes_no_claim` |
| `value-dependent(…)` column in `fsyacc_corpus.txt` | `no-claim(…)` |

**The wording,** in the generated header of `verdict.rs` and on `classify`, `Run::no_claim`,
`Graded::Unrejected` and the corpus test's doc: "makes no claim: its report depends on values the
engine does not compute (parsed values, the compiler's settings, the language version), or stands
inside a function the action returns".

**What moved, all of it renames:**
- `verdict.rs`: the same 372 entries under the new names, and the header.
- `fsyacc_corpus.txt`: every line with a column, because of the column's name.
  - With `value-dependent(` read as `no-claim(`, the old and new files are identical, which I
    checked with `diff`.
  - So none of the 139 unrejected pins moves.

**New test, `a_report_in_a_returned_function_makes_no_claim`:**
- It pins the reviewer's two sources as "no claim, though F# rejects":
  - `while true` (FS3122, `whileExprCore: declExpr recover`);
  - `let x = a.` (FS0599, the empty `atomicExprQualification`).
- Each is graded `Unrejected`, naming that production.
- The doc gives the reason: the report stands inside the function the action returns, which the
  production that applies it calls.
- An analysis that follows those functions would fail this test, and so move a line.

## The count you asked for

**Of the 157 productions that make no claim, 7 report only inside a function the action returns,
where the grammar alone decides the report:**

| Production | Inside the function |
|---|---|
| 441 `hardwhiteDefnBindingsTerminator: recover` | always |
| 760 `whileExprCore: declExpr doToken typedSequentialExprBlock recover` | unless `$4` came through `error` |
| 762 `whileExprCore: declExpr recover` | always |
| 763 `whileExprCore: recover` | unless … |
| 850 `atomicExprQualification: GLOBAL` | always |
| 851 `atomicExprQualification:` (empty) | always |
| 852 `atomicExprQualification: recover` | always |

**How I counted.** A throwaway probe (not committed) used the classifier's own rules, with the
returned function's body column standing in for the action's.
- It counted a production when every report call in the action lies in that body and would be
  "always" or "unless" there. The body starts after a line that ends `fun … ->`.
- 33 other no-claim actions also contain a `fun`. I read 7 of them (200, 259, 261, 380, 388, 430,
  854), and each one's report really does turn on values: `Option.isSome $2`, a `match` on a
  parsed value, `isNilOrSingleton binds`.
- I haven't read the other 26, so 7 is a floor with a heuristic behind it, not an exact count.

**Of the 139 unrejected corpus files, 10 name one of those 7 in their `no-claim` list:**
- `E_MissingQualification.fs`
- `E_TryFinallyIncompleteStructuredConstruct.fs`
- `while_cond01.fs`
- `Record - Field 01/02/03/04/07.fs`
- `IncompleteLongIdent 01/02.fs`

Each pin's FCS errors are exactly the closure's report: `fcs(FS0599)` alone, or `fcs(FS3122)`
alone for `while_cond01.fs`. So all 10 would very likely be settled, provided the applying
production always calls the function. For `atomicExprQualification` the qualified-expression
rules do; I haven't checked every caller.

`Field 03` and `Field 04` are `may-raise(true)`, but a rejection is still claimed there.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

```
cargo fmt --check                                                     ok
cargo clippy --workspace --all-targets --all-features -- -D warnings  ok
cargo clippy -p borzoi-cst --lib -- -D warnings                       ok
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst   ok
the same, featureless                                                 ok
cargo test -p borzoi-cst --all-features (whole suite: 1369 unit, 4227 integration)   ok
bash tools/ci/corpus-sweeps.sh cst                                    ok
tools/cst-grid-base.sh 1880a1e7                                       ok (9 bases written, reverted)
```

The first gate run ran out of disk, because the shared target's incremental cache had reached
33 GB. I removed it and reran everything with `CARGO_INCREMENTAL=0`. The results above are from
the rerun.

## 2e

`claude/fsyacc-units-2e` is pushed at `52541897`, on round 3 (`6b7d8b97`), and its gate was green
there. I'll rebase it onto `1cfb6b88`, answer the 1419 question with it, and report on
`claude/cloud-report/2e`.
