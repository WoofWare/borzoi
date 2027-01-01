# Can #2081 publish something that `main` doesn't?

**I found no way, and 3 million answers agree.** I compared `b07d9fe5` with the `main` it stands on (`ee4d0671`).
But one thing that you wrote isn't right, and the user should have it right.

## The correction

"The first run is main's" isn't so. **The first run is the cautious one.** `main`'s run comes second, and only if the
cautious run reports that it decided something differently (`differs`). If it reports nothing, we publish the cautious
run's answers and don't compare.

So two things have to hold, not one:

1. **The second run behaves like `main`.** It's `main`'s code with new code in it, not a copy of `main`'s.
2. **The cautious run never forgets to report.**

## Why I think that both hold

**By reading.** The two runs part in five places. In four of them the cautious run always reports it. The fifth,
`walk_inside`, reports it too, with two exceptions: inference has already given up on the function, or F# surely skips
the code. There it infers exactly as `main` does and only drops answers. Dropping can't uncover another answer at the same spot: the last type
at a spot stands, or none. If either run reaches the limit on the size of types, we publish nothing. A type in dispute
reaches later files as unknown.

**By comparing what each version publishes:** types, binders, members and receivers, and for the compiler's sources
also what each file passes on to later ones.

| | `main` | #2081 | In #2081 and not in `main`, or different |
|---|---|---|---|
| 13,395 generated files, most of them written to break this change | 3,440,326 | 3,008,581 | **0** |
| The F# compiler's sources: 11,214 passes, each file alone and by directory | 48,999 | 48,900 | **0** |

**By test.** `infer_assumption_diff` checks on the grids and the corpus that running both always gives the same as
running the second only when needed. That is point 2. Nothing in the repository checks point 1 in the future, because
it needs `main` next to it. If the change lands, there is nothing left to compare with, so that's fine.

What I can't exclude is a program that none of these contains. It would need a mistake in point 1 or 2.

## What a user could still notice, apart from missing answers

- **Find-references on a library's member can give a shorter list.** It lists the uses that inference knows, so a lost
  answer is missing from it without a word. `main` has the same weakness for every use that it can't tell, but this
  adds to it: 26 answers of all kinds in the compiler's sources, by directory.
- **The explanation in hover** changes where an answer is gone: it says why there is none.
- **Hover doesn't fall back to another type.** In 451 places a member is gone and the type of a larger expression that
  ends there is still published. Hover checks for that, and shows nothing.

## Round 5's three programs

`main` gives the same wrong answers to the first two (I ran it on them). The third shows nothing on `main` in the short
form that I tried: `let u = fun (:? int) -> 1`, alone or used later. By the comparison above, anything wrong that #2081
publishes is wrong on `main` too. So the choice is between `main`'s wrong answers and a part of them, never new ones.

#2081's branch is as it was. I've paused it.
