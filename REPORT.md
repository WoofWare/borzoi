# Report for #2081: far fewer wrong types in code that F# doesn't check

**The comparison with `main` found no new wrong answer.** Commit: `64e0cab58fb23f80aa69144f1faec719370995e5` on `claude/unchecked-insides-2081`,
one commit on today's `main` (`3605cf15`). This answers round 7, and is ready for round 8.

## The price, taken again on today's `main`

| | `main` | This change | Lost |
|---|---|---|---|
| Answers in the F# compiler's sources, read by folder | 20,275 | 20,249 | **26** |
| The same, with each file read alone | 25,404 | 25,331 | 73 |
| Library names that we find in the test projects, of 11,890 | 8,244 | 8,232 | **12** |

It hasn't moved since the last report. #2578, which is new in `main`, compares whole find-references lists for what the projects themselves declare. None of those lists changes.

## PR text

TITLE: Publish far fewer wrong types in code that F# doesn't check (#2081)

```fsharp
let f p =
    let v = both u (fun z -> mono p)    // `u` is a value that we can't type
    p                                   // F#: 'a -> 'a. We said bool -> bool.
```

F# checks some expressions against the type that the surrounding code expects before it looks inside them: a lambda, a union case with its fields, a tuple, an `if` without an `else`, and a `while`. If that check fails, it skips the inside. It also drops a lambda, a function or a `let` if it rejects its pattern. We inferred that code anyway, and let it fix types outside it.

Now, if we can't tell whether F# checks such code, we publish nothing from inside it, and nothing that depends on it. Knowing less can make inference say more, so we infer the file twice, once assuming that F# checked the code and once assuming that it may not have. We publish only what both give.

**This gives far fewer wrong types, not none.** The reviews found rarer and rarer kinds of such code, always in a program that F# rejects. There are probably more.

**It adds no wrong answer.** We compared it with `main` on 16,110 generated files, where `main` gives 4.1 million answers, and on the F# compiler's sources. It never gives an answer that `main` doesn't.

**The price** is paid in valid code too, where we can't tell whether F# checks a part of it:
- 26 answers in the F# compiler's sources, read by folder (20,275 to 20,249), and 73 with each file read alone.
- 12 of 11,890 library names in the test projects, all in WoofWare.PawPrint.Domain.
- Find-references on a library's member can list fewer uses, for the same reason, and doesn't say so. `main` has the same weakness for every use that it can't tell.

**It doesn't cover** code that F# checks and whose types it then throws away (#2461), or the arguments of a method that is called on something of unknown type (#2139).

This restarts `claude/undecided-forms-2081c`, which took five rounds of Codex. This one is at its eighth. The sixth and the seventh found no wrong type.

Fixes #2081.

## Round 7's three findings

**1. A tuple with an element that F# may give up on: fixed.** It took about 20 lines, and only for what you named: plain tuples of the same length on both
sides, also when nested. Each name now loses its type only if the element that it is bound to may have been given up on. F# allows this, because it
checks each element by itself and recovers from a mistake inside it. So `let s, f = "s", fun { X = (x, y) } -> x` keeps `s` and `s.Length`.

It wins back nothing in the compiler's sources or the test projects, so the price stays the same.

The new grid `paired` checks it: 14 ways to write the tuple, 7 values for the name that should keep its type, 9 for the one that may lose it, and up to 7 uses
of each, in a module and in an expression. F# agrees with every answer. Each part of the fix is needed:

| Undone | What the ordinary tests say |
|---|---|
| The whole fix | the program from `KEPT` like the one above, and one of the grid, lose their answers |
| The tuples must have the same length | 16 wrong answers |
| Neither is a `struct` tuple | 4 wrong answers |
| Tuples inside tuples | 1 lost answer |
| A name still loses its type if its own element may be given up on | 108 wrong answers in the grids, 112 in the spellings, and 12 in the programs outside both |

**2. The spellings** are now grouped by what the trusting run gives, and compared within each group. That is 1,016 comparisons, none of a spelling with
itself. The old number, 1,416, counted those. All agree. If I let only `((x: int))` lose its type, 30 differ.

**3. What F# can't judge** in that test must now be nothing, and it is.

## The comparison with `main`

On this commit, against the `main` under it:

| | `main` | This change | In this change and not in `main`, or different |
|---|---|---|---|
| 16,110 generated files | 4,077,953 | 3,577,376 | **0** |
| The F# compiler's sources: 11,214 passes, each file alone and by directory | 48,999 | 48,900 | **0** |

New since the last comparison are the 100 files of the grid `paired`, and 5 with a comma too many in such a tuple. We publish nothing in those 5.
What is compared is every type, binder, member and receiver, and for the compiler's sources also what each file passes on to later ones. Most generated programs are written to
break this change, and F# rejects most of them, so their losses say nothing about real code.

**The whole grids:** 103,463 programs, no wrong answer. `infer_inside_ungraded.txt` names every combination whose types F# can't judge. The grid `paired` has none.

## Known, and not fixed

For the follow-up issue, as in the last report. `main` gets it wrong too, and F# rejects the program:

```fsharp
let f = fun (A (v: unit)) -> v "s".Length    // `A` has an `int`
```

The annotation doesn't fit the case's field, so F# binds no `v` at all. It then skips the argument of `v`, and we publish what's in it. The same goes for
such a pattern in a function or a `let`.

Rounds 5 and 6, the random hunt (62,267 functions; no wrong answer in the 7,418 that F# accepts) and the undo checks for the other parts are in the last version of this
report, `537cd337`. Only the tuple part of that code has changed since, and I didn't run the hunt again. I used no subagent, to save quota.

## Checks

All on `64e0cab5`, the final commit:

| Check | Result |
|---|---|
| `cargo fmt --check`; clippy for the workspace, and for `sema` without features; docs, with features and without | pass |
| `cargo test -p borzoi-sema` | 380 in the library, 444 about inference and 1,528 others pass |
| `cargo test -p borzoi`; `cargo test -p borzoi-oracle-harness` | pass |
| Sweeps `infer-corpus-dump`, `infer-corpus-diff` (with the whole grids), `infer-incremental`, `infer-extension-damage`; the census | pass |
| `project-corpus-gate.sh resolution` (I didn't run its other steps) | passes |
| `corpus-sweeps.test.sh` | passes |
| The cost sweeps of `walk_cost_scaling` | ignored on Linux. They passed on the Mac for round 7, and I didn't run them again |

`main` has moved by six commits since. It merges without a conflict, and I haven't run the checks on that.
