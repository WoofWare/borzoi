# 2124g: a token the filter hides still ends the fetch it is in

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its fifth review.** Branch `claude/swallowed-closer-2124g`, one commit, `dded69968`, on `main` at `863d1f4dc`. No file is accepted, rejected or given another tree than on `main`.

## Since its fourth review: the grid's columns

The parser is as it was. `recover_mismatched_closer_grid` is put right, and has 29,032 sources.

- **The body of a `let` has its column from the `let` as it came out.** It is a dimension now: beside the `let`, further right, or further left.
- **I looked at every layout with your question,** whether each is what a person would write but for the one bracket. For that I gave F# each cell's
  twin, with the right closer: 224 sources, for every place, layout and follower. F# accepts a `let` there in one case: **it starts a line, in the
  column of the line that the bracket is on.** No cell of the old grid was like that. Each of its cells with a `let` had two mistakes. So four
  layouts are new: that one, with the closer beside the bracket, below it in the host's column, or below and indented, and one with the closer in
  the host's column and the `let` beside it.
- `struct (` is gone from the openers. Its closer is that of `(`.

**The result against `main`:**

| the cell's mistakes | back | lost |
|---|---|---|
| **the closer alone** | **0** | **0** |
| the closer, and the `let` is on the closer's line or indented | 702 | 394 |
| the same, and the `let`'s body is left of it | 24 | 342 |

All of it is code that F# rejects. So in the layouts that people write, this branch changes nothing after a mismatched closer.

| class | cells | smallest example |
|---|---|---|
| #2273 | 342 | `let x = (] let y =⏎  a`. It has shrunk as you expected: **every cell has a body left of its `let`**. With the body beside `y` or right of it, F# has two `let`s, and so do we |
| #1493 | 364 | `module M =⏎    f (] let y = 2⏎let z = 3` loses `z` |
| #2275 | 30 | `let x = [⏎    )⏎    let y = 2⏎let z = 3`: `x` becomes an expression |

**For #2273's text:** the smallest example is

```fsharp
let x = (] let y =
  a
let z = 3
```

F# reports `a` as offside of `y`, and reads `x` and `y` as one expression.

## Since its second review

**1. Several stray closers: fixed.** The parser now asks whether the token that ends the `let` is itself a hidden closer
(`swallowed_closer_starts_at`). It asked about the first closer that was still waiting. The change to `expr_atom.rs` is
smaller for it: one line in the condition, and nothing else in that function differs from `main`.
`recover_a_let_that_a_stray_closer_ended_is_a_declaration` now has 1,280 sources: none, one or two closers on the `let`'s own line, then one,
two or three on one line or on several, then five things that may follow.

**2. Mismatched closers:** see above.

**The aimed search,** 13 minutes. Three edits in four put in a closer that closes nothing or the wrong thing, or an empty pair that
doesn't match:

| input | sources | differ | worse | better |
|---|---|---|---|---|
| edited files | 4,000,000 | 35,749 | 400 | 4,499 |
| composed programs, some of them edited | 900,000 | 1,800 | 25 | 211 |

I shrank a sample of the 425. Of 67 results:

- **45 are #1493,** which more files now reach: after a `let` on a closer's line, the next declaration has no separator before
  it, and our declaration loop refuses it. The smallest is `module A =⏎ }let x=⏎    let`. The change to module declarations is for
  this.
- **14 are #2273.**
- 8 are neither, and I didn't trace them. The smallest is `let a=end let=⏎*`.

33 of the 425 are #2263.

## What it does

The compiler's filter returns a `)`, a `}`, a `type` or a `module` and ends its fetch there; its outer wrapper then hides
the token or gives it other names. We dropped it inside the filter and carried on in the same fetch.

```fsharp
type
T() =
    do ()
```

We put no separator before the `T`, and F# does.

**It also changes the parser, in one condition.** With the stream right, the search found the declaration loop taking
what follows a stray closer for the body of the `let` before it (`let w =⏎)let y = 2`). The closer ended that `let`, so it no longer does. Without that condition the edits had 53 worse and 45 better in two million.

**What it's for.** Mostly groundwork, for deciding broken files with F#'s own parser tables, which read these tokens. It
also comes before 2124e, which without it breaks two valid attribute lists that `main` reads. By itself it keeps a few
more declarations of broken files than `main`:

```fsharp
async {
)
let y = 1
```

`main` takes `y` into the braces, and it is a declaration now, as in F#.

## The random search

75 minutes, with both kinds of input, against `main`. It compares verdicts, trees, the declarations kept, and also what is inside
them, by kind and place. Edits start from 60,000 real sources that F# accepts; the composed programs are nested
declarations, members and expressions, a good third of them valid. It ran on `main` at `62ba4c1f5`, before #2247 and
before the condition was put right.

| input | sources | differ | worse | better |
|---|---|---|---|---|
| edited files | 14,000,000 | 24,584 | 187 | 1,537 |
| composed programs | 4,200,000 | 221 | 4 | 72 |

**The 191 worse ones are all files that F# rejects.** Nearly all have a closer that closes nothing, or an unfinished
`type`, and then a second break. By class:

| class | how many | smallest example | on `main` |
|---|---|---|---|
| #2263: a `namespace` after the broken line | 75 | `[⏎)⏎namespace` loses the `[` | `x⏎)⏎namespace P` throws away the `x` |
| #2264: a declaration after a stray closer in a block, or what is inside one | 114 | `type T() =⏎    x.⏎    }⏎    let x = 1` loses the last `let` | `type T() =⏎    x⏎    let x = 1` loses it: an expression ends the type's body |
| the panic of #2231 | 2 | a line with only a backtick | the same panic |

In 55 of all 191, `main` loses the very same declaration once the lines above it are gone. In the second class I looked at the
smallest ones alone. One of those I haven't seen `main` do: `[<A>]⏎}⏎   module` loses the attribute.

## Over the fixed sets

Every source our `cst` tests send to F# (205,753), the corpus (6,761 files), 27,000 pairs of class members and a grid of
broken files: no verdict, tree or declaration is worse. In the filter's stream, 1,045 sources that differed from F#'s now agree, and none that agreed differs.

## Moved manifest lines

691 lines go and none come. Every one is an improvement, from the condition in the parser.

- **680 leave `record_field_grid`, which came with #2247.** In `let x = { A = { r with global.a = }`, the closer left over after the
  broken field made the `let` an expression. It is a declaration now, as in F#.
- **Nine leave `module_recover_grid`:** a `let` indented under a definition, after a stray `)`, is in that definition's
  module. It was taken into the definition's expression.

- **Two leave `random_edits_recovery`** (2428 and 8968), each a `let` that had become an expression.

- **`operator_field_grid`, from #2260:** nothing moves in it, with this commit merged into `main` at `265d09cfd` in a scratch
  worktree.

None of the three new sets has anything worse than `main`, with a loss in valid code counted too.

## Tests

`lexfilter_diff::swallowed_tokens` (the streams), and `recover_a_let_that_a_stray_closer_ended_is_a_declaration` (the parser). They pass with the change and fail without it.

## Checks

All on this commit's code:

- `cargo fmt --check`; clippy over the workspace, and for `borzoi-cst`'s library alone; the docs of `borzoi-cst`
- `borzoi-cst`: 1,369 unit tests and all 4,246 integration tests
- the sweeps `recovery` (with the three new sets), `parser-corpus`, `parser-corpus-diff`, `decl-sequence-streams` and `layout-perturbation`
- `borzoi-oracle-harness` (290 tests)

The third and fourth rounds changed the mismatched grid alone. For the last I ran it again, on `main` at `863d1f4dc`, with every grid with a base file and the stream tests (309 tests), `fmt` and clippy.

Without the parser's condition, `recover_a_let_that_a_stray_closer_ended_is_a_declaration` fails.

On `main` at `73edd2cdc`, on 26 December:

- on this branch: the other eight `cst` sweeps, `borzoi-oracle-harness` (285 tests) and `borzoi-print` (60)
- on the five filter branches together, and not on each: `borzoi-sema` (2,295 tests), its eight sweeps, and `borzoi`
  (1,980). One line moved, in `infer_corpus_dump`. It is 2124d's, and that branch has it.

## What I didn't check

- The whole-project gate (`project-corpus-gate.sh`), `borzoi-corpus-diff`, and anything on macOS.
