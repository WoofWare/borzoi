# Report for #2076

Commit: `3f643940` on `claude/strict-tuple-expectation-2076`, one commit on
`main` at `a447db06`. This replaces `6b1912e5`: a tuple that must equal another
type now ends what inference says about the binding, so the change only ever takes
answers away.

## What it does

`Expected` now carries a `Relation`, `MustEqual` or `MayConvert`. `Synth`,
`Known` and `Unknown` cannot be built without naming one. `Equal` (a `let`
pattern with no annotation) has one meaning and needs none. `if`, `match`,
`let`, sequences and parentheses pass on the one they were given.

- **A tuple that must equal a type that is not a tuple** has no element checked,
  and inference says nothing more about the binding, as where it does not know
  the type. This covers statements, a `match`'s scrutinee and a receiver.
- **A union case that fails the equality where it may convert** now declines,
  whatever it might convert to. No field is checked after a failed equality.
  On `main` this gives a wrong type on valid programs: with
  `type D = A of int | B`, `let f p : obj = A (mono p)` is published as
  `'a -> obj`, where FCS gives `bool -> obj`.

## The review's three programs

| Program | FCS | `main` | `5112b80f` | now |
|---|---|---|---|---|
| `A (if true then (p, 1) else ("s", 1))` under `obj` (valid) | `obj -> obj` | right | `string -> obj` | declined |
| `A (mono p, 1, 2)`, `A` of two fields | `'a -> obj` | right | `bool -> obj` | declined |
| `C (if true then undecided else A p)` | `'a -> obj` | right | `int -> obj` | declined |

All three are pinned in `a_union_case_that_may_convert_declines`, and the shapes
around them are in the grid.

## Against `main`, program by program

I compared every binder and every expression with `main` at `a447db06`.
**Every difference is an answer that becomes no answer. Nothing goes to wrong,
from right or from no answer.**

| Set | wrong to none | right to none | Functions that lose a right answer: FCS rejects | FCS accepts |
|---|---|---|---|---|
| The generated family (341 files) | 3620 | 2740 | 2738 | 0 |
| Positions under `unit` | 120 | 56 | 52 | 0 |
| The review's programs and neighbours | 3 | 4 | 2 | 1 |
| Programs written for #2081 and routes to it | 26 | 5 | 2 | 2 |
| Random programs (2300 files) | 0 | 5 | 2 | 0 |
| 24 other forms, each in 4 positions | 5 | 1 | 1 | 0 |
| Grids of statements and `let` patterns | 0 | 0 | 0 | 0 |

**Every function that loses an answer because of a tuple is one FCS rejects.** The
test checks this too: FCS must report an error inside each function that holds
such a tuple. The three valid programs that lose an answer are all union cases
where the case may convert:

- `let f p : obj = if true then A (if true then (p, 1) else ("s", 1)) else p`
- `let f p : obj = if true then A 1 else p`
- `let f p (b: bool) = (let v = (if b then box 1 else A 1) in p)`

The whole corpus dump is byte for byte `main`'s, so no real code loses anything.

## #2081: is any route to it new?

**No.** The route in `6b1912e5`, through what follows a tuple, is closed, and the
program is in the family with seven more such tuples and five more things that may
follow one (`nothing_is_said_after_a_mismatched_tuple`, 48 functions).

## Two more bugs on `main`, not fixed here (#2084)

**1. A valid program gets a wrong type.** With `type D = A of obj * int | B`:

```fsharp
let f p = A (if true then (p, 1) else ("s", 1))
```

FCS: `obj -> D`. `main`: `string -> D`. FCS treats a case of several fields as a
function when its argument is not written as a tuple
(`TcUnionCaseOrExnCaseOrActivePatternResultItemThen`, the `FittedArgs` pattern),
and then checks against the exact field types. For the same reason it checks the
argument whatever the expected type, so as a statement
`(if b then 1 else A (if c then (mono p, 1) else ("s", 1)))` fixes `p`, where
`main` leaves it open.

**2. The wrong number of fields.** With `type E = P of int * int | Q`:

```fsharp
let f p : E = P (mono p, 1, 2)
```

FCS: `'a -> E`. `main`: `bool -> E`. FCS reports the count before it checks any
field (`UnionCaseOrExnCheck`).

The grid leaves those cells out, and says so.

Both are filed as #2084. #704 widens both, the first on valid programs.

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

`infer_expected_relation_diff` generates 13527 functions: 17 places an expected
type comes from, 9 branches that fix it, 8 routes to the tuple or case, 8 holders,
3 expressions inside. The holders include a case applied to something not written
as a tuple, one with the wrong number of fields, and one holding a case under
an undecided type. A second test crosses 8 mismatched tuples with 6 things that may
follow them. Both check that every type published is FCS's, that FCS checks the
inside exactly where the table says, that the function is published except where
the table says it is declined, and that FCS reports an error in every function
with a mismatched tuple. `infer_receiver_at` has one more test, for module level,
where no parameter shows the difference.

## Mutations

| Mutation | Result |
|---|---|
| Every relation read as `MayConvert` | caught, 10 failures |
| Every relation read as `MustEqual` | caught, 5274 failures |
| A mismatched tuple keeps the prefix (`6b1912e5`) | caught, 62 failures |
| A strict tuple of an undecided type does not end it | caught, 441 failures |
| A case that may convert keeps the prefix, fields skipped (`main`) | caught, 1332 failures |
| A case that may convert has its fields checked | caught, 10752 failures |
| A strict case has its fields checked | caught, 3501 failures |

(The first count is from the smaller of the two tests, which fails first.)

Before the narrowing I also flipped each of the 35 places that name a relation, one
at a time, and that part of the code has not changed. Twenty were caught. The other
fifteen:

- No program can show it, since the expression is not a tuple, a case or a branch,
  or the prefix has already ended there (11: a function in head position, a bare
  value, `while` bodies, a lambda whose parameter is not modelled, a call that is
  already declined).
- Flipping it could only lose types, never publish a wrong one, and no test
  covers it (4: an operator's operand, a method parameter whose type is not read,
  a lambda under an unknown or undecided type).

## Manifests

No manifest line moves.

## Commands

On `3f643940`, through `nix develop`.

| Command | Result |
|---|---|
| `cargo test -p borzoi-sema --lib` | 370 passed |
| `cargo test -p borzoi-sema --test all -- infer_` | still running when this was pushed; all passed on `6b1912e5` |
| `cargo test -p borzoi-oracle-harness` | passed (the boundaries table gained a row) |
| `corpus-sweeps.sh` `infer-corpus-diff`, `infer-corpus-dump` | passed |
| `corpus-sweeps.sh` `infer-extension-damage`, `infer-incremental` | still running when this was pushed; all passed on `6b1912e5` |
| `cargo test ... --ignored fold_field_census::` | still running when this was pushed; all passed on `6b1912e5` |
| `cargo fmt --check` | clean |
| `cargo clippy`, workspace, and `borzoi-sema --lib` without features | clean |
| `cargo doc -D warnings`, `borzoi-sema` with and without features, and `borzoi-oracle-harness` | clean |

## Not checked

The rest of `borzoi-sema`'s integration tests, the LSP's tests and sweeps, and
`project-corpus-gate.sh`.
