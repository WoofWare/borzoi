# Report: #1055, a record field can be named by an operator or a `base` path

Branch `claude/operator-record-fields-1055`: one commit, **`573a6d1`**, on
1054's narrowed commit `93dabc5` (#2166). See "Round 2" at the end. It was
first `399ddfc` on `origin/main` at `87e54e3`. The coordinator asked for this branch to sit on
`main`, not on 1054 (whose narrowed version no longer has a record path for
this to build on).

## The port

I cherry-picked the overnight `e3869169b`, first onto the old 1054. When the
coordinator moved 1055 onto `main`, I cherry-picked that port onto
`origin/main`.

**Conflicts.** The commit was written on top of 1054's record path, so:

- **`expr_atom.rs`**: I kept 1055's `operator_field_name_end` and
  `parse_record_operator_field_name`, and dropped the 1054 helpers that came
  with them (`field_equals_follows`, `is_long_ident_head`).
- **`parse_record_field_value`**: 1055 calls this half of
  `parse_record_field`, which 1054 had split off. I split `main`'s
  `parse_record_field` the same way: the name, then
  `parse_record_field_value`.
- **`control_flow.rs`**: kept 1055's two unit tests
  (`record_first_field_named_by_operator_or_base`,
  `record_later_field_named_by_operator_is_an_error`) and dropped 1054's.
- **`parser_diff_brace_body_grid.rs`**: kept `main`'s `sweep` (with its
  known-cells list) and `KNOWN_CONTEXT`, which still pins #1054's FS0609
  cells on `main`. 1055's `FIRST_EXPRS` sweep would grade those FS0609 heads,
  so I added a test that crosses only the operator-named heads with 1055's
  `FIRST_CONTEXTS` (`diff_brace_body_operator_field_names`). My first
  resolution kept `main`'s `sweep` signature but 1055's body, which ignored
  the known list. The grid caught it (22 known cells reported), and I
  restored `main`'s `sweep` whole.
- **1054's grid** (`parser_diff_brace_field_equals_grid`) isn't on `main`,
  so 1055 has its own (below).

**Does the argument still hold?** The classifier path it adds sits before
`main`'s plain-path record check, and `main`'s #2080 `( & )` rule sits in
`paren_op_value_len_at`, which the name reader calls. Both still fit. Every
brace-body grid test passes.

**`{ (<@ @>) = b }`** is left out, as the coordinator asked: it needs #1057's
quotation names, which are parked.

## The findings (from the overnight review)

### [P2] Raw adjacency between `(` and the operator: real, fixed in the shared helper

**Reproduced.** A new family, `an_operator_name_takes_no_token_past_a_swallowed_closer`,
generates a brace inside parentheses:
- inners `()`, `(a)`, `a`, `(f a)`, `[a]`;
- operators `..`, `+`, `*`, `&`, `.. ..`, `|A|_|`, `|>`;
- four hosts: `let x = (builder { @ } #) = b`, `(seq { @ } #)`,
  `f (builder { @ } #) = b`, and a spaced `)`.

That is 140 cells. On the port, 4 diverged, all with the inner `()` and
`..`: `(builder { () } ..) = b` and its siblings are rejected while FCS
accepts them.

**Fix.** `paren_op_value_len_at` now requires the operator's first token to be
the next significant raw token after the `(`, as the finding suggested. So the
expression fallback and every other caller respect the same boundary. The
140 cells pass, and so do the cst suite and the corpus sweeps (below).
**Mutation:** without the check, the same 4 cells fail.

### [P2] `( & )` is not an operator name: already answered by `main`

`main`'s #2080 (`( & )` names an operator only when the `&` touches the `)`)
lives in `paren_op_value_len_at`, which this change's name reader calls. I
added `(&)`, `( & )` and `M.(&)` to the brace-body grid's operator-named
heads, and `(&)` and `( & )` to the recovery grid. Every cell agrees with
FCS's verdict, and its tree where both accept. No code change was needed.

### [P2] A field with no value reads on past its `}`: real, narrowed to keep `main`'s reading

**Reproduced** on the port stacked on the old 1054: `let x = seq { (+) = } y`,
"the brace's node runs past its `}`" (1054's `a_missing_value…` test, with
1055's heads).

**Fix**, as the coordinator directed ("keep what `main` does there"):
`operator_field_name_end` doesn't take an `=` whose next significant raw
token is `}`. Such a brace keeps `main`'s reading (a computation expression).
**Mutation:** without that guard, the recovery grid fails.

## The recovery grid

New: `crates/cst/tests/all/parser_diff_operator_field_grid.rs`.
- **Heads**: `(+)`, `(*)`, `(|A|_|)`, `M.(+)`, `a.( * )`, `base.X`, `(&)`,
  `( & )`, and the plain name `a` as a control.
- **Openers**: `seq {` and a bare `{`.
- **Values**: `b`, nothing, `b; B = c`, `b; B =`, `b; c`, an offside `b`.
- **Followers**: nothing, ` y`, ` + y`.
- **Cuts at every token end** (`borzoi_cst::lexer::lex`).
- **7 surroundings**: a stray `;` line, a `do ()`, and two with an indented
  `let` among them.

It pins every cell that differs from FCS (verdict, or tree where both accept)
and every declaration FCS keeps that we lose (not the header). The base is
`main`'s parser over the same cells (`tools/cst-grid-base.sh`, now listing
this grid).

| | `main` (base) | this branch |
|---|---|---|
| differs from FCS, which accepts it | 504 | 0 |
| differs from FCS, which rejects it | 168 | 0 |
| loses a declaration | 244 | 412 |

**The 168 extra losses** are each a broken later field before an indented
`let` in a record named by an operator. For example,
`let x = seq { (+) = b; c }⏎    let z = 2` loses `z`. On `main` that brace is
a computation expression with no error, so `z` survives. Now it is the record
FCS reads, and the tail's error makes the binding unclean.

Following the coordinator's rule, I compared each with the nearest
construct `main` already reads: the same cell with the plain name `a`.
`main` loses the same declaration there, with the key shifted by the name's
length:

| source | `main` | this branch |
|---|---|---|
| `let x = seq { a = b; c }⏎    let z = 2` | loses `z` | loses `z` |
| `let x = seq { (+) = b; c }⏎    let z = 2` | keeps `z` (an equality, no error) | loses `z` |

So it is `main`'s plain-record recovery gap, now reached because the change
reads the record FCS reads. I didn't add a recovery rule. The grid accepts a
loss over `main` only when the plain-name twin of its cell loses the same
unit (`plain_twin`, passed as `check_no_worse_than_base`'s accepted list),
and fails on any other. **Whether 1055 should wait for the parser tables
because of these, as 1057 does, is the coordinator's call.**

The cells FCS rejects, under the coordinator's second rule ("an error for
valid-looking code that F# rejects changes no tree"): this change adds no
such error. The tree it changes is the valid record's, and the broken
remainders of those braces recover as the plain-name record's do.

## The recovery sweep's moved line

`recovery_sweep::recovered_trees_match_fcs_under_deletion` moved one line, in
the good direction:
`tests/service/data/SyntaxTree/Member/MemberWithInlineKeyword.fs@37 token`
went from `outside-damage 1/1/2` to `exact 1/1/2`. With the `(` at byte 37
deleted, the file reads `member inline x.Y () = )`. The lex filter swallows
the `)` of `()`, so `main`'s `paren_op_value_len_at` saw the `(` followed by
the `=` and then the stray `)`, and read `( ) = )` as the operator name
`(=)`. The raw-adjacency check refuses that, since the token after the `(` is
`)`, and the recovered tree is now FCS's. It is the adjacency finding's
class, met in the corpus. I regenerated the line
(`BORZOI_UPDATE_MANIFESTS=1 … recovery_sweep:: -- --ignored`, 3 passed) and
mentioned it in the commit message.

## Mutations

- **Raw-adjacency check taken out of `paren_op_value_len_at`**: 4 of 140
  swallowed-closer cells fail.
- **The `}` guard taken out of `operator_field_name_end`**: the recovery
  grid fails.
- I did not re-run the overnight commit's three other mutations
  (classifier route, bare-`base` guard, the adjacency check inside
  `operator_field_name_end`).

## Commands and results

All under `nix develop --command`; tests under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

| command | result |
|---|---|
| grids on the port stacked on the old 1054 | 4 swallowed-closer cells and the missing-value test failed (the reproductions); after the fixes, ok |
| `tools/cst-grid-base.sh` (several runs) | one OOM-killed while the 1054 sweeps ran; the rest wrote the base. The last run added the `a` control. The other seven base files reverted each time |
| `cargo test -p borzoi-cst --test all -- parser_diff_brace_body_grid:: parser_diff_operator_field_grid::` | first: 22 brace-body cells (the `sweep` merge); then 168 losses not in base (the plain-name gap above); then 48 (the new `a` cells, before the base was regenerated); then ok |
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` | clean |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps [--all-features] --document-private-items -p borzoi-cst` | clean, both |
| `cargo test -p borzoi-cst -p borzoi-print -p borzoi-sema` | cst lib 1345, all 4172 (70 ignored); print 55 + 5; sema lib 370, all 1923 (40 ignored). (A first run died: no space left on device.) |
| `cargo test -p borzoi` | 1170 passed (2 ignored), 772 passed (28 ignored), 1 passed (2 ignored), 3 passed |
| `bash tools/ci/corpus-sweeps.sh cst sema` | 20 of 21 steps ok. `recovery` failed on one moved line, explained below and regenerated; the step then passed |

The container's disk filled three times during this work; I cleared build
caches. One suite run died of it and was rerun.

## Not checked

- `main` has since moved to `bf50daf`. Its cst change is #2161 (the lex filter can
  record each token it swallows). This commit cherry-picks onto it without
  conflict (checked in a throwaway worktree), but I have not built or tested
  it there; the coordinator does the rebasing.


- The whole-project gate (`tools/ci/project-corpus-gate.sh`). The brief asks
  for `cargo test -p borzoi` on the last branch, which I ran.
- FCS's tree for `{ (<@ @>) = b }` (it waits for #1057).

## For the reviewer

- The plain-name twin acceptance in the recovery grid is the one place a loss
  over `main` is allowed. It is keyed exactly (same unit kind, offset moved
  by the name's length).
- `parse_record_field` is split into name and `parse_record_field_value`,
  which is the one refactor in the commit.

## Round 2: on top of 1054 (`93dabc5`, #2166)

The coordinator accepted the 168 losses, since each is what `main` gives
for the plain name `a`, cell by cell. They asked for 1055 to be rebased onto
1054. That is `git rebase --onto 93dabc5 87e54e3`, giving **`573a6d1`**,
force-pushed with a lease over `399ddfc`. 1054 was not yet in `main`
(`bf50daf`).

**Conflicts**, both side by side:
- `parser/tests/control_flow.rs`: kept 1054's three FS0609 tests and 1055's
  two record tests.
- `tools/cst-grid-base.sh`: kept both grids.

**`parser_diff_brace_body_grid.rs`**, which merged without conflict but not
correctly:
- **Two `FIRST_CONTEXTS`.** The merge left 1054's and mine, so it didn't
  compile. I kept 1054's (it has `INCOMPLETE_VALUE`). The later-field
  contexts (`{ A = 1; @ = b }`, `{ r with @ = b }`) are now
  `LATER_CONTEXTS`, crossed with the operator names only.
- **`UNMODELLED_FIELD_NAMES` is gone,** with its known list. The operator
  names (`OPERATOR_FIELD_NAMES`, both spellings of `&` among them) head
  `diff_brace_body_first_app_expr_before_equals` with no known cells.
- **The applied forms** (`{name} x`, `{name} {name}`) are now generated
  from `OPERATOR_FIELD_NAMES`. So `{ (+) x = b }` must report FS0609, as 1054
  does, and `{ (+) = b }` must not, being a record. That sweep passes.
- **The later-field cells** joined that same sweep. Alone they were all
  rejections, and `sweep` requires both verdicts.
- **`LATER_BASE_BINDING` removed.** It matched no generated cell any more,
  since bare `base` isn't an operator name.

**Both of 1054's grids hold on the result**:
`parser_diff_brace_field_equals_grid` (tree hashes, FS0609, losses) and the
brace-body grid.

**Base regenerated** from the parser at `93dabc5`
(`tools/cst-grid-base.sh 93dabc5`). Only its revision line moved: on 1054's
parser this family behaves as on `main`, as it should, since operator names
are exempt from FS0609. The branch's manifest is unchanged (412 losses, all
`main`'s or accepted by the plain-name twin, and no cell differs from FCS).
The other grids' base files were reverted.

### Commands (round 2)

| command | result |
|---|---|
| `cargo test -p borzoi-cst --test all -- parser_diff_brace_body_grid:: parser_diff_brace_field_equals_grid:: parser_diff_operator_field_grid::` | first: the later-only sweep failed ("both parsers accepted 0"); merged into the first-expression sweep; then ok |
| `tools/cst-grid-base.sh 93dabc5` | ok |
| `cargo fmt --check`, workspace clippy, `cargo clippy -p borzoi-cst --lib`, `cargo doc` (both feature sets) | clean |
| `cargo test -p borzoi-cst -p borzoi-print -p borzoi-sema` | cst lib 1349, all 4173 (70 ignored); print 55 + 5; sema lib 370, all 1923 (40 ignored) |
| `bash tools/ci/corpus-sweeps.sh cst sema` | all 21 steps ok |

Not re-run in round 2: `cargo test -p borzoi` (it passed on `212226d`, which
`399ddfc` amended with one manifest line; the
rebase changed only tests and 1054's code underneath).
