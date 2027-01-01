# The names inside expressions, copied: report

**Stands on `claude/name-table-libraries` (`ed38f9ab8`).** Branch `claude/name-table-locals`, one commit, `a066f70d82c293044081cf2d3f72b9ebd0c6fac0`. Tests only: nothing in the product changes. First handed over on 31 December 2026, rebased on 1 January 2027.

**What the rebase changed.** `let (private X) = 1` is private here too, and the hidden forms have their exact places.

**Checks on this base**, for this branch alone: `cargo fmt --check`, clippy on sema and the harness, and the 22 tests of the oracle, the model and the hostile inputs' table pass. The rest is left to CI: I didn't run sema's full suite again. Figures further down are from before the rebase.

## In short

- The model now follows what an expression binds, and where that is in scope: parameters, local values, functions and patterns, `match` clauses, loops and handlers.
- **`let rec (f: int -> int) = … f (x - 1)` with an older `f` is right now.** F# rejects the whole group, so it declares nothing and the older `f` stays in sight. That was the one kind that the spike still had wrong.
- Over 372 random projects, the last run on this version, 1.2 million entries agree with F#'s and none differs. In runs before the last small changes it was 743 projects and 2.5 million.
- Members, object expressions and computation expressions are marks inside, as is anything after a local `let` with an attribute, which F# doesn't allow.

## What F# does that I didn't expect

The random functions showed me each of these:

- **Parameters are functions of one another.** In `f (X: int) (Y: int)`, `X` is in scope at `Y`'s type. In a tuple it isn't.
- **A parameter that isn't just a name is matched in the body**, after all the others. Whether `X` is just a name depends on what's in scope: it may be a union case.
- **A pattern on a path that leads nowhere binds nothing**, whatever is in it. But a single unknown name with arguments does bind them, and so does a constant with arguments, though F# reports both.
- **The return type** sees the parameters. A recursive function's doesn't see its own name.
- `let (X) = 1` is a pattern, and `X` may be a case. `let X = 1` never is.

Two fresh testers then tried to break this branch and the next one together. What they found is in the next one's report. The part that belongs here is fixed here:

- A parameter's attribute doesn't make it a pattern, and is read before any of the parameters is there. So is an attribute of what is returned.
- An operator may be a parameter: `let apply (+) a b = a + b`.
- A tuple counts as several parameters only in one pair of parentheses.
- A name with a capital is bound twice, as it might have been a case. So in `k (Some X) X`, the last one wins.
- Beside a spread in a record, `{ ...r }`, nothing is known.

## How I know

- **Random functions** that bind the same three names again and again, in every way above. The tables are compared at every name that F# looks up. The normal suite makes 100 projects.
- **Small programs**, one for each form.
- **Faults.** With the next branch I put 61 faults into the two, one at a time. The tests catch 59. The other two: attributes of another library with the name of one of F#'s, for which I have no library, and an attribute found through a module that isn't known in full. 42 of the 61 ran before the testers' fixes, and I haven't run those again.

An earlier version of the random functions had no return types and no active patterns as parameters, and the testers' old programs showed both to be wrong. So the generator is only as good as its list of forms.

## Not done

- Members, object expressions, computation expressions and quotations with splices aren't followed. The first of these matters most.
- **Names that F# makes up.** For a parameter that isn't a name, F# invents one, such as `_arg1`. A program that uses that name itself gets the wrong answer.
- Where an error makes F# leave out a pattern or a function because of its types, the model doesn't see it.

## Worth an issue: a bug of our parser

F# accepts this, and `borzoi-cst` reports errors and loses the function's body. On one line it's fine.

```fsharp
type I = abstract F: int -> int
type J = inherit I
let f F =
    { new J
      interface I with
        member _.F(F) = F }
```

## Checks

On this branch alone:

| Check | Result |
|---|---|
| `cargo fmt --check`, clippy on sema | clean |
| the tests of the model, of the oracle and of the hostile inputs' table | 21 pass |

The next branch's report has the full checks for both.
