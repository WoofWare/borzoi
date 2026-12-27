# Report: #1055 on the new `main`, a record field named by an operator or a `base` path

Branch `claude/operator-record-fields-1055`: one commit, **`a202c43`**, on
`origin/main` at `edcfcac` (#2247, a record field cut short at its own `}`
takes nothing past it). `edcfcac`'s tree is the same as `ff866fa1b`'s,
the commit I checked against first, so every base below is `main`'s parser.

## What changed since the last report

1. **Rebased** onto #2247: 0f5b775 on ff866fa1b, now on `edcfcac`.
   `parse_record_field` is #2247's; 1055 splits it into the name and
   `parse_record_field_value`, so an operator-named field cut short at the
   brace's `}` takes #2247's in-place error and reads nothing past it.
2. **The `}` guard is gone.** `operator_field_name_end` turned away a name
   whose `=` had the brace's `}` straight after it (`{ (+) = }`), to keep
   `main`'s computation-expression reading. With #2247 beneath it that guard
   only lost fields. The widened grid showed 1,296 fields FCS has that we
   didn't, all from it. Without the guard the grid loses no field. No line
   moves in any other recovery grid, and the brace-body grid passes.
   **Mutation:** putting the guard back fails the grid, adding the 1,296
   `loses field@…` lines.
3. **The operator-field grid has #2247's dimensions** (details below).

## The questions asked first

Run on FCS, this branch, `ff866fa1b` and `main` before #2247:

| probe | FCS | this branch | base |
|---|---|---|---|
| `{ (+) =⏎ let! q = g⏎ q }` | accepts, a record, 1 field | the same | 4 errors, no record, loses `x` |
| `{ (+) = b; c = } + y⏎let z = 2` | 1 record, 2 fields, keeps `x`, `z` | the same | |
| `{ (+) = b; c =⏎ }` | a record, 2 fields, keeps `z` | the same | |
| `{ A = { M.(+) = b; c =⏎ }; B = 1 }` | 2 records, 4 fields | the same | 1 record, 2 fields |

The `let!` value: the review said F# rejects it. FCS's parser accepts it,
and so does this branch now.

## The operator-field grid

`crates/cst/tests/all/parser_diff_operator_field_grid.rs`:

- **Heads**: `(+)`, `(*)`, `(|A|_|)`, `M.(+)`, `a.( * )`, `base.X`, `(&)`,
  `( & )`.
- **Openers**: `seq {` and `{`.
- **Values**: `b`, nothing, `b; B = c`, `b; B =`, `b; c`, `b; c d`, `b;`,
  an offside `b`, `b⏎ c`. With `@` for a line break at the first field's
  column: `b@c = d`, `b@c =`, `b@c`.
- **Closers**: `}` on the field's line, or on the next line at the brace's
  column, two left of it, or two right of it.
- **Outers**: alone, or as the first field's value of `{ A = … ; B = 1 }`.
- **Followers**: nothing, ` y`, ` + y`, `⏎  + y`.
- **Cuts** at every token end, and 7 surroundings, as before.

**Size.** All eight heads with every dimension made a 12 MB base file, so
only `(+)`, `M.(+)` and `base.X` take the next-line closers, the outer
record, the `@` values and the line-breaking follower. The other five keep
the same-line `}` alone. The record inside another is graded whole: its cuts
are the plain brace's, unclosed. The base file is 3.8 MB (35,490 lines), and
the record-field grid's is 2.2 MB.

**Graded per cell**, from one FCS answer and one parse:
- the verdict, and the tree where both accept;
- each declaration FCS keeps that we lose;
- **each record field FCS has that we don't**, by where its name starts
  (`fields_lost`, as in #2247's grid);
- **no field reads past its own record's `}`** (asserted, as in #2247's
  grid).

The field position needed one change for operator names. FCS starts
`(+)`'s ident at the `+` and `( * )`'s at the `*`. It reads `(*)` as one
token, so that one starts at the `(`. Our tree splits all of them into
`(`, op, `)`. So a field counts as ours at its first token, or at the token
after it when that is a `(`. With only the second rule, every `(*)` field
read as lost. That was the measuring error behind the first count.

| | base (`main`, = `ff866fa1b`) | this branch |
|---|---|---|
| differs from FCS, which accepts it | in 5,640 "differs" lines | **0** |
| differs from FCS, which rejects it | (same) | **0** |
| a field FCS has that we lose | 25,626 | **0** |
| a declaration FCS keeps that we lose | (in base) | 4,020, **every one also in the base** |
| a field past its record's `}` | — | **0** (asserted) |

The 4,020 shared losses are the plain-name record's. For example, in
`let x = { (+) = b }⏎  + y⏎do ()` the plain twin `{ a = b }` loses the
same `Expr@19` in `record_field_grid.txt`. No new loss, so no
`accepted.txt` was needed.

**Against `main`'s other bases.** `tools/cst-grid-base.sh` rewrote every
grid's base from `ff866fa1b`. I ran the nine recovery grids
(`parser_diff_recovery`, `decl_sequence`, `module_recover`, `unfinished`,
`record_field`, `brace_field_equals`, `operator_field`, `glued_brack_pat`,
`brace_body`) against those bases, after the rebase: 75 passed, 0 failed.
That's no worse than #2247 anywhere, and no line moved in their manifests.
Then I restored the other base files; only `operator_field_grid.base.txt`
is in the commit.

## The random search

The same harness as #2247's (seed 1055, 20,000 cases, 1 to 3 edits
weighted near `{ } = ; with`, a line break before `}` in half of the
line-break edits). Seeds are the grid seeds with plain, operator,
active-pattern and `base` heads, now also with the `}` on the next line (at
the field's column and two left), each alone and inside `{ A = …; B = 1 }`,
plus 1,500 corpus windows. FCS, `main` (= `ff866fa1b`) and this branch were
compared on verdicts, trees, declarations and record fields (the same
field-position rule as the grid).

| | count |
|---|---|
| FCS accepts | 2,596 |
| valid, newly rejected | **0** |
| valid, another tree | **0** |
| valid, now FCS's tree | 1,058 |
| broken, newly accepted | **0** |
| broken, newly rejected as FCS rejects | 340 |
| something newly kept | 5,089 |
| something newly lost | **7** |

**The 7, all in code FCS rejects.** In each, the base kept the thing only
by not reading the operator-named brace as a record. I ran the same source
with a plain name on both parsers. On the base, the plain twin loses the
same thing. On this branch, the twins agree exactly on errors, declarations,
records and fields:

| probe | base, operator | base, plain | branch, operator = plain |
|---|---|---|---|
| `{ (*) = b; c⏎ let ⏎ }⏎    let z = 2⏎let y = 3` | 7 errors, keeps `y`, 0 records | 5 errors, loses `y` | 5 errors, loses `y`, 1 record, 2 fields |
| `{ M.(+) = b; c == ⏎ }⏎    let z = 2⏎let y = 3` | keeps `z`, 0 records | loses `z` | loses `z`, 1 record, 2 fields |
| `{ A = seq { base.X = = b; c = }; B = 1 }` | 1 record, 2 fields | 2 records, 3 fields | 2 records, 3 fields (FCS: 2, 3) |
| `{ A = { (+) = = b; c = }; B = 1 }` | 1 record, 2 fields | 2 records, 3 fields | 2 records, 3 fields (FCS: 2, 3) |

Two classes:

1. **An indented `let`, and the declaration after it, lost after a broken
   later field** (4 cases). This is WoofWare/borzoi#1493 (a cleanly parsed
   module let's block close loses the next declaration after an indented raw
   let). Smallest:
   `module M⏎let a = 1⏎let x = { M.(+) = b; c == ⏎      }⏎    let z = 2⏎let y = 3`
   (loses `let z`).
2. **A field at a different place from FCS's, in a record inside another
   whose first field has a stray `=`** (3 cases). We have as many records and
   fields as FCS, but one field isn't where FCS's is. That's a loss inside a
   kept declaration, WoofWare/borzoi#2249's class. I found no open issue for
   this exact shape. Smallest:
   `module M⏎let a = 1⏎let x = { A = seq { base.X = = b; c = }; B = 1 }⏎;⏎let z ==  2`.

The commit message lists both, with these examples.

## Commands and results

All under `nix develop --command`; tests under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

| command | result |
|---|---|
| `tools/cst-grid-base.sh ff866fa1b` (3 runs) | 1st: 12 MB base, all heads wide, so I narrowed; 2nd: before the field-position fix; 3rd: the committed base |
| the nine recovery grids, `ff866fa1b` bases, before the guard came out | operator grid only: 5,524 new manifest lines, 0 worse than base, 0 reaching; the rest ok |
| operator grid, after the field-position fix, then without the guard | 5,723 → 5,319 lines; then 1,296 removed, 0 added; 4,020 lines, all in base |
| the nine recovery grids, `main` (= `ff866fa1b`) bases, after the rebase | 75 passed, 0 failed |
| random search, branch and `ff866fa1b` | above |
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` | clean |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps [--all-features] --document-private-items -p borzoi-cst` | clean, both |
| `cargo test -p borzoi-cst` | lib 1371; all 4237 (73 ignored) |
| `cargo test -p borzoi-print` | 55 passed |
| `cargo test -p borzoi-sema` | lib 370; all 1925 (40 ignored) |
| `cargo test -p borzoi` | 1222 (5 ignored), 787 (29 ignored), and the small binaries, all ok |
| `bash tools/ci/corpus-sweeps.sh cst sema` | cst: all 14 steps ok. sema: resolve-corpus, attr-resolution, silent-region, auto-open-member, infer-corpus-diff, infer-corpus-dump ok; the run hit the 2-hour limit in infer-incremental. infer-incremental and infer-extension-damage are rerunning; this report will be updated |

The tests and sweeps ran on `ef20b36` (on `ff866fa1b`); the rebase onto
`edcfcac` changed no file (`git diff ef20b36 HEAD` is empty).

The disk filled once (I cleared the old grid-base target and stale test
binaries, then reran).

## Not checked

- The whole-project gate (`tools/ci/project-corpus-gate.sh`).
- `{ (<@ @>) = b }`, which waits for #1057.
- The wide dimensions on the five narrow heads. They take the same
  `operator_field_name_end` path as `(+)`, but only `(+)`, `M.(+)` and
  `base.X` are graded with a next-line `}` or inside another record.
