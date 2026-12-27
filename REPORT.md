# Report: #1419 (unclosed-`begin` key), round 4

**Commit:** `911d382b` on `claude/unclosed-begin-key-1419`, one commit on `main` at `7ba24c37`.
It starts from `48cd70b7`, the parent of `refs/reviews/claude/unclosed-begin-key-1419/3`, and keeps
both credit lines. Every check below passed on `911d382b`.

## P2: every cell's expectation is written by hand, not read off the rule

`check_begin_key(source, expect)` now takes the expectation. `Expect` has three variants:
- **`Claimed(begin)`:** that `begin` must be claimed, and no unit from it on may be reported.
- **`Declined`:** nothing may be claimed, and the verdict, offenders included, must equal the
  relation's without the key.
- **`Either(reason)`:** the grid sets no expectation, for the stated reason. The old check still
  holds either way, and these cells are counted.

**The 128 bodies of the grid.** Each is in exactly one of four hand-written lists, and
`every_body_has_a_written_expectation` checks the partition both ways.

| List | Bodies | Why |
|---|---|---|
| `MUST_BE_CLAIMED` | 87 | A whole expression after the `begin`. FCS reports FS0553 and starts its expression at the body. |
| `UNFINISHED_MUST_BE_CLAIMED` | 9 | `function`, `if a then`, `match a with`, `try`, `while a do`, `for`, `do`, `new`, `a +`. FCS starts at the body, so without the key the relation reports a false split. |
| `MUST_DECLINE` | 12 | Each with what must survive the key (below). |
| `EITHER` | 20 | 19 unfinished bodies whose start FCS's own recovery decides, plus `-?x`, whose start is in its damage. |

**`MUST_DECLINE`, with what the relation must still report with the key:**

| Body | Survives |
|---|---|
| `?x`, `?x 1` | divergent at the `Expr` at `begin`+7 (the name) |
| `begin ?x` | divergent at `begin`+13 |
| `fun x` | divergent at `begin`+6 (#1417) |
| `match a` | divergent at `begin`+12 (#1417) |
| `fun`, `match`, `struct`, `[`, `[\|`, `<@` | outside-damage (`match` and `struct` get no FS0553 at all) |
| `begin x` | exact: two nested `begin`s, and neither is claimed |

### Where the expectation comes from in each grid

**`an_earlier_error_does_not_split_an_unclosed_begin`** covers the 128 bodies, alone and after
each of the 9 earlier errors (1,280 cells):

| Expectation | Cells | Source |
|---|---|---|
| Claimed | 768 | the two claimed lists |
| Declined | 352 | `MUST_DECLINE` bodies, and every body after the two errors whose recovery takes the `begin` with it |
| Either | 160 | `EITHER` bodies; the count is asserted |

The two errors that take the `begin` are listed by hand in `ERRORS_THAT_TAKE_THE_BEGIN`:
- a stray `)`: FCS's recovery skips to the end of the file;
- an unclosed `(`: FCS reads the `begin` into its pattern.

In both cases FCS reports no FS0553.

**`a_cut_short_keyword_changes_only_what_the_key_claims`** (2,430 cells) takes each cell's
expectation from its shape. A cell is claimed (21 cells) when it has:
- one `begin`;
- nothing before it;
- a name or a keyword after it, other than `fun` and `match` (`RECOVERED_BY_FCS`).

Every other cell is declined.

**`a_declaration_moved_off_its_begin_is_reported`** now runs over `MUST_BE_CLAIMED` alone and
after each error that leaves the `begin` (696 cells), not over whatever the rule claimed.
- Every cell must be moved and reported.
- A cell the key doesn't claim fails, and so does one whose FCS start is in the damage.
- The old floor ("half the cells") is gone.

**The probe** wrote, for every cell of both grids, whether the rule claims and both verdicts.
It's not committed. Its data set the lists, and each list's doc states the reason by hand. The
lists also agree with the old behaviour on every cell, since the tests pass unchanged.

## P3: the `#if` test

`an_unclosed_begin_is_keyed_under_the_files_own_symbols` uses `begin (1)`, at the top and under
`#if COMPILED`. `begin x` would be exact without the key, because `range_audit` claims a name's
start. **Mutation:** turning the rule off in a file with `#if` fails it.

## P3: the 553 report is looked for first

In `key_unclosed_begins_at_the_begin`, `fcs_single_recovery_exprs` now runs only after a
FS0553 `begin` has been found. Otherwise the function returns at once.

## Where else the code under test said the right answer (your question)

| Test | Before | Now |
|---|---|---|
| `check_begin_key` (both grids) | the rule decided | hand expectations, above |
| `a_declaration_moved_off_its_begin_is_reported` | moved only what the rule claimed, with a floor | over the hand list; every cell must move |
| `each_kind_of_body_is_keyed_at_the_begin` | — | was already hand-listed; now also checks `MUST_DECLINE` and its survivors |
| `unclosed_begin_keys_agree_where_trees_do` | — | skips only where the trees differ (a tree comparison, not the rule), guarded by the hand list `KEYS_MUST_BE_CHECKED` |
| `each_condition_of_the_begin_key_holds`, `a_declaration_with_no_begin_keeps_its_start` | — | already hand-written (`claimed == want`, explicit offenders) |
| `diff_unclosed_begin_grid` | — | `Claim::Exact` comes from the hand-written containers |

I found nothing else of that kind.

## Mutations of the rule (each run against the group and the `#if` test)

| Mutation | Fails |
|---|---|
| no single-recovery check (claims `begin fun x`, `begin ?x`, …) | `each_kind_of_body…`, `an_earlier_error…`, `a_cut_short_keyword…`, `unclosed_begin_keys_agree…` |
| rule off in a file with `#if` | `an_unclosed_begin_is_keyed_under_the_files_own_symbols` |
| never claim | that test, plus `each_kind…`, `a_declaration_moved…`, `an_earlier_error…`, `a_cut_short…` |
| decline an unfinished `function` | `each_kind…`, `a_declaration_moved…`, `an_earlier_error…` |

## Manifests

None move.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

```
cargo fmt --check                                                     ok
cargo clippy --workspace --all-targets --all-features -- -D warnings  ok (see note)
cargo clippy -p borzoi-cst --lib -- -D warnings                       ok
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst   ok
the same, featureless                                                 ok
cargo test -p borzoi-cst --all-features (whole suite: 1354 unit, 4208 integration)   ok
bash tools/ci/corpus-sweeps.sh cst                                    ok
```

**Note on clippy.** Workspace clippy first failed in `borzoi` (`Observation::ModifiedAt` not
found). The source defines that variant, and cargo hadn't rebuilt `borzoi-msbuild`, so the cache
was stale. This followed a container restart, with the target directory shared between
checkouts. After `cargo clean -p borzoi-msbuild` it passed.
