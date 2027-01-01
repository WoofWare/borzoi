# #2275: read a `let` right after the end of another as a new definition

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its third review.** Branch `claude/raw-let-is-no-body-2275`, one commit, `7b4d8fbd0`, on `main` at `7ffdad020`.

**It needs no new push:** the commit applies to today's `main` unchanged. I tested it there in a local copy, as `main` has gained two parser changes since:

| `main` at | what I ran | result |
|---|---|---|
| `ee4d0671a` | all of `borzoi-cst`'s tests, and the `recovery` sweep | 4,379, 1,377 unit tests and 7 pass |
| `6688e4816` (with #2457) | the unit tests, the `let`, recovery, grid, prefix-operator and parser-table tests, and the `recovery` sweep | 1,380, 580 and 7 pass |

**Once #2453 lands, this conflicts in one file,** `directive_run_grid.txt`. Take `main`'s version of it whole: I tried the two together (`d18745ee4` with this commit on top), and with #2453's file the directive grid and all the `let` tests pass, 250 in all. Nothing else conflicts.

## What it fixes

F# accepts this file, and `main` rejects it:

```fsharp
  let x = 1
let y = 2
```

The second line is left of the first `let`'s block, so it ends that `let` with no separator after it. We took what came next for the first `let`'s body. F# only does that if it's an expression.

- `do`, `do!`, `fun` and `function` start an expression too. We read each as a declaration of its own, and now read it as the body.
- No `in` can end the second `let`. We report the error at the `in`, as F# does.
- A broken `let` right before another `let` stays a declaration, and so does what follows it.

## Since the second review

**The table** (`what_follows_a_let_with_no_separator`) now has every kind of definition in every place, the file level included. It has the example above, and we read all of them there. The one place where we still reject valid files is a module that `=` opens. The test pins that, so it will fail when we get it right.

**The line in `directive_run_grid`** is still there: `#if !U`, a carriage return, a `let`, `#endif`, and another `let`. F# rejects this file, `main` rejects it by luck, and we now accept it. #2453 adds the error that F# gives. If it lands first, the line goes. If this lands first, we accept such a file in the meantime.

**The text** is rewritten, and it no longer claims too much. The old message said that two things were still wrong. The subagent showed that there are more.

## What it doesn't fix

It fixes one definition after an indented `let`. All of these are valid, and both `main` and this branch reject them:

| file | |
|---|---|
| `  let x = 1⏎let y = 2⏎let z = 3` | **a third definition: the likeliest one in real code** |
| `  let x = 1 in⏎let y = 2` | after an `in` |
| `  open X⏎let y = 2`, and the same after a `type` or an `exception` | after another kind of declaration |
| `module M =⏎    let x = 1⏎  let y = 2` | in a module that `=` opens |
| `  let x = 1⏎type T = int` | before a `type` or a `module` |

They have one cause: our list of declarations wants a separator where F#'s grammar has none. `claude/module-declarations-2124n` changes that. In a table of 34,320 files of this kind, F# accepts 7,861:

| | reads right |
|---|---|
| `main` | 2,324 |
| this branch | 3,008 |
| the module-declarations branch | 7,371 |

So I didn't add a second fix here. That branch needs its own review, and it newly accepts 21 invalid files of this table.

## The subagent

It had the code and the issue, and compared 156,993 files with F#.

- **No valid file that `main` reads right is read wrong.** 3,879 valid files go from wrong to right.
- It found the third definition, the `in` and the other gaps above. The commit message names them now.
- 37 invalid files are newly accepted. For each kind, `main` already accepts a smaller file with the same error.
- Two more gaps that `main` has as well: `[<A>] let x = 1;;⏎let y = 2 in y` gets the wrong tree, and `[<A>]⏎let x = 1⏎in ()` is rejected. The module-declarations branch reads both right.

## The random search

46 minutes on new seeds, against `main` at `9dddaa8f7`:

| input | sources | differ | worse | better |
|---|---|---|---|---|
| edited files | 15,000,000 | 60,843 | 772 | 49,328 |
| composed programs | 4,200,000 | 2,850 | 276 | 1,582 |

- **No valid file that `main` reads right is read wrong.** 34 valid files go from a wrong tree to rejected.
- **52 invalid files are newly accepted.** I traced all of them: `main` accepts a smaller file with the same error for each. A script found it for 48, and I reduced the other four.
- The rest lose a declaration in a file that F# rejects. I classified these last time, and didn't again: the parser hasn't changed since.

## Moved manifest lines

1,103 lines go and 22 come, as last time. The 22 are the directive line above, and 21 `let`s that we lose after a `;;` in broken files (#2124).

## Checks

The full runs were on `9dddaa8f7`. I then rebased over three commits to `main`, and none of them changes the parser.

| check | result |
|---|---|
| `cargo fmt --check`, workspace Clippy, featureless Clippy for `borzoi-cst`, strict rustdoc | pass |
| `borzoi-cst`: unit tests | 1,374 pass |
| `borzoi-cst`: all other tests | 4,349 pass |
| `borzoi-cst`: corpus sweeps | 25 pass |
| `borzoi-sema` | 2,308 pass |
| `borzoi` (the server) | 2,094 pass |
| the generator, the printer and the oracle harness | 376 pass |
| after the rebase: the `let`, recovery, grid and print tests of `borzoi-cst` | 970 pass |

**Each part undone by itself,** on the pushed commit:

| undone | what fails |
|---|---|
| a `let` isn't the body | nine tests: four in `parser_diff_let_bindings`, and five grids |
| no `in` ends the second `let` | `no_in_ends_a_let_after_an_unseparated_one` |
| the lookahead for attributes | `attributes_stay_on_a_let_before_an_unseparated_one` |
| `do`, `fun` and the like as a body | `what_follows_a_let_with_no_separator` and three grids |
| only after a binding with no error | `record_fields_whole_and_cut_short` |

I ran the first two with the tests of that last row, and the others with the `let` tests or those and the grids that the change moves.

## Left to CI

- The sweeps of `sema` and `lsp`. The first six of `sema`'s eight passed before a two-hour limit cut the run off.
- The project gate.
- macOS.
