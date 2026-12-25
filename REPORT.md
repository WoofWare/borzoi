# Report for #2076

Commit: `5112b80f6f22e304e4e5004fdbde99b887dd18c1` on `claude/strict-tuple-expectation-2076`, one commit on
`main` at `2d899f0e`.

## What it does

`Expected` now carries a `Relation`, `MustEqual` or `MayConvert`. `Synth`,
`Known` and `Unknown` cannot be built without naming one. `Equal` (a `let`
pattern with no annotation) has one meaning and needs none. `if`, `match`,
`let`, sequences and parentheses pass on the one they were given.

The cause was wider than the issue says, in three ways:

1. **It also gives wrong types on valid programs.** With `type D = A of int | B`,
   `main` publishes `let f p : obj = A (mono p)` as `'a -> obj`; FCS gives
   `bool -> obj`, with no error. For an applied union case the code assumed "must
   equal" everywhere, so it skipped the fields of a case that converts. Same
   cause, a few lines, so it is fixed here.
2. **Not only statements.** A `match`'s scrutinee and a member's or method's
   receiver are strict too:
   `match (if b then 1 else (1, mono p)) with ...` and
   `(if b then "s" else (1, mono p)).Length` were wrong.
3. **A strict type inference does not know.** With `let u = List.head [ 1 ]`,
   `(if b then u else (1, mono p))` as a statement was wrong. FCS checks the
   elements only if that type is a tuple or open, so inference now stops there.

## Another bug, not fixed: please file

With `let u = List.head [ 1 ]` and `both: 'a -> 'a -> 'a`:

```fsharp
let f p =
    let v = both u (fun z -> mono p)
    p
```

FCS: `'a -> 'a`. `main` and this branch: `bool -> bool`. The same with
`A (mono p)` in place of the lambda, and with `(if b then u else ...)`.

FCS abandons a lambda whose expected type is not a function, and a case whose
type does not fit. Where inference did not decide the expected type, it cannot
know whether FCS did, but goes on into the body or the fields. This happens under
both relations, so it is not #2076's cause. The fix looks small: end the prefix
where that decision is declined, in `function_split` and in `apply`.
**#704 widens it**; see `claude/cloud-report/704`.

## The FCS sites

`CheckExpressions.fs` at `142fe4e6`, the corpus's copy.

| Site | Lines | Relation |
|---|---|---|
| `TcExprOfUnknownType` | 5523-5526 | `MustEqual`, a fresh type |
| Statement (`TcStmt`), so `do`, `while` and `for` bodies, `finally` | 5624-5626, 6214, 6529, 6553, 6582 | through it |
| `match` scrutinee | 6302-6304 | through it |
| Type test, upcast, downcast operand | 6349, 6357, 6374 | through it |
| Receiver, expression in function position (`TcExprUndelayedNoType`) | 5773, 5807-5810 | `MustEqual`, a fresh type |
| `if` and `while` condition, `match` guard | 11294, 6525, 11354 | `MustEqual bool` |
| `lazy` body | 6401 | `MustEqual`, a fresh type |
| `if` without `else` | 11309-11310 | equates `unit` with the expected type, then passes it on |
| `if` branches | 11314, 11331 | passes on its own |
| `match` results | 11387 | passes on its own |
| `let` body, last of a sequence | 11260-11285 | passes on its own |
| Parentheses | 5950-5955 | passes on its own |
| `try` body and handlers | 6560, 6573, 6581 | passes on its own |
| Type annotation | 6340-6345 | relates by its own, then `MustConvertTo` inside |
| Binding's right-hand side, a function's body included | 11754 | `MustConvertTo` (`MustEqual` for a constructor, 11753) |
| Lambda body, `function` results | 6768, 6336 | `MustConvertTo` |
| Tuple elements (`TcExprsNoFlexes`) | 6425, 5793-5796, 5549 | `MustConvertTo` |
| Function argument | 9159, 5549 | `MustConvertTo` |
| Union case fields (`TcExprsWithFlexes`) | 9406, 5788-5791 | `MustConvertTo` |
| Method argument | 11177 | `MustConvertTo` |
| List and array elements, record fields | 6460, 7159 | `MustConvertTo` |

Where the two differ:

| Form | Lines | Under `MustEqual` | Under `MustConvertTo` |
|---|---|---|---|
| Tuple, record, anonymous record (`TcPossiblyPropagatingExprLeafThenConvert`) | 5865-5880, 6420, 6515, 6082 | fails before its parts | parts first |
| Union case | 9291, `UnifyOverallType` at 459-490 | fails before its fields | fields checked if it converts |
| List, array, annotation | 5833-5852, 6340 | fails before its parts | parts checked if it converts |
| Lambda (`TcIteratedLambdas`) | 6720-6725 | no difference | no difference |
| Application (`Propagate`, which recovers) | 8710-8740 | arguments always checked | the same |

## Other shapes, against FCS

I put 24 forms in `(if b then FIRST else FORM)`, as a statement and as a `let`'s
right-hand side, with FIRST a `string` and an `obj`: 96 programs, no wrong type.
Records, anonymous records, struct tuples, lists, arrays, annotations and
`Some (...)` do differ between the two in FCS, but inference declines all of
them. An `if` without `else`, `lazy`, `function` and lambdas do not differ.

## The test

`infer_expected_relation_diff` generates 9306 functions: 17 places an expected
type comes from, 9 branches that fix it, 8 routes to the tuple or case, 5
holders, 3 expressions inside. It includes the issue's two examples. It
checks three things: every type published is FCS's; FCS checks the inside exactly
where the table says; and the function is published except where the table says
it is declined. `infer_receiver_at` has one more test, for module level, where no
parameter shows the difference.

## Mutations

The first two counts are from earlier, smaller versions of the grid.

| Mutation | Result |
|---|---|
| Every relation read as `MayConvert` | caught, 3705 failures |
| Every relation read as `MustEqual` | caught, 2172 failures |
| A strict tuple of the wrong type also ends the prefix | caught, 891 |
| A strict tuple of an undecided type does not end it | caught, 441 |
| A case converting to `obj` treated as failing | caught, 210 |
| A strict case has its fields checked | caught, 1020 |
| A case that may convert elsewhere: fields checked | caught, 2772 |
| The same: fields skipped, prefix kept | caught, 126 |

I also flipped each of the 35 places that name a relation, one at a time.
Twenty are caught. The other fifteen:

- No program can show it, since the expression is not a tuple, a case or a branch,
  or the prefix has already ended there: `application.rs` 336 and 362, `expr.rs`
  522, 730 and 751, `lambdas.rs` 136, `members.rs` 736, 855, 871, 882 and 990.
- Flipping it could only lose types, never publish a wrong one, and no test
  covers it: `builtins.rs` 69, `decide.rs` 488 and 539, `members.rs` 655.

## Manifests and losses

No manifest line moves. The whole corpus dump is byte for byte `main`'s: 25426
commits alone, 20283 in directories.

One loss, in code FCS rejects: `let v = mono (A (mono p))` and
`both 1L (A (mono p))` were typed correctly and now decline, because inference
does not model whether `A` converts to `bool` or `int64`. A case converting to an
interface it implements also declines; there `main` was wrong.

## Commands

All through `nix develop`.

| Command | Result |
|---|---|
| `cargo test -p borzoi-sema --test all -- infer_` | 431 passed, 6 ignored |
| `cargo test -p borzoi-sema --lib` | 370 passed |
| `cargo test -p borzoi-oracle-harness` | passed (the boundaries table gained a row) |
| `corpus-sweeps.sh` `infer-corpus-diff`, `infer-corpus-dump` | passed |
| `corpus-sweeps.sh` `infer-extension-damage`, `infer-incremental` | passed |
| `cargo test ... --ignored fold_field_census::` | 1 passed |
| `cargo fmt --check` | clean |
| `cargo clippy`, workspace, and `borzoi-sema --lib` without features | clean |
| `cargo doc -D warnings`, `borzoi-sema` with and without features, and `borzoi-oracle-harness` | clean |

After those runs I amended the commit with test rows only; the product code is
the same. On the final commit I reran the grid, `infer_receiver_at`, the format check
and `borzoi-sema`'s clippy: all pass.

The random programs from #704's search give no wrong type (791 files).

## Not checked

The rest of `borzoi-sema`'s integration tests, the LSP's tests and sweeps, and
`project-corpus-gate.sh`.
