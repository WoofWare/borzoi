# #2275: a `let` is no body of the one before it

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its second review.** Branch `claude/raw-let-is-no-body-2275`, one commit, `af4c8f70e`, on `main` at `350c866e0`.

## Since its first review

**1. The `in` (P2).** Right after another `let`, with no separator, the grammar has room for a definition and none for an expression. So no `in` can end that second
`let`, and we now report the error at the `in`, as F# does. The rule covers more than the reviewer's example, as `main` breaks it too: it accepts
`  let x = 1⏎let y = 2 in y`, and ` use y = 1 in`. In the table of 7,722 sources below, 16 more wrong accepts of `main` go. A new test,
`no_in_ends_a_let_after_an_unseparated_one`, holds 600 sources to F#'s verdict and to an error at the `in`.

One form of it stays, on `main` as well: with an attribute, `let x = 1⏎ [<A>] let x = 1 in y` in a `begin` block is still accepted.

**2. The test (P2).** `what_follows_a_let_with_no_separator` compares the verdict and the trees itself. Each of its three known exceptions is pinned to
its exact outcome, and a panic or a failing oracle fails the test.

**3. The 74 new wrong accepts, traced.**

- **`main` rejected none of them for F#'s reason.** Its one error in each was the false "expected expression after `let` binding", never at the place
  of F#'s first error.
- Two were the `in`, and are fixed.
- **For each of the other 72, `main` accepts a smaller file already, and F# gives it the same first error.** For 70 a script found it, by dropping up to three lines.
  I reduced the last two one by one.

The new search found 78 more, in new files, and the same holds for all of them: 76 by the script and two by hand. The families are in the section on the search.

## What it fixes, in valid code first

F# accepts this file, and `main` rejects it:

```fsharp
 let x = 1
let y = 2
```

A line left of its block's column ends the `let` before it, with no separator after it. We took what came next for the first `let`'s body.

**I asked F# what each kind of token does there,** as the precedences alone mislead: a name, a literal and `(` rank below `decl_let` too.

| after a `let`, with no separator | F# | `main` |
|---|---|---|
| `let` | the next definition | the body, so the file is rejected |
| `do`, `do!`, `fun`, `function` | the body | a declaration of its own: another tree, with no error |
| any other expression | the body | the body |

An expression can only be the body, since the grammar wants a separator between a definition and an expression. A definition may
follow with none, so there the precedences decide, and they end the first at a `let`.

**The change is one function,** `unseparated_let_body_starts_at`. The four keywords count after a clean binding alone. With an error in the binding, F# has
mostly given it up by then, and 48 broken sources of the table below got worse without that limit.

**An attributed `let` had the same fault in a second place.** The parser looks ahead to tell whether a `let` has a body, as F# then floats its attributes off.
That asked the old question. My first version changed only the first place, and `composed_pairs` caught it: nine valid programs went from rejected to
accepted with a wrong tree. Both places ask the same function now.

## What I left out of what you asked for

**The hidden `type` and `module`.** F# keeps the `let` there, as you say, and I tried it twice. It fixes about 6% more valid sources. But it
newly accepts files that F# rejects, `module M = begin⏎  let x = 1⏎ type T = int⏎end` among them, and in some valid files that we still
reject it loses a later `let`. Both come from the declaration loop, which has no place for a definition with no separator before it. The change to module
declarations gives it one, and has this rule already.

## A table of what may follow

7,722 sources: 54 kinds of follower, after 11 kinds of `let`, in 13 places.

| | sources |
|---|---|
| valid code fixed (90 were rejected, 80 had another tree) | 170 |
| wrong accepts gone | 20 |
| better in any way, those included | 627 |
| worse, of any kind | **0** |

## The random search

One hour with the corrected code, on new seeds:

| input | sources | differ | worse | better |
|---|---|---|---|---|
| edited files | 27,000,000 | 109,873 | 1,446 | 88,815 |
| composed programs | 7,800,000 | 5,319 | 505 | 2,998 |

**No valid source that `main` reads right is read wrong.** The worst that happens to valid code: 56 go from another tree to rejected, which the rule
allows. The smallest that I have is `let x = 1 in⏎ [<Literal>]⏎ let L = 1⏎ let L = 1`.

**Wrong accepts shrink in edited files, and grow a little in composed ones.** Over fresh samples:

| input | sources | gone | new |
|---|---|---|---|
| edited files | 3,000,000 | 35 | 4 |
| composed programs | 1,800,000 | 1 | 3 |

**The hour's 78 new ones, by family.** In each, `main` accepts the bad part by itself, and rejected the file only because it took the last `let` for a body:

| `main` accepts already, F# doesn't | finds | F#'s first error | issue |
|---|---|---|---|
| `module A =⏎    ;;⏎    let x = 1` | 25 | 10 at the `;;` | none that I found |
| `  [<A>] let k = 1⏎  let x = 1` | 17 | 58 | #2118 |
| `module M⏎   let x = 1⏎let z = 3`, and the same with `module A = begin …` last: something left of the body of a file's own module | 12 | 10 at the `let` or `module` | none that I found |
| `type T =⏎   member _.P with get () = v new() = "s"`: members with nothing between them, in types and object expressions | about 10 | 10 at the second member | none that I found |
| ` let v = g y!f` | 4 | 1141 | none that I found |
| `     while c do i⏎               ;` | 3 | 10 at the `;` | none that I found |
| `let f x = async {⏎    let! 1 = x⏎     return 1 }` | 1 | 10 at the `return` | none that I found |
| ` do ()⏎  ; let y = 1` (from the first hour) | 0 | 10 at the `;` | none that I found |
| others, one or two of each | about 6 | | |

**The finds that lose a declaration.** This hour has 1,709. I classified the 1,725 of the hour before the correction, which differs in the `in` alone (distinct sources; F# rejects most, and we reject all of them before and after):

| class | finds | smallest example | issue |
|---|---|---|---|
| An attributed `let` whose binding is broken. F# drops the attributes and starts the `let` at its keyword. **We have the `let` too,** starting at its attributes. `main` matched F#'s position by accident, as it had floated the attributes off for the wrong reason | 305 | ` [<A>] let k == 1⏎    inherit C();⏎    new() = T(1)⏎let z = 0` | none |
| An attributed `let`, and then a `type`, `exception` or `module` with no separator. We keep the `let` that `main` lost, or lose what `main` kept | about 200 | `module A = begin⏎[<A>] let k = 1⏎type T with val v: int inherit C()⏎let z = 0⏎end` | #1493 |
| Neither: what the first form of this change lost as well. Those that I traced are a `let` that our declaration loop refuses with no separator before it | about 1,220 | ` let private p = 1⏎  let x = 1⏎do ()` | #1493 |

## Moved manifest lines

1,103 lines go and 22 come. On `main`'s parser, each of these files fails.

| file | gone | why |
|---|---|---|
| `composed_pairs` | 26 | **valid code**: `;;` on a line and then a `let` at its end, and a line left of a `begin` block |
| `rhs_error_grid` | 402 | a broken `let` keeps its place before another `let` |
| `record_field_grid` | 336 | the same, after an unfinished record |
| `module_recover_grid` | 263 | the same, after `;;` and stray closers |
| `random_edits_recovery`, `composed_programs`, `debris_grid` | 45, 2, 12 | the same |
| `nested_module_scope` | 15, and 21 come | the same; the 21 are below |

- **Accepted, 21 keys of `nested_module_scope`:** after a `;;`, a `let` right of the block's column and then a `type`. The type's name is
  taken for the `let`'s body, on `main` too. `main` took the three `let`s after it as well, and we lose them, for want of a separator (#2124).
- **`directive_run_grid`, one line:** `#if !U`, a lone carriage return, and a `let` on the next line. F# rejects it, and we now accept it. `main` rejected it by
  luck, as it took the next `let` for a body. I found no issue for it.

## Tests

- `no_in_ends_a_let_after_an_unseparated_one`: see above.
- `what_follows_a_let_with_no_separator`: 832 valid sources held to F#'s tree; `main` gets 160 of them wrong. Three followers are listed as known: a `let!`, which we don't take
  outside a block; a `use`, which F#'s non-light grammar records as a `let`; and an attributed `let` before a real `end` (#2124).
- `a_definition_is_no_body_of_a_broken_let`: #2275's own form, `let x = [⏎    |}⏎    let y = 2`, and its neighbours.
- `attributes_stay_on_a_let_before_an_unseparated_one`: the second place.

**With `main`'s parser under the branch's tests,** all four fail (160 of 832 sources, and 540 of 600 in the new one). So did the six pinned grids that I ran before the correction.

## Checks

All on the pushed commit's code:

- `cargo fmt --check`; clippy over the workspace, and for `borzoi-cst`'s library alone; the docs of `borzoi-cst`
- `borzoi-cst`: 1,371 unit tests and all 4,267 integration tests
- the sweeps `recovery`, `parser-corpus`, `parser-corpus-diff`, `print-roundtrip`, `version-dependence`, `decl-sequence-streams` and `layout-perturbation`

The correction moves no manifest line.

## What I didn't check

- The other `cst` sweeps on the corrected code. All of them passed before the correction.
- `main` at `b9a466131`, whose lexer change (#2286) came in since.
- The whole-project gate (`project-corpus-gate.sh`), `borzoi-corpus-diff`, `borzoi-sema`, `borzoi`, and anything on macOS.
