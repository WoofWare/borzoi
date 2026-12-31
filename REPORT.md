# #1639, restart, after its fourth codex round

- **Commit:** `e542634` on `claude/invalid-prefix-spellings-1639`, one commit
  on `origin/main` `8b51c73`.
- **Main point:** the range now comes from the operand's node, and the
  random test compares ranges. But **the round-4 example is not fixed by
  this, and cannot be here.** In `let x = ~-f<int>:> obj` our *tree* is not
  F#'s. We don't split `>:>` after the type application, so we read
  `f < int >:> obj` as comparisons, and the operand's node is just `f`. The
  same holds without the prefix operator: we accept `let x = f<int>:> obj`
  with that wrong tree. This is #2457 (its `f<int>:?int` case). The range
  follows our tree, so it is F#'s wherever the tree is. That is what the
  new comparison and the 200,000-draw run show.

## Round 4 of the restart

**The range.** `parse_prefix_op_app` now takes FS1208's range from the
operand's elements in the tree: from their first token that is not trivia
to their last (`Builder::range_since`, in `syntax/flat.rs`, passed through
`TreeBuilder`). The node's own start would include the whitespace before
the operand: my first try used it, and the random test's new comparison
failed 51 sources at once.

**It changes nothing I could find.** I put the old range (from how far the
raw tokens were read) back as a mutation:
- the unit tests and both random runs still pass;
- on twelve split-token sources (`[~-f<int>]`, `~-f<int>>`,
  `~-f<List<int>>`, `~-f<int>|>g`, `{ A = ~-f<int>}`, …) old and new gave
  the same ranges, and both are F#'s.

The round-4 source gives 10..11 under both, because the tree is wrong
(above). I kept the change as asked: it ties the range to the tree, which
is what F# does.

**Is the node's end wrong when a token is split?** Not in anything I
tried. Where our tree is F#'s, the range is F#'s, split tokens included.
Where it is wrong, the tree is wrong (#2457).

**The random test** now has a third property: where each side's only error
is FS1208, our ranges equal F#'s. `RANGE_EXCEPTIONS` lists the known
differences, each with its reason, as a predicate over a pair of ranges.
There is one: an operand `?a`, where F#'s range leaves out the `?`.

**The long run:** seed 20261231, 200,000 draws, 157,936 distinct sources.
F# accepts 11,533, and its only error is FS1208 in 4,974. The only range
differences were nine sources, all the `?a` kind (`~+ ? p`, `.! ? f [| |]`,
`[~- ?p]`, `true?! ?f`, …). With the exception written, it passes. There
were no other kinds and no failures of the other two properties.

**Unit test:** `~- f<int>` reports 11..17 (the type application, without
the space before it).

**`docs/fcs-divergences.md`** now says the span follows our tree, naming
`~-f<int>:> obj` and #2457. #2457 might name `:>` beside its `:?` (I have
not edited it).

**Checks:**
- passed: `cargo fmt --check`, workspace clippy, cst lib clippy, cst rustdoc
  with all features and with none;
- passed: `borzoi-cst` lib tests (1,377);
- passed: the prefix tests (`prefix_operator_grid`, the random test's fixed
  seed, and the other `prefix` groups: 102 tests);
- the long run above.

## Round 3 of the restart

**The remark:** `no_rule_counts_errors_itself` searched the source text, so
`self.errors.iter().len()` or a line break would get past it.

**The fix, by the type system.** The parser's errors are now `ParseErrors`, in
a new module `parser/error_list.rs`. It holds the list and the count of
in-place recoveries, both private to that module, and offers only:
- `push` and `extend`;
- `push_in_place`;
- `mark` and `added_since`;
- `into_vec`, which takes the list once parsing is done.

Nothing in it counts, iterates or indexes the list. The parser had no code
that cuts the list back, so the type has no such method.

What moved:
- the `in_place_recoveries` field and its doc (into the type);
- `strings.rs`'s `append` (now `extend`);
- the end of `parse_inner` (`into_vec`);
- two tests in `cursor.rs`, which now read `into_vec()`.

The roughly 275 `self.errors.push(...)` calls are unchanged. The guard test
is deleted.

**Checks:** `cargo fmt --check`, workspace clippy, cst lib clippy,
cst rustdoc (`-D warnings`, with all features and with none), the
`borzoi-cst` lib tests (1,377, one fewer for the deleted test) and the
prefix grid: all pass, before and after the rebase. Nothing longer was run,
as asked; no behaviour is meant to change.

## Round 2 of the restart

**The finding:** `Graded::pin` wrote `both-reject(FS1208)` whatever we
reported, so a cell that left the "each side's only error is FS1208" group
would stop being compared without moving a line.

**The fix:** a rejection by both where each side's only error is FS1208 now
pins `both-reject(FS1208) only-it its-tree: <F#'s tree>`. Its trees are
compared, and a difference fails the test. Every other rejection by both
keeps `both-reject(<codes>)`. Regenerating the manifest moved exactly the
388 cells, each from `both-reject(FS1208)` to the new word.

**The check asked for:** I made `~?+` push an unrelated error before its
operand, then ran the grid without updating. It failed with 18 lines moved,
for the nine cells that hold `~?+` (`~?+p`, `f ~?+p`, `a~?+p`, …): `only-it
its-tree` became `both-reject(FS1208)`. The mutant was then removed.

**The other verdicts.** None hides a comparison that was skipped:
- `agree`: the trees are compared, and a difference fails the test.
- `fcs-rejects(..) we-accept-its-tree` and `we-accept-another-tree`: compared,
  and the word says which way it came out.
- `fcs-accepts we-reject`: our tree is not compared, and the word says we
  reject.
- `both-reject(..)` (now only where some side has an error other than
  FS1208): not compared, and the word is plain.

**Checks:** `cargo fmt --check`, workspace clippy, the `borzoi-cst` lib tests
(1,378) and the grid: all pass. Nothing longer was run, as asked.

## Round 1 of the restart

### Finding 1: FS1208 hid another error

Reproduced against F# before fixing:

| source | F# | `main` | 468bcb4 | now |
|---|---|---|---|---|
| `let x = seq { f x = ~-p }` | FS0609, FS1208 | FS0609 | FS1208 | FS0609, FS1208 |
| `let x = seq { f x = (~++) }` | FS0609, FS1208 | FS0609 | FS1208 | FS0609, FS1208 |
| `let x = 1, let y = ~-p⏎ y` | FS0010 (no `in`), FS1208 | FS0010 | FS1208 | both |

**The fix.** `cursor.rs` has `error_mark()` and `errors_added_since(mark)`.
They count the errors minus the in-place recoveries, and the count is a
private field of `ErrorMark`, so a rule cannot read it. All five rules that
compared error counts use the pair:
- the prefix application;
- the module `let` (`clean`);
- the expression `let` (missing `in`);
- the computation-expression brace (FS0609);
- the unit-of-measure argument.

`parser::tests::no_rule_counts_errors_itself` fails if any parser source
outside `cursor.rs` mentions `errors.len()` or `.in_place_recoveries`.

**What else moved.** The CE brace, the expression `let` and the measure rule
used to count *every* error. So an in-place error that is not FS1208 (an
unfinished operator, `(a +)`) also used to hide their error. It no longer
does: `let x = seq { f x = (a +) }` now reports FS0609 beside the
unfinished-operator error, as F# does. Main reported only the latter.

**The one-off comparison, again**, every cell of the old operand grid
(189,190) at ten versions, in six contexts, under `main`'s parser and this
one: tree (whole debug dump) plus the errors other than FS1208, hashed.
Main reports FS1208 nowhere.

| context | rows | with FS1208 | differ from `main` |
|---|---|---|---|
| `let x = …` | 1,891,900 | 248,570 | 0 |
| `seq { f x = … }` | 1,891,900 | 253,110 | 133,590 (13,359 cells) |
| `let y = … in y` | 1,891,900 | 249,590 | 800 (80 cells) |
| `{ A = … }` | 1,891,900 | 253,110 | 0 |
| `match` arm | 1,891,900 | 252,090 | 0 |
| `if … then` | 1,891,900 | 253,110 | 0 |

Every differing row has exactly one more non-FS1208 error than `main`, and
none has fewer. Elsewhere the hash, which covers the tree too, is
`main`'s. In the differing rows it cannot tell whether the tree moved as
well; the change adds errors and builds no node, so I expect not, but that
is not checked. I ran
90 of the differing sources through F#, chosen at random:
- 60 in `seq`: in every one, F# reports FS0609 and so do we now, where
  `main` did not.
- 30 in `let … in`: these are multi-line cells, and the added error is the
  missing `in` at the place F# reports FS0010.

I did not check the other 13,349 differing cells against F#.

### Finding 2: the grid no longer compared trees

`Graded` has `only_fs1208`: F#'s only error is FS1208, and each of our
errors is one of our two FS1208 messages. Such cells have their trees
compared, as cells both accept do; a different tree fails the test. The
manifest is unchanged.

### Mutations (this round)

| mutation | unit tests | grid |
|---|---|---|
| the helper counts in-place errors too | fail (3) | pass |
| the CE rule counts raw errors again | fail (its test, and the guard) | not run |
| an invalid operator's application loses its node | not run | fail (3,230 cells) |
| the same, with the grid comparing only where both accept | not run | pass |

The last two show that the grid's new comparison is what catches a wrong
tree.

### Checks (this round)

On cca718c (the same code as the head; only the commit message changed):
- passed: `cargo fmt --check`, workspace clippy, cst lib clippy, and the four
  rustdoc runs;
- passed: the oracle-harness tests, full `borzoi-cst` (4,350 integration
  tests, 1,378 lib tests) and `borzoi-print`;
- the `cst`, `print` and `sema` corpus sweeps: every one passed with no
  manifest change.

After rebasing onto 7ffdad0, workspace clippy, full `borzoi-cst` (4,352
integration tests) and `borzoi-print` passed. I did not rerun the sweeps
after that rebase.

### Not checked (this round)

- The rest of the 13,439 differing cells against F# (90 sampled).
- The random test still writes only `let x = …` and `let … = p`. The new
  contexts were covered only by the one-off comparison.
- `borzoi-sema` and lsp full tests, the lsp sweeps, the project-corpus gate,
  and macOS: not run.
- The breaker's `f<int>?%p` family (#2457) is unchanged.

---

# The restart's first report (on 468bcb4)

**Main point:** done and pushed, with one exception to the claim that the
breaker found: `let x = f<int>?%p` (a `?`-led operator glued after a type
application's `>`) has FS1208 as F#'s only error, and we accept it. It is the
same cause as #2457 (we never treat an operator split off that `>` as
prefix), so I listed it in `docs/fcs-divergences.md` and the commit message
under #2457 instead of widening this change. **#2457 should probably name
this case too**; I have not edited the issue, per the brief.

## The claim

We report FS1208 wherever it is F#'s only error and `main` accepts the file,
and we never report it in a file that F# accepts. Every tree, and every other
error, is `main`'s.

## The change

- `parse_prefix_op_app` (`PREFIX_OP atomicExpr`): if
  `IsValidPrefixOperatorUse` refuses the operator, report FS1208 over the
  operand, but only if reading the operand added no error (other than one
  recovered in place).
- The parenthesised operator name: if `IsValidPrefixOperatorDefinitionName`
  refuses a `PREFIX_OP`, report FS1208 over it, with F#'s message.
- Two functions in `classify.rs` copy F#'s two checks from `PrettyNaming.fs`.

**One part of the sketch is not in the commit:** the check that the operator
is not just before a `)` or `}` that the lex filter took out. Removing it
changed nothing in any test, nor in the one-off comparison below. On `main`
an operator just before such a closer already reports a missing operand, and
that error stops FS1208. I tried eleven sources aimed at it, with and without
the check (`(a + ~-)`, `{ X = ~- }`, `(fun a -> ~-) p`, an offside `(a\n ~-)`,
and others); the errors were the same.

## Still different from F#

The first four are in code that both reject. `docs/fcs-divergences.md` lists them (the entry
is rewritten, not deleted):

- `++p`, `.+p`, `??+p`, `@p` and `^^p` keep `main`'s error and tree.
- FS1208 can be missing beside another error (`~-(f !)`: F# reports FS0010
  and FS1208, we report other errors and no FS1208), or extra under an outer
  operator whose rule F# does not finish (from the notes; I did not find an
  example myself).
- For `~- ?a` our span is `?a`, F#'s is `a`.
- `a!.!p` is still accepted (#1059).
- `f<int>+x` is #2457, and not part of this.

And one case **accepted** where F#'s only error is FS1208, found by the
breaker: `f<int>?%p`, `f<int>?=p`, `p.M<int>?%p` and every other `?`-led
operator glued after a type application's `>` (`?!` and `?~` already
agree, and both accept `f<int>?+p`). F#'s lex filter splits `>?%` into `>` and
`PREFIX_OP "?%"`; our `typars_close_op_split` gives `Op("?%")`, which we
read as infix. Listed under #2457.

## Tests

- **`prefix_operator_grid`:** all 388 `we-accept-its-tree` cells are now
  `both-reject(FS1208)`. No other line moved.
- **`parser_diff_invalid_prefix_random` (new):** random strings of 54 kinds
  of token (operands; valid and invalid prefix operators; other operators;
  five kinds of bracket, mostly balanced; keywords), in `let x = …` or
  `let … = p`, with or without a space between two tokens. Each is held to
  F# on the two properties of the claim only.
  - The normal suite runs a fixed seed: 3,566 distinct sources, about 5
    seconds. F# accepts 357 of them, and 105 have FS1208 as F#'s only error.
  - The ignored deep test, run once with seed 20261231: 49,609 distinct
    sources, F# accepts 3,990, FS1208 is F#'s only error in 1,525. No source
    failed.
  - `KNOWN` (the pinned older bugs) is empty: no source of either run hit
    #1059 or another older bug. The generator glues tokens, so `a!.!p`-like
    sources can appear, but none did.
  - It has a row in `boundaries.tsv`.
- **Unit tests** (`parser/tests/expressions.rs`): both messages, place for
  place with F# (`~-p`, `.!p`, `~-p.q`, `.!f(p)`, `(~++)` in a pattern and in
  an expression); a chain of two (`~- ~-p`, `f ~- ~- p`, two errors each, as
  F#); valid operators with no error; and an operand with an error of its
  own (`~-(a +)` reports FS1208 as F# does; `~-(f !)` and `[~-] p` report
  none).
- **One-off comparison, not committed:** every cell of the old operand grid
  (189,190 cells) at each of the ten language versions, 1,891,900 parses,
  under `main`'s parser and this one. The trees (whole debug dump) and the
  errors other than FS1208 are the same in every one. FS1208 appears in
  24,857 cells.

## Mutations

I undid each part of the change on its own and ran the unit tests, the
fixed-seed random test and `prefix_operator_grid`.

| mutation | unit | random | grid |
|---|---|---|---|
| no FS1208 for a use | fail | fail (70) | fail |
| no check that the operand gave no error | fail | pass | pass |
| no FS1208 for a definition name | fail | fail (2) | fail |
| `!`-led operators refused (`!p` reports FS1208) | fail | fail (11) | fail |
| `~`-only operators refused | fail | fail (11) | fail |
| empty FS1208 span | fail | pass | pass |
| no swallowed-closer check (sketch only) | pass | pass | pass |

The last one is why that check is not in the commit.

## Checks

All under `nix develop`, tests with the `setpriv` bounding set.

- On aa36aff (before the rebase): `cargo fmt --check`, workspace clippy
  (`--all-targets --all-features -D warnings`), cst lib clippy, rustdoc with
  `-D warnings` for cst, oracle-harness, sema, and cst featureless: all pass.
  `borzoi-oracle-harness` tests pass (boundaries coverage).
- Full `borzoi-cst` tests found one failure:
  `print_roundtrip::prefix_operators::an_operator_fsharp_refuses_before_an_operand_is_declined`
  asserted that `~-p` parses with no error. It now allows FS1208 as the only
  error, as round 3 did. `borzoi-print` passed.
- Corpus sweeps `cst`, `print`, `sema`: every move was one of F#'s own six
  test files (E_Tilde01/02, E_QuestionMark01/02, E_GreaterThanDotParen01,
  neg35), as before:
  - `parser_corpus`: the six become `errors`;
  - `parser_corpus_diff`: `we-accept-fcs-rejects` → `both-reject`, the same
    error counts;
  - `print_roundtrip_corpus`: `kept/dropped` → `parse errors`;
  - `attr_resolution_corpus`: neg35 `compared fcs-check-errors` →
    `our-parse-errors`;
  - `infer_corpus_dump`: the six now infer nothing (`alone …/0`), since we
    stop at the parse error;
  - `fsyacc_deletion_sweep`: cases 15,403 → 15,387; the sweep draws cases
    only from files we parse cleanly, so it lost those it drew from one of
    the six.
  All regenerated with `BORZOI_UPDATE_MANIFESTS=1` and in the commit. Every
  other sweep passed unchanged.
- Main moved (to 9dddaa8, #2452's inline-IL change); I rebased with no
  conflict and reran: workspace clippy, full `borzoi-cst` (4,346 integration
  tests, all pass) and `borzoi-print`, `parser_corpus`, `parser_corpus_diff`
  and `parser_diff_inline_il`: all pass. The last amend only adds the
  divergence note (docs and commit message).

## The breaker

One fresh subagent, given the commit, the issue and the two properties (and
the known exceptions), not my reasoning. It tried about 14,600 hand-built
sources and one more deep random run (seed 987654321, 49,821 sources):
- 86 spellings (invalid `PREFIX_OP`s, `+-`/`--`/`.-` forms, `@@`/`^-` forms)
  in about 60 expression contexts (method calls, named args, indexers,
  lambdas, match arms, quotations, records, lists, CEs, interpolated strings,
  `new`, attributes, offside layouts, glued literals and brackets), 19
  definition contexts (`let inline`, `static member`, `x.(op)`, patterns) and
  8 signature-file contexts;
- 38 spellings over about 120 more contexts (`let!`/`and!`/`match!`, slices,
  `^` from-end, object expressions, `$$"""` interpolation, comments between
  operator and operand, `?a =` optional args), part of it at eight language
  versions;
- operators glued after a type application's `>`, inline IL, `{ ...op p }`.

**Property 1 (no FS1208 where F# accepts): no violation found.**
**Property 2: one family**, the type-application split above (832 failing
cases over 32 `?`-led spellings × 9 contexts × 4 versions). It was already
wrong on `main`. The checkout was left clean.

## Where the claim is weakest

- **The type-application split above is a real exception**, not a
  weakness: the claim as stated does not hold there.
- **"F#'s only error is FS1208" is checked over two contexts.** The random
  test writes `let x = …` and `let … = p`. Member definitions, signatures and
  computation expressions are covered by the existing grids and the corpus,
  not by the random test.
- **The error count.** FS1208 is held back when reading the operand added an
  error that was not recovered in place. An error recovered in place inside
  the operand (`~-(a +)`) does not hold it back. That matches F# where F#'s
  bracket rule recovers, but nothing proves that every in-place recovery in
  our parser is one where F# finishes the rule. It can only give an extra
  FS1208 in a file that already has another error, so it cannot break the
  claim.

## Not checked

- `borzoi-sema` and `borzoi` (lsp) full tests: not run, only the `sema`
  corpus sweeps. `cst` changes reach them, but no tree changes.
- The `lsp` corpus sweeps and the whole-project gate
  (`tools/ci/project-corpus-gate.sh`): not run.
- The full corpus sweeps were not rerun after the rebase, only the ones
  listed above.
- macOS: not run.
- Codex: not run, as the brief says.
