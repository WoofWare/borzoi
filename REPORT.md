# Report for 2081b: nothing fixes a declared type variable

Commit: `b4abbf50f91651f51878c26c8737f89644e978aa` on `claude/declared-variables-2081b`, one commit on 2081c (`1c0d02b5`).
Fixes #2081, with 2081c. 2084a goes on top.

## What was wrong

The body of `let f<'r> (r: 'r) = ...` may not fix `'r`. FCS reports what would, and leaves the
variable open. Inference applied the relation, and only at the end rejected the function's own
type. So in

    let f<'r> (r: 'r) (b: bool) =
        ignore (if b then r else "s")
        r.Length

it published `String.Length`, and a `string` receiver. FCS has neither.

## What changed

- A relation that would fix a declared variable, or merge two of them, is undone, and the
  prefix ends there (`Scope::reject_rigid`).
- The unification table's marks, which 2081c brought in, gain one for declared variables. A
  unification reports which marked classes it fixed (`take_fixed`). Every decision used to
  scan all of a function's declared variables, and all that stand for a subtype.
- No form fits a declared variable (`Gen::inside`), which 2081c left open.

## It uncovers nothing now

On `main` alone, an earlier version of this published 174 members that `main` did not: once
`'r` stayed open, inference walked a later lambda that FCS never checks. 2081c is below it now
and stops that.

**Against 2081c, nothing goes to wrong, from right or from nothing, in any set, in rejected
programs too.** Over 74 sets, 1,301,558 answers on 2081c, with overloads told apart:

| | Members | Receivers |
|---|---|---|
| Right, now wrong | 0 | 0 |
| Nothing, now wrong | 0 | 0 |
| Wrong, now nothing | 1366 | 1516 |
| Right, now nothing | 179 | 179 |

No type and no binder moves. FCS rejects every function that loses an answer.

It costs no corpus answer: 25346 (each file alone) and 20253 (by directory), as on 2081c.

## The hole that isn't filed

You asked for small programs. FCS checks this code and keeps no node of it, or another one.
Inference publishes a type there. All five are the same on `main`, on 2081c and here.

**Two are valid programs.** The parameter is `(())`, not `()`.

| Program | At | F# | Ours |
|---|---|---|---|
| `let f () = fun (()) -> "s".Length` | `"s".Length` | no type | `int` |
| `let v = fun (()) -> 1 + 2` | `1 + 2` | `int -> int -> int` | `int` |

Our type is the one the expression has. What differs is what F# keeps: in the second it has
the type of `+` at that range. The type of `f` and of `v` is right, and so are the member and
the receiver in the first.

Three are rejected. F# drops the whole `match`, or the whole binding, and we type what is
beside the error.

| Program | At | F# | Ours |
|---|---|---|---|
| `let f () = match (1, 2) with :? int -> 3 \| _ -> 4` | `1`, `2` | no type | `int` |
| `let f () = match (1, 2) with (z: int) as (y: string) -> 3 \| _ -> 4` | `1`, `2` | no type | `int` |
| `let (\|P\|Q\|) (x: int) = 3` | `x`, `3` | no type | `int` |

They are all types and binders, never a member or a receiver, in these five.

## The tests

- `infer_declared_variables_diff`: 535 programs cross what would fix a declared variable with
  the uses after it. 1661 answers, all right. All of it runs in the ordinary suite.
- `infer_inside_diff` gains the grid of forms met with a declared variable: 1408 programs, of
  which 704 run in the ordinary suite. None is wrong.
- `infer_class_lookups` gains three sources. On `main` the count of class lookups grows by
  29.8, 15.6 and 42.1 times for a source eight times longer. Now it grows by 7.3, 7.8 and 7.9.
- `a_unification_reports_exactly_the_marked_variables_it_fixes`: the marks against a scan of
  every variable, over 2048 random runs.

## Mutations

| Mutation | Caught by |
|---|---|
| A decision may fix a declared variable | `nothing_fixes_a_declared_type_variable` and 1 more |
| An equality may fix a declared variable | `nothing_fixes_a_declared_type_variable` and 1 more |
| A declared variable not marked | `every_declaration_form_agrees_with_fcs` and 3 more |
| Two declared variables may merge | `a_unification_reports_exactly_the_marked_variables_it_fixes` |
| A declared variable may be bound | `a_unification_reports_exactly_the_marked_variables_it_fixes` and 2 more |
| A merge forgets a class's declared variable | `a_unification_reports_exactly_the_marked_variables_it_fixes` and 4 more |
| Any open variable taken as declared | `an_unannotated_parameter_never_generalises_under_declared_variables` and 3 more |
| A decision may fix a subtype's variable | `pipes_and_composition_over_assembly_functions_agree_with_fcs` and 2 more |
| A subtype's variable not marked | `every_signature_shape_in_every_use_form_agrees_with_fcs` and 3 more |
| A subtype's variable may be bound | `a_unification_reports_exactly_the_marked_variables_it_fixes` and 3 more |
| An equality that fixed a subtype's variable forgotten | **not caught** |
| Tainting a declared variable does not reject | **not caught** |

The two not caught are rules of `main`'s, which this change asks of the marks instead of by a
scan.

- The first never fires in the corpus, in 105 tests of loosened uses, or in 1111 files of
  random programs. `main`'s scan covered the case, so I kept it.
- The second, dropped on `main`, isn't caught by its nearest tests there either.

Those searches were made on an earlier branch, `claude/undecided-expectation-2081`.

## Manifests

None moves.

## Commands

All on the pushed commit.

| Command | Result |
|---|---|
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | clean |
| `cargo doc` with `-D warnings`: `borzoi-sema` with all features and with none, and `borzoi-oracle-harness` | clean |
| `cargo test -p borzoi-sema --lib` | 371 passed |
| `cargo test -p borzoi-oracle-harness` | passed |
| `cargo test -p borzoi-sema --test all -- infer_ named_argument resolve_named all_case_groups` | 442 passed |
| `corpus-sweeps.sh sema`, all 8 steps, the whole grids among them | passed, the last on a second run (1) |
| `cargo test -p borzoi` | 1201 unit and 787 integration tests passed, and the 4 in its other targets |
| `corpus-sweeps.sh lsp` | all 5 steps passed |

(1) `infer-extension-damage` failed at first: "FCS did not check it" for 8 of its 82,403 files.
That is said where F# gives no answer for a file, before anything of ours is graded. Other heavy
jobs were running. Run again by itself, it had no violation. I didn't look further into why F#
failed on those eight.

## Not checked

- The newest `main`. Nine commits landed since its base, none in sema. This merges with them
  without a conflict.

- The groups of `--test all` not named above.
- `project-corpus-gate.sh`. I ran no `codex` review, as the brief asks.

## Still wrong, on `main` too

- What waits for 2084a: a case applied to the wrong number of fields, or to one given by name,
  and `let f p : obj = A (mono p)`.
- A function applied to too many arguments, which 2081c's report describes.
- A method call on a receiver of unknown type (#2139), and the overload of a call whose result
  F# rejects (2081c's report).
- The code F# keeps no node of, above.
