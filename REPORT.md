# #2275: read a `let` right after the end of another as a new definition

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its sixth review now.** The branch under it was clean in its first round, so compare this one with `373ae6228`. The fifth review's finding is your case A: an older mistake. Branch `claude/raw-let-is-no-body-2275`, one commit, `20ac526f7`, on the restarted `do` branch, `claude/a-do-block-ends-if-nothing-else-is-wrong-2124` (`373ae6228`), which is on `main` at `a8aefb162`.

## The new base

The `do` branch now only reports the first missing end, and only if the parser's rules find nothing else. That changes nothing here. No manifest moves, and the tables below have the same numbers against today's `main`, in 1,042,542 files. I didn't repeat the table with a continuation after every other line (302,892 files), the random searches or the subagent.

## Since the fifth review

**The finding:** ` open System; let x = 1⏎ let y = 2⏎let z = 3` is accepted, and F# rejects it at both later `let`s.

**`main` accepts ` open System; let x = 1⏎ let y = 2` too.** F# wants the second `let` further right than the first, and our layout filter doesn't know that. `main` only rejected the longer file for the `let z`, which is fine by itself. So this change isn't at fault, and this commit's parser changes are the same as in the last round.

- **The commit message** has the smaller file, and says that a mistake which we miss already can lose its second error.
- **Your property, against `main`:** 447,228 files where the first `let` follows `open …;`, `let …;`, an attribute or something else on its line, with 21 kinds of line after it and then a last `let`. 134 are newly accepted, and **`main` accepts all 134 without that last `let`.** 5,242 valid files are newly read right, and no valid file gets worse. 750 more valid ones are no longer rejected, but get another tree, as F# records their `use` as a `let` (known, see below).
- **The same property as a test:** `a_last_let_hides_no_mistake`. A test can't ask `main`, so it asks whether we miss the mistake without the last `let` as well, in 8,208 files. It leaves out modules that `=` opens, as the rule of this change doesn't apply there. No part of the change can be undone to make it fail; it only guards against a new kind.

**Issue text for the older mistake:**

> TITLE: Keep a `let` open if it isn't the first on its line
>
> F# rejects these two files with FS0058, and we accept them:
>
> ```fsharp
> [<A>] let x = 1
> let y = 2
> ```
>
> ```fsharp
> open System; let x = 1
> let y = 2
> ```
>
> A `let` that comes after something else on its line isn't a "block `let`" for F#'s layout filter (`CtxtLetDecl(false, _)`). Its offside rule for a `let` only matches `CtxtLetDecl(true, _)`. So such a `let` stays open, and a later `let`, `type` or expression that starts left of it gets FS0058. `open` doesn't.
>
> Our filter closes both kinds: the arm for `Context::LetDecl` in `lexfilter/offside_pops.rs` also pops the context if `block_let` is false. It then puts in a separator that F# doesn't have.
>
> The fix may be one more condition on that arm. I haven't tried it. It changes the tokens of broken files too, so manifests may move.

## Since the fourth review

**1. `do` and `do!`.** I took them out, as you asked, and looked at every file of the table with each of your three continuations. 32 invalid files were still newly accepted. In those, the `do` is on the right of the *second* `let`, so it has nothing to do with reading it as a body:

```fsharp
  let x = 1
let y =
  do ()
    : unit
```

`main` accepts the last three lines by themselves. The hole is in `do`: F# always wants an end after its block, and we let it be missing. Closing it is one small function, so **it has its own branch and its own report, `cloud-report/do-block-end`.** With that under it, this one can read a `do` as the body, as in the version that you reviewed, and needs no special case. The parser here is the same as in `3cf6e326b`.

**2. The test of the `in`** now wants the first error that F# reports to be at the `in`, and ours too. All 600 files do that.

**The look from the other side,** both branches together against `main`:

| files | newly read right | no longer accepted | **newly accepted** | **valid and worse** |
|---|---|---|---|---|
| the table: 34,320 | 684 | 128 | **0** | **0** |
| each of them ending in `: unit`, `then g()` or `, 2`: 205,920 | 2,860 | 820 | **0** | **0** |
| the same after every other line: 302,892 | 1,217 | 200 | **0** | **0** |
| 33 kinds of body with 23 continuations: 15,300 | 614 | 18 | **0** | **0** |
| 205,753 from our own tests | 16 | 10 | **1** | **0** |
| 6,761 real files | 0 | 0 | **0** | **0** |

**The one is `module A =⏎    ;;⏎    let x = 1⏎let z = 3`.** F# wants something in the module before the `;;`. `main` already accepts `module A =⏎    ;;`, and only rejected the whole file because of the second `let`. That can happen with any mistake that we already miss, so I don't claim that no invalid file is newly accepted. The random search and the subagent below found such files too, and each has an older mistake that `main` accepts in a smaller file.

## This one first, or only the module-declarations branch?

**I recommend this one first, and then the other.** The other is the better fix, but it's far from landing:

| | this one | module declarations |
|---|---|---|
| parser source | 2 files, +56 −18 | 11 files, +509 −307, and nine unmerged branches under it |
| manifests | about 1,100 lines | about 29,000 lines |
| state | four reviews | never reviewed; its last commits are unfinished, and so are its manifests |

In the table of 34,320 files below, against `main`:

| | this one | module declarations |
|---|---|---|
| valid files newly read right | 684 | 5,047 |
| valid files read wrong that `main` reads right | 0 | 0 |
| invalid files no longer accepted | 128 | **3,092** |
| invalid files newly accepted | 0 | **21** |
| broken files that lose a declaration | 0 | 43 |
| broken files that only get some back | 3,823 | 16,765 |

- **The 21 are one kind:** a `let` left of the one before it, a single `;`, and then an `extern`, as in `  let x = 1⏎let y = 2;⏎extern int f()`. F# rejects that, as it wants an `in` after the `;`. It's a fault of that branch, and `main` doesn't have it. The smallest of the 43 have the same `;`, before a `type`.
- **It does more than I had said:** it also stops accepting 3,092 invalid files. So it's worth finishing, whatever happens here.
- **It isn't ready on other input either.** In a random search on 26 December, a version of it newly accepted 32 broken files and had one panic. I haven't repeated that since.

**What landing this first costs:** the other branch will replace most of these 56 lines. What stays is the tests: `what_follows_a_let_with_no_separator` has every kind of definition in every place, and pins what we still get wrong, so it'll show what the other branch fixes. This one also helps now: 172 of the 302 broken files that #2453 made worse come back with it.

**Landing only the other** would leave F#'s `  let x = 1⏎let y = 2` rejected until that whole stack is through review.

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

**The line in `directive_run_grid`** is gone, now that #2453 is on `main`.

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

So I didn't add a second fix here.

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

About 1,100 lines go and 21 come. The 21 are `let`s that we lose after a `;;` in broken files (#2124).

## Checks

On the pushed commit:

| check | result |
|---|---|
| `cargo fmt --check`, workspace Clippy, featureless Clippy for `borzoi-cst`, strict rustdoc | pass |
| `borzoi-cst`: unit tests | 1,390 pass |
| `borzoi-cst`: all other tests | 4,428 pass |
| the `recovery` sweep, whose manifests move | 7 pass |

The wider runs are older, on `9dddaa8f7`:

| check | result |
|---|---|
| `cargo fmt --check`, workspace Clippy, featureless Clippy for `borzoi-cst`, strict rustdoc | pass |
| `borzoi-cst`: unit tests | 1,374 pass |
| `borzoi-cst`: all other tests | 4,349 pass |
| `borzoi-cst`: corpus sweeps | 25 pass |
| `borzoi-sema` | 2,308 pass |
| `borzoi` (the server) | 2,094 pass |
| the generator, the printer and the oracle harness | 376 pass |

**Each part undone by itself,** on `7b4d8fbd0`, the same change before this rebase:

| undone | what fails |
|---|---|
| a `let` isn't the body | nine tests: four in `parser_diff_let_bindings`, and five grids |
| no `in` ends the second `let` | `no_in_ends_a_let_after_an_unseparated_one` |
| the lookahead for attributes | `attributes_stay_on_a_let_before_an_unseparated_one` |
| `do`, `fun` and the like as a body | `what_follows_a_let_with_no_separator` and three grids |
| only after a binding with no error | `record_fields_whole_and_cut_short` |

I ran the first two with the `let`, recovery, grid and print tests, and the others with the `let` tests or those and the grids that the change moves.

## Left to CI

- The sweeps of `sema` and `lsp`. The first six of `sema`'s eight passed before a two-hour limit cut the run off.
- The project gate.
- macOS.

## PR text

TITLE: Read a `let` right after the end of another as a new definition (#2275)

F# accepts this file, and we rejected it:

```fsharp
  let x = 1
let y = 2
```

The second line is left of the first `let`'s block. So it ends that `let`, and the layout filter puts no separator between the two. We took whatever came next for the first `let`'s body.

F#'s grammar lets a definition follow another with no separator, so a `let` there is a new definition. An expression can't follow like that, so it's still the first `let`'s body. We now do the same:

- A `let` in that place is a new definition. No `in` can end it, and we report one where F# does.
- `do`, `do!`, `fun` and `function` start an expression there. We read each as a declaration of its own, and now read it as the body.
- A broken `let` right before another `let` stays a declaration, and so does what follows it.

### What we still reject

This fixes one definition after an indented `let`, and no more. These files are valid too, and we still reject them, because we want a separator between declarations where F# doesn't (#2124):

- a third definition on the next line
- a `let` in the same place after `  open X` or `  let x = 1 in`
- any definition in that place in a module that `=` opens
- a `type` or a `module` in that place

The new test lists the rest, such as a `let` with attributes in `begin … end`.

## Verification

- In a table of 34,320 generated files, 684 valid ones are newly read right. No valid file that we read right before is lost, and no invalid one is newly accepted. The same goes for 509,000 files with `: unit`, `then g()` or `, 2` added to these.
- A file with another mistake that we already miss can now be accepted, as its second `let` was all that we rejected. One source in our tests does that: `module A =⏎    ;;⏎    let x = 1⏎let z = 3`. ` open System; let x = 1⏎ let y = 2⏎let z = 3` is another, and `main` accepts it without the `let z`. `a_last_let_hides_no_mistake` checks that for 8,208 files.
- `what_follows_a_let_with_no_separator` compares 1,295 files with F#: each kind of expression and definition, in each place. The readings that are still wrong are written down by place.
- About 1,100 lines leave the recovery manifests: declarations in broken files that we now keep. 21 come, all `let`s that we lose after a `;;` in broken files.
- A random search over 19.2 million edited and composed files found no valid file that we read right before and read wrong now. 34 valid ones go from a wrong tree to rejected.
