# Report for #704

Commit: `e6312fd409f7a09624dba3029452a9c48f1126c8` on `claude/statement-related-to-unit-704`, one commit on
`main` at `b09e2330`. `main` has since gained `e75dc8ba`, which touches only
`crates/print`; the commit was not rebased over it.

## A wrong type was found: decide this before merging

The port publishes types FCS does not give on some programs FCS rejects, where
`main` publishes nothing. No fix has been tried.

| Program (`mono: bool -> int`) | FCS | `main` | port |
|---|---|---|---|
| `(if b then (1, (p; 2)))`, then `p` | `'a` | nothing | `unit` |
| `(if b then (1, (let (z: int) = p in z)))`, then `p` | `'a` | nothing | `int` |
| `(if b then 1 else (1, (p; 2)))`, then `p` | `'a` | nothing | `unit` |
| `(if b then 1 else (1, (let (z: int) = p in z)))`, then `p` | `'a` | nothing | `int` |
| `(if b then () else (1, (let (z: int) = p in z)))`, then `p` | `'a` | nothing | `int` |
| `(match b with true -> 1 \| false -> (1, (p; 2)))`, then `p` | `'a` | nothing | `unit` |
| `(if b then (1, mono p))`, then `p` | `'a` | **`bool`** | `bool` |
| `(if b then 1 else (1, mono p))`, then `p` | `'a` | **`bool`** | `bool` |

Each is the body of `let f p (b: bool) =`, and the columns give the type of `p`;
`f`'s type is wrong with it. The first row written over several lines, with no
parentheses round the `if`, is wrong too. The last two rows are wrong on
`main` today, so the cause predates this change. A search of the issues for
it found none.

**Cause.** `TcExprTuple` goes through `TcPossiblyPropagatingExprLeafThenConvert`.
Under `MustConvertTo` a type that is not a tuple, it checks the elements first
and relates the tuple afterwards. Under `MustEqual` such a type, it relates
first, fails, and never checks the elements. `TcStmt` checks a statement under
`MustEqual` (`TcExprOfUnknownType`), and an `if`, `match`, `let` or sequence hands that
on to its branches or body. So the class is a tuple reached that way from a
statement, once the statement's type is fixed as something other than a tuple. `Expected::Known` stands for both,
so `tuple_element_expectations` always walks the elements (`TupleSplit::AtEnd`).
On `main` an argument check or a condition in there can fix a parameter; the
port adds statements and annotated `let`s.

**Options** (neither tried):

1. Fix the cause first, as its own change: tell strict equality from
   convertible in `Expected`, and check no element where a strict type is
   not a tuple. This port then needs no narrowing, though its commit message's
   "Known gap" paragraph would have to go. I recommend this one.
2. Narrow this change: keep `main`'s decline for a statement or an annotated
   `let` inside such a tuple. It needs a new flag in `Scope`, and leaves
   `main`'s own wrong types. I did not think that small and obvious enough to
   do unasked.

## Conflicts

One: `infer_corpus_dump.txt`. I took `main`'s and regenerated it. The source and
test changes applied as they were; their added and removed lines are the
original commit's.

## The manifest

Nine files move, and the nine new lines are byte for byte the original
commit's. `main`'s own manifest passes on this Linux machine, so nothing moved
because of the platform. I compared the whole dumps before and after:

- `effects.fs` (68 to 72), `sizes.fs` (28 to 31), `tailcalls.fs` (71 to 75 alone,
  63 to 67 in its directory) gain types: `sequenceOfIndirectCalls1`,
  `indirectCallInNonTailcallPosition`, and `unit` nodes inside them.
- `CheckComputationExpressions.fs`, `ComputationExprLibrary.fs`,
  `PipingWithDirectives.fs`, `CompilerAssert.fs`, `neg99.fs` and `pos08.fs` change only
  in the reasons recorded for a decline.
- No published type is lost or changed. Totals: 25426 to 25437 alone, 20283 to
  20294 in directories.

I graded everything published for six of the nine against FCS, the three that
gain among them: no mismatch. Not graded that way: `CheckComputationExpressions.fs`,
`PipingWithDirectives.fs`, `CompilerAssert.fs`.

## Does the argument still hold on today's `main`?

Yes, apart from the wrong type above, which the original had too as far as I can
tell (the same code; I did not build it).

- What `main` changed in `crates/sema/src/infer` since the original's parent:
  recursive modules decline, type variables that could not be read decline, and
  type lookups. None touches statements, `let` patterns or `decide`.
- Parser changes since then do not touch commas in tuples, which the arity check
  counts.
- I read `TcStmt`, `UnifyUnitType`, `TcExprTuple` and `CheckTupleIsCorrectLength`
  in the corpus's copy of the F# compiler. They match the commit's claims.

## Search for wrong types

A temporary test, not committed, graded every published expression and binder
type against FCS.

| Programs | Files | Binder types graded | Wrong |
|---|---|---|---|
| Hand-written, two sets | 44 | 651 | 0 |
| Grid: 20 annotated patterns x 30 right-hand sides x 7 continuations | 300 | 21050 | 0 |
| Grid: 47 statements x 4 heads x 7 continuations, and every pair of statements | 252 | 13445 | 0 |
| Random, mostly ill-typed | 1071 | 58609 | 0 |
| Functions from files FCS refused whole, one per file | 1614 | 32654 | **1 function** |
| Grid: 56 expressions in 11 positions under `unit` | 168 | 7566 | **the class above** |
| Random, with one token damaged | 520 | 11463 | 25 lines, all in one file, the same on `main` |

The hand-written programs cover: statements of rigid and implicit type
variables, functions, tuples, applications, `None`, `failwith`, `if`, `match`,
lambdas, nested sequences and `do`; annotated patterns with the wrong arity,
nested, with type variables, numeric and delegate conversions, flexible types,
abbreviations, records, unions, units of measure, `struct` and `as`; module-level
patterns and generalisation; `inline`, `rec`, `mutable`, `use`; class members;
lists, arrays and `seq`; a recursive module.

One type is lost: with `let f p (q: obj) (b: bool) = (let (v: int) = 1 in 2)`,
`let u = f true` was typed and now declines. `f` is now generalised, and `main`
already declines such a use of any generalised function.

The three grids of statements, patterns and `unit` positions, the hand-written
sets and the table of wrong types were run again on the pushed commit. The
random runs were on the same change over `main` at `6e70d189`.

## Commands

All on the pushed commit, through `nix develop`; tests also through `setpriv`,
except the sweeps and the census.

| Command | Result |
|---|---|
| `cargo test -p borzoi-sema --lib` | 373 passed |
| `cargo test -p borzoi-sema --test all -- infer_` | 432 passed, 6 ignored |
| `corpus-sweeps.sh infer-corpus-diff` | passed |
| `corpus-sweeps.sh infer-corpus-dump` | passed |
| `corpus-sweeps.sh infer-incremental` | 2 passed |
| `corpus-sweeps.sh infer-extension-damage` | passed, run alone. A first run beside the `infer_` groups and lints was killed by the kernel for lack of memory (the sweep held 7.8 GB) |
| `cargo test -p borzoi-sema --test all -- --ignored fold_field_census::` | 1 passed |
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | clean |
| `cargo doc` with `-D warnings`, with all features and with none | clean |

## Mutations

Run over `main` at `6e70d189`. The whole undo ran every `infer::tests` unit test
and the three touched groups; the others ran the unit tests,
`infer_receiver_at` and the hand-written `infer_local_let_diff` tests.

| Mutation | Caught by |
|---|---|
| Whole product change undone | `a_statement_is_related_to_unit`, `an_annotated_let_pattern_checks_its_right_hand_side` (unit and FCS), `a_statement_fixes_a_parameter_before_a_later_condition`, `a_statement_on_an_open_parameter_fixes_it_before_the_argument_check`, `a_lambda_in_a_tuple_with_a_trailing_comma_has_none` |
| No relation to `unit` | `a_statement_is_related_to_unit` and the two `a_statement_...` tests |
| Annotated right-hand side unknown again | `an_annotated_let_pattern_checks_its_right_hand_side` (both), `a_lambda_in_a_tuple_...` |
| No comma check | `a_lambda_in_a_tuple_...` |
| Fresh type related and tested in place of the statement's own | `an_operator_statement_keeps_the_prefix` |
| Fresh type related, the statement's own still tested | **nothing** |
| `OpenStatement` not marked | **nothing** |

`infer_entry_order_diff` passes with the whole change undone, as the original
commit said it would. The `OpenStatement` mark is older than this change.

## Not checked

- The rest of `borzoi-sema`'s integration tests, and any of `borzoi`'s (the LSP).
- The other `sema` and `lsp` sweeps, and `project-corpus-gate.sh`.
- 66 functions that FCS refused even alone, and the 77 refused files of the last
  random run, which were not split up.

## For the reviewer

- The wrong type above, and which option to take.
- The commit's "Known gap" paragraph describes it, and must match that choice.
