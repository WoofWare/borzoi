# #2275: read a `let` right after the end of another as a new definition

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**A restart, ready for its second review.** Branch `claude/let-after-a-let-2275`, one commit, `a82faac4d`, straight on `main` at `d6fdcd59b`.

It restarts `claude/parked-raw-let-is-no-body-2275`, which took six rounds. The independent reviewer's verdict is on `claude/cloud-notes-2275-2275`.

## Since the first review

**The finding was right,** and it has the same root as #2594. The second `let` has no separator before it, and F#'s filter never closes such a `let` at a token that is no further right (`CtxtLetDecl (false, _)`). Ours does. In `let y⏎= f⏎  g` it closes at the `=`, which then gets no block, and `f` and `g` are read as one call.

**Now the second `let` is only a definition if the `=` of each of its bindings still has its block.** If not, we do what `main` does.

**It's not the only such place.** I cut 12 forms of the second `let` at each one and two of its token boundaries, with the rest at six columns around it and a line after it. F# judged every file whose verdict changes:

| of 1,249,320 files | the version you reviewed | now |
|---|---|---|
| valid, newly read right | 141,956 | 109,472 |
| **valid, accepted with a wrong tree** | **3,462** | **0** |
| **invalid, newly accepted** | **76,989** | **0** |

All of the wrong ones are in `begin … end`, and the filter had closed the `let` before its `=`. Cuts after the `=` and lines after the body are fine. The 32,484 valid files between 141,956 and 109,472 are rejected, as on `main`.

**Two random searches** with 18 kinds of head and 20 kinds of body found one more place: an `and` further left than the `let` closes it too, so the `and`'s own `=` has no block. That's why the condition looks at every binding. In 1,769,566 files, 73,993 valid ones are newly read right now, and nothing newly accepted is wrong.

**One difference from what you asked:** the condition only holds in `begin … end`. At the top of a file, such a `let` is left of every context, and there F#'s filter gives the `=` no block either, so we have F#'s tree. Declining by column would have cost about 41,000 valid files of the table.

**`main` has no such mistake** for a `let` that isn't after another one. F# rejects the eleven files that I tried, such as `[<A>] let y⏎= f⏎  g`. `main` accepts one of them, `open System; let y⏎  = f⏎    g`, which is #2594. So there's no new issue. **Once #2594 is fixed, the condition can go.**

## What it does

F# accepts this file, and `main` rejects it:

```fsharp
  let x = 1
let y = 2
```

The second line is left of the first `let`'s block, so it ends that `let` with no separator after it. We took the second `let` for the first one's body.

## What I claim

**A `let` or `use` that follows the layout end of a module-level `let`, with no separator between them, is never that `let`'s body: it's the next definition, and no `in` can end it. What we do with anything else in that place doesn't change.** In `begin … end`, that's only so if the layout filter hasn't lost a block of the second `let`, as above.

- **No valid file is newly rejected,** and none that `main` reads right gets another tree.
- **Invalid files can be newly accepted,** but only if `main` has an older mistake that the second `let` used to hide.

## The sixth review's question

**Did my files have an attribute between an `in` and a `let`?** Yes, 1,884 of the 1,042,542. But the mistake needs one more `let`, further left and not at the start of its line. 114 files had that, all from our own tests, and no valid one of them got worse.

**My random search had found it in December.** It had 49 valid files that `main` accepts and the old branch rejected, all with an attribute on its own line between an `in` and a `let`. I only reported "34 valid files go from a wrong tree to rejected", as `main` takes the attribute off its `let` there. That was a newly rejected valid file, and I should have said so. I don't know why I wrote 34 and not 49. **None of the 49 changes now.**

## The change

Almost all of it is in `expr_atom.rs`:

- **A `let` isn't a body** where `parse_module_let` looks for one after a layout end.
- **`definition_starts_at`** decides if it's the next definition, and has the condition above. `decls.rs` tells it whether it's in `begin … end`.
- **`definition_only`:** no `in` ends a `let` in that place.
- **`module_let_is_inline_in_expr`,** the lookahead for attributes: a `let` after a layout end isn't a body there either. After a real `in` it still is.

`do`, `do!`, `fun` and `function` are read as on `main`. So this no longer needs the `do` branch.

## How I know

I compared the version of the first review with `main` on about 10.4 million files, with trees and errors. F# then judged each of the 358,678 files that differ.

| | my older tables and our own tests | made for this |
|---|---|---|
| valid, newly read right | 11,641 | 9,937 |
| valid, no longer rejected, but with another tree | 750 | 40 |
| **valid and worse** | **0** | **0** |
| invalid, no longer accepted | 1,452 | 2,081 |
| invalid, newly accepted | 199 | 387 |

- **With the condition,** nothing changes in these tables but 12 valid files, which are rejected as on `main`. The table has that already.
- **Made for this:** every sequence of three lines from 20 kinds, of four from six, and of five from three, in eleven kinds of module or file, and three million random files of four to eight lines.
- **6,761 real files:** none changes.
- **Of the 790 with another tree,** 752 have a `use`, which F# sometimes records as a `let`. 36 have a `do`, which is read as on `main`. I didn't look into the other two.

**The 586 newly accepted files** each have an older mistake:

| files | |
|---|---|
| 551 | `main` accepts the file without one of its lines, and F# still rejects that |
| 32 | they end in a `do` with no end, as in `do ()⏎  : unit`. With `claude/a-do-block-ends-if-nothing-else-is-wrong-2124` as well, all 32 are rejected again |
| 3 | a `;;` right after `module M =`, which `main` accepts by itself |

The reviewer had 52 of these in their own files. The number depends on the files and says little.

I sent no subagent, as you asked.

## The new test

`every_four_lines_of_lets_and_attributes` has the 6,561 files from the verdict: each sequence of four lines from `let x = 1`, `let x = 1 in` and `[<A>]`, at columns 0, 2 and 4. It pins what is wrong with each, and no kind of mistake may be new compared with `main`:

| | `main` | now |
|---|---|---|
| F# accepts, we reject | 577 | 550 |
| F# accepts, we have another tree | 10 | 0 |
| F# rejects, we accept | 50 | 51 |

The one that comes is `  [<A>]⏎    let x = 1⏎  let x = 1⏎let x = 1`. `main` accepts it without the last line, and F# doesn't (#2594).

**The tests from the old branch** stay, as the verdict says. `what_follows_a_let_with_no_separator` now pins `do`, `do!`, `fun` and `function` as another tree.

## Checks

The first row, and the tests of `let`s and declaration sequences, ran on the pushed commit. The others ran on `4fe567d0d`, and since then only the new test has changed.

| check | result |
|---|---|
| `cargo fmt --check`, workspace Clippy, featureless Clippy for `borzoi-cst`, strict rustdoc | pass |
| `borzoi-cst`: unit tests | 1,392 pass |
| `borzoi-cst`: all other tests | 4,442 pass |
| the `recovery` sweep, whose manifests move | 7 pass |

It merges cleanly with `a86d0df5e`, the newest `main`. I haven't tested the two together.

**Each part undone by itself:**

| undone | what fails |
|---|---|
| a `let` isn't a body | nine tests: five in `parser_diff_let_bindings`, the four-line grid, and three recovery grids |
| not if its block is lost | `a_cut_let_after_another_is_read_as_fcs_does_or_not_at_all` |
| the same for each `and` | the same test |
| the filter's other markers, as in `f<'a>`, don't end the search for the `=` | the same test |
| an `=` that is a name or in an attribute isn't the one | the same test |
| only in `begin … end` | six tests, `what_follows_a_let_with_no_separator` among them |
| no `in` ends it | `no_in_ends_a_let_after_an_unseparated_one` |
| the same in the lookahead for attributes | `attributes_stay_on_a_let_before_an_unseparated_one` and the four-line grid |
| after a real `in`, it's still a body there | `recover_nested_module_scope_after_a_broken_declaration_matches_fcs` |

I ran those with the tests of `let`s, recovery, declaration sequences and modules.

**`a_cut_let_after_another_is_read_as_fcs_does_or_not_at_all`** is new. It cuts seven forms of `let` as above, and asserts that whatever we accept has F#'s tree.

**1,064 manifest lines go, and none comes,** the same number as with the reviewer's prototype.

## Left to CI

- The tests of `borzoi-sema`, the server, the generator and the printer.
- The other corpus sweeps, the project gate, and macOS.

## An issue

> TITLE: cst: valid code: a `do` or `fun` right after the end of a `let` is read as a declaration of its own
>
> F# takes the second line here for the body of the `let`, and we read it as a declaration of its own:
>
> ```fsharp
>   let x = 1
> do ()
> ```
>
> The second line is left of the first `let`'s block, so it ends that `let`, and the layout filter puts no separator between the two. F#'s grammar has no place for an expression there but as the body. We do that for most expressions, but not for `do`, `do!`, `fun` and `function`, which the layout filter passes on under other names.
>
> **Looking at the token after the `let` isn't enough.** `claude/parked-raw-let-is-no-body-2275` did that, and rejected this valid file, where only a definition can follow:
>
> ```fsharp
> let w = 1 in
>     [<A>]
>     let x = 1
>   let y = 2
> ```
>
> F# decides by whether a separator has come since the last declaration. Our declaration loop doesn't keep that: a layout end clears `needs_sep` just as a separator does. So the fix is for the loop to remember it, and to ask that instead of looking at the tokens next to it. The reviewer of that branch tried a small version on 379,377 files, and no valid one got worse. The same would let us read the definitions that we still reject for want of a separator (#2124), such as a third `let` on the next line.
>
> `what_follows_a_let_with_no_separator` has these four keywords pinned as wrong.

The loop issue from the `do` report is #2557 already, so that one needs no second issue.

## PR text

TITLE: Read a `let` right after the end of another as a new definition (#2275)

F# accepts this file, and we rejected it:

```fsharp
  let x = 1
let y = 2
```

The second line is left of the first `let`'s block. So it ends that `let`, and the layout filter puts no separator between the two. We took the second `let` for the first one's body, and then wanted a body for that one too.

F#'s grammar lets a definition follow another with no separator. **So a `let` or `use` in that place is now the next definition, and never the body of the `let` before it.** No `in` can end it, and we report one where F# does. What we do with anything else there doesn't change.

There's one exception, in `begin … end`. F#'s layout filter keeps such a `let` open at a token that is no further right, and ours closes it there (#2594). The `=` then has no block, and we can't tell two lines of the body from one call:

```fsharp
module M = begin
    let x = 1
  let y
  = f
    g
end
```

We still reject a second `let` like that, as accepting it with the wrong tree is worse.

A broken `let` right before another `let` also stays a declaration now, and so does what follows it. Most of the difference is in such half-typed code.

### What we still get wrong

This fixes one definition after an indented `let`, and no more. These files are valid too, and we still reject them, because we want a separator between declarations where F# doesn't (#2124):

- a third definition on the next line
- a `let` in the same place after `  open X` or `  let x = 1 in`
- any definition in that place in a module that `=` opens
- a `type` or a `module` in that place

And a `do`, `do!`, `fun` or `function` there is still a declaration of its own for us, where F# takes it for the `let`'s body.

### A file can lose its only error

If we miss a mistake, and rejected the file only for its second `let`, we now accept it. ` open System; let x = 1⏎ let y = 2⏎let z = 3` is one: F# wants the second `let` further right (#2594), and we accept it without the `let z` too. In an independent review, 52 broken files of 573,465 were newly accepted, each because of such an older mistake. `a_last_let_hides_no_mistake` checks that in 8,208 files.

**This is a restart** of `claude/parked-raw-let-is-no-body-2275`, which took six rounds of review. It also read `do`, `fun` and the like as the body, and that made us reject a valid file.

## Verification

- `every_four_lines_of_lets_and_attributes` compares 6,561 files with F#: each sequence of four lines from three kinds at three columns. No file is wrong in a way that it wasn't on `main`, apart from one with the older mistake above.
- `a_cut_let_after_another_is_read_as_fcs_does_or_not_at_all` cuts the second `let` at each one and two of its tokens, with the rest at each column around it. Whatever we accept has F#'s tree.
- `what_follows_a_let_with_no_separator` compares 1,295 files with F#: each kind of expression and definition, in each place. The readings that are still wrong are written down by place.
- In about 13.4 million files, no valid one is newly rejected, and none that we read right before is read wrong. About 205,000 valid ones are newly read right.
- 1,064 lines leave the manifests, and none comes: declarations in broken files that we now keep.
- None of 6,761 real files changes.
