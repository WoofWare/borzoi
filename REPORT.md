# Report for 2084a: a union case's argument, read as FCS reads it

Commit: `b4c81d6895df8a9093683621e5a76d71b0cabfa5` on `claude/case-arguments-2084a`, one commit on `main` at `8b90ee66`.
It is `02380770f`, with round 2's finding fixed. Fixes #2084.

**Best merged with 2081b and 2081c, or just before them.** On its own it makes #2081's hole
reachable from one more place, in programs FCS rejects. See "What it uncovers".

## Round 3: the second option costs answers, so it is not taken

Walking a case's fields only where the relation was decided and held costs **9 answers with
each file alone and 6 by directory** (25426 to 25417, and 20283 to 20277), against
`295da2522`. Each is a member or a receiver. No type and no binder is lost.

```
src/Compiler/Checking/infos.fs:2692 [receiver] List.choose (fun pinfo -> if pinfo.HasSetter then Some(pinfo.SetterMethod, Some pinfo) ...
src/Compiler/Checking/infos.fs:2694 [receiver] the same, with GetterMethod
src/Compiler/SyntaxTree/PrettyNaming.fs:884 [member] Some(s.Substring(4, s.Length - 4))
src/FSharp.Core/reflect.fs:839 [receiver] typ.GetProperties(instancePropertyFlags ||| BindingFlags.Public)
tests/fsharp/regression/4715/date.fs:12 [member] Interlocked.Exchange(&_today, Some (T dt.Date))
```

Declining as well where nothing is known of the expected type costs 2 more with each file
alone (25415), and none more by directory.

2081c loses the first two and the last as well, so I expect no form of this rule to be free.
As asked, I am restacking instead: 2081b, then 2081c, then this. **Until that is pushed,
`claude/case-arguments-2084a` is still the version of round 2**, and the rest of this report
describes it.

## Round 2's three points

**1. The wrong type in valid programs: confirmed, and fixed.** With
`type D = B of obj | C of string`, `let f p = (B) (C p)` was published as `'a -> D`, for
`string -> D`. It was wider than the one shape. Of sixteen small nested programs,
`02380770f` had seven wrong, and `main` has six of those right.

A case whose equality with the expected type fails now ends the prefix
(`Incomplete::CaseConversion`), and its fields are not walked. I looked for a case where
"neither equal nor convertible" is certain. Any type may declare an `op_Implicit`, and
inference doesn't read those, so there is none, and every such failure declines. That is the
whole rule.

It does close the `obj` part of #2076: `let f p : obj = C p` and the three other shapes I
tried publish nothing now. I didn't widen the change for it.

**2. Nesting in the grid.** Eleven elements that are themselves a case or an exception, under
every head and in every place. New heads give the outer field each kind of type: `obj`, the
case's own, an interface, and one it converts to by `op_Implicit`. A new place expects `obj`.

| Over the first version of the grid, 95,148 programs | `02380770f` | now |
|---|---|---|
| Right on `main`, wrong here | 792 | 0 |
| of these, in a program FCS accepts | 608 | 0 |
| Wrong in any program FCS accepts | 789 | 0 |

`02380770f` also fails the part of the grid that the ordinary suite runs, with 12 failures.

I left cells out where a nested case meets a type inference doesn't know, or a tuple or a
`"s".Length` meets a type not its own. They are #2081: FCS rejects them all, and all but one
are wrong on `main` too. That one publishes a member where `main` has nothing. 2081c puts
them back.

**3. Cost.** `covering` (in `oracle-harness`) picks part of a grid in which any two settings
that meet still do. The ordinary suite runs that: 1366 programs in 10 s on four cores. The
whole, now 57,492 programs, runs in the existing `infer-corpus-diff` step in 135 s beside the
corpus comparison. Both use the same expectations. Files hold 200 programs, not 40, which
cuts FCS's cost by about a quarter. 2081c's grids get the same. 2081b's has 535 programs, so
I left it whole.

## What it uncovers

    let x = if b then box 1 else A 1
    if b then 1 else A ("s".Length)

The first line now ends the prefix. The second then has its fields walked, though FCS rejects
it before them, and `Length` is published. `main` publishes nothing here, but does after
`let k = [ 1 ]`, which ends the prefix there too. This is #2081's own example. I didn't close
it here, as that is 2081c's rule. With 2081c on top, nothing in any of these sets is newly
wrong.

## The generated sets, with nested cases

I put nested cases among the pieces of the 35 sets. 4622 of their 7192 files changed, with
413,228 answers on `main`:

| | Types | Binders | Members | Receivers |
|---|---|---|---|---|
| Right, now wrong: `02380770f` | 3 | 1394 | 0 | 0 |
| Right, now wrong | 0 | 2 | 0 | 0 |
| Nothing, now wrong | 0 | 12 | 33 | 33 |
| Wrong, now right | 0 | 481 | 0 | 0 |
| Wrong, now nothing | 675 | 1566 | 2222 | 2284 |
| Nothing, now right | 784 | 1204 | 352 | 375 |
| Right, now nothing | 3388 | 10622 | 944 | 944 |

FCS rejects every program with something newly wrong. They are the shape above, and a case as
an operand of an `=` whose other side is of another type (`Two ("a" + "b" = Zf q)`), which
`main` gets wrong where it stands alone.

FCS accepts 523 of the functions that lost an answer. I read a sample, not all. Those
hold a case that has to convert, or something that looks like a named field.

## What was wrong, and what changed

Inference checked every argument of a union case against the case's fields. FCS does so for
some only. With `type D = A of obj * int | B`, the valid

    let f p = A (if true then (p, 1) else ("s", 1))

was published as `string -> D`, where FCS gives `obj -> D`.

| The argument | Read as |
|---|---|
| Not written as a tuple of the case's several fields, or the case is named in parentheses | the argument of a function of exactly the fields' types |
| A tuple of the wrong length, or an element that may name a field | unchecked: nothing in it is walked, and the prefix ends |
| Anything else | the fields, as before |

An `exception` constructor's argument is read the same way.

No corpus answer is lost: 25426 (each file alone) and 20283 (by directory), as on `main`.

## Mutations

On the covering part, which the ordinary suite runs.

| Mutation | Result |
|---|---|
| The prefix kept past a case that may convert (`02380770f`) | caught, 12 failures |
| Unknown fields of a constructor in parentheses unchecked (round 1) | caught, by `a_constructor_in_parentheses_has_its_argument_checked` |
| Every argument read as the fields (`main`) | caught, 108 failures |
| A function of the fields typed as a written case | caught, 6 failures |
| A case in parentheses read as one | caught, 4 failures |
| Unchecked fields walked | caught, 48 failures |
| The prefix kept past unchecked fields | caught, 3 failures |
| A wrong number of fields read as the fields | caught, 62 failures |
| A named field of one read as its value | caught, 46 failures |
| A named field of several read as its value | caught, 34 failures |
| Fields walked after their result failed to relate | caught, 68 failures |
| Exceptions read as functions | caught, 20 failures |
| An abbreviated exception's fields counted | caught, 15 failures |
| Stray commas not counted | caught, by `a_case_counts_the_fields_a_stray_comma_leaves_out` |
| `op_Equality` not read as `=` | caught, 21 failure |
| An operator of several tokens not read as `=` | **not caught** |
| Any operator read as `=` | caught, 6 failures |
| A dotted operator read as `=` | caught, 1 failure |
| Any first argument read as a name | caught, 3 failures |

The one that is not caught makes no visible difference: inference doesn't type `(=)` as a
value, so it publishes nothing either way. The rule stays because FCS does read `(=) x e` as
naming a field.

## Manifests

Three lines of `infer_corpus_dump.txt` move, in the reasons a binding gives for ending early.
No answer moves. Round 2's fix moves none.

## Commands

All on the pushed commit.

| Command | Result |
|---|---|
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | clean |
| `cargo doc` with `-D warnings`: `borzoi-sema` with all features and with none, and `borzoi-oracle-harness` | clean |
| `cargo test -p borzoi-sema --lib` | 370 passed |
| `cargo test -p borzoi-oracle-harness` | passed |
| `cargo test -p borzoi-sema --test all -- infer_ named_argument resolve_named all_case_groups` | 440 passed |
| `fold_field_census` | passed |
| `corpus-sweeps.sh sema`, all 8 steps, the whole grid among them | passed |
| `cargo test -p borzoi` | 1187 unit and 775 integration tests passed, and the 4 in its other targets |
| `corpus-sweeps.sh lsp` | all 5 steps passed. A first run was cut off by a two-hour limit, not by a failure |
| `corpus-sweeps.test.sh` | passed |

## Not checked

- Valid programs where a nested case converts now get no answer, as in `(B) (C p)`. `main` has
  many of them right. The corpus holds none.
- An exception's own type is still not modelled.
- The groups of `--test all` not named above.
- The newest `main`. Six commits landed during these checks, one of them in the resolver
  (`192bb833`). This merges with them without a conflict.
- `project-corpus-gate.sh`. I ran no `codex` review, as the brief asks.
