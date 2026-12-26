# Report for 2084a: a union case's argument, read as FCS reads it

Commit: `3746a01698ea467042fd2214926e57184459f121` on `claude/case-arguments-2084a`, one commit on `main` at
`55629dd6`, which holds 2081a.
Fixes #2084.

## What was wrong

Inference checked every argument of a union case against the case's fields. FCS does so for
some only. With `type D = A of obj * int | B`, the valid

    let f p = A (if true then (p, 1) else ("s", 1))

was published as `string -> D`, where FCS gives `obj -> D`.

## What changed

`case_application` gives one of three answers.

| The argument | Read as |
|---|---|
| Not written as a tuple of the case's several fields, or the case is named in parentheses | the argument of a function of exactly the fields' types |
| A tuple of the wrong length, or an element that may name a field | unchecked: nothing in it is walked, and the prefix ends |
| Anything else | the fields, as before |

An `exception` constructor's argument is read the same way.

## Where I left the plan

- **`Function` is modelled, not declined.** Declining would leave #2084's own program without
  a type, and would lose `UPair (id (1, "a"))`, which `infer_union_case_diff` requires. The
  function's domain is made without the freedom a written field has, so there is no `exact`
  flag.
- **The named-field rule has two more certain "no"s.** As worded, an application under a
  dotted name counts as naming a field, so `Some (List.map f xs)` would decline. An operator
  that is a dotted name, or a single token that is neither `=` nor `op_Equality`, is
  positional. Each has cases in the grid that must be typed.

## What it costs

No corpus answer: 25426 (each file alone) and 20283 (by directory), as on `main`.

Over 35 sets of generated programs, 613,352 answers on `main`:

| | Types | Binders | Members | Receivers |
|---|---|---|---|---|
| Wrong, now right | 0 | 1394 | 0 | 0 |
| Wrong, now nothing | 734 | 1399 | 2399 | 2553 |
| Nothing, now right | 2140 | 2940 | 538 | 585 |
| Right, now nothing | 1407 | 4533 | 221 | 221 |
| Now wrong | 0 | 0 | 0 | 0 |

FCS accepts 149 of the functions that lost an answer. In 148 an element is `x = e` and the
case has no field `x`, as in `Some (x = 1)`. FCS then reads an equality. Inference doesn't
read field names, so it can't tell. The other is
`T (if c then ("s".IndexOf("t".Trim()), 1) else (1, 1))`, with one field in `T`. Its argument
is now walked and `main` walked nothing there. The overloaded `IndexOf` ends the prefix, so
the function's own type is withheld.

Many wrong answers are left in these sets, which were made to find them. All are on `main`
too, and the later changes remove most. Some are in valid programs: `let f p : obj =
A (mono p)` is still published as `'a -> obj`, where FCS gives `bool -> obj`. That is #2076.

## The test

`infer_case_arguments_diff` crosses how the case is named, what it is applied to and where it
stands: 32,856 programs, graded on every type, binder, member and receiver. None is wrong,
and 8114 members are published, so it doesn't pass by saying nothing. A second test holds the
type of an argument not written as the fields. `infer_receiver_at` gains the case of a stray
comma, `X ("s".Length, 1,)`, where FCS counts the comma's empty place.

## Mutations

Failures are the grid's, unless a test is named.

| Mutation | Result |
|---|---|
| Every argument read as the fields (`main`) | caught, 3324 failures |
| A function of the fields typed as a written case | caught, 450 |
| A case in parentheses read as one that is not | caught, 368 |
| Unchecked fields walked | caught, 1788 |
| The prefix kept past unchecked fields | caught, 48 |
| A wrong number of fields read as the fields | caught, 1456 |
| A named field, the only one, read as its value | caught, 1269 |
| A named field of several read as its value | caught, 684 |
| Fields walked after their result failed to relate | caught, 1047 |
| Exceptions read as functions | caught, 252 |
| An abbreviated exception's fields counted | caught, 84 |
| Stray commas not counted | caught, by `a_case_counts_the_fields_a_stray_comma_leaves_out` |
| `op_Equality` not read as `=` | caught, 418 |
| Any operator read as `=` | caught, 33 |
| A dotted operator read as `=` | caught, 9 |
| Any first argument read as a name | caught, 18 |
| An operator of several tokens, such as `(=)`, not read as `=` | **not caught** |

The last four rows and "stray commas" were run on the final tests. The other counts are from
before the last edit to the grid, which put some elements in parentheses, so that "any operator"
and "a dotted operator" are caught. The last row makes no visible difference: inference doesn't type `(=)` as a
value, so it publishes nothing either way. The rule stays because FCS does read `(=) x e` as
naming a field.

## Manifests

Three lines of `infer_corpus_dump.txt` move, in the reasons a binding gives for ending early.
No answer moves.

## Commands

On the pushed commit, but for those marked (1). Those ran on `28473d77`, the same patch before it was
rebased from `b2992ead` to `55629dd6`, without a conflict.

| Command | Result |
|---|---|
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | clean |
| `cargo doc` with `-D warnings`: `borzoi-sema` with all features and with none, and `borzoi-oracle-harness` | clean |
| `cargo test -p borzoi-sema --lib` | 370 passed |
| `cargo test -p borzoi-oracle-harness` | passed |
| `cargo test -p borzoi-sema --test all -- infer_ named_argument resolve_named all_case_groups` | 439 passed |
| `fold_field_census` | passed (1) |
| `corpus-sweeps.sh sema`, all 8 steps | passed (1). The corpus comparison and the corpus dump passed on the pushed commit too |
| `cargo test -p borzoi` | 1161 unit and 771 integration tests passed, and the 4 in its other targets (1) |
| `corpus-sweeps.sh lsp` | all 6 steps passed (1) |

## Not checked

- An exception's own type is still not modelled. Where another type is expected, that is left
  to 2081c.
- The groups of `--test all` not named above were not run on this commit. All of them passed
  on 2081a.
- The comparison over generated programs and the mutations were made before the rebase.
- `project-corpus-gate.sh`. No `codex` review was run, as the brief asks.

## What to look at

`may_name_a_field` and `may_be_equals` in `resolve/exprs.rs`. Everything they call positional
is walked and published.
