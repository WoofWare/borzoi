# 2124g: a token the filter hides still ends the fetch it is in

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its last review.** Branch `claude/swallowed-closer-2124g`, one commit, `3b106b5cb`, on the test branch's reviewed head
`1f35a1a77` (#2268), which lands first. No file is accepted, rejected or given another tree than on
`main`.

**Since its first review:** the row in `boundaries.tsv` for `lexfilter_diff/swallowed_tokens.rs`. Nothing else in its diff has
changed, but for the spelling of the modules in the two `random_edits_recovery` lines that go. They are the same two, 2428 and 8968.

**No line of `operator_field_grid` goes.** I merged #2260 (`eed03b61f`) into this branch in a scratch worktree and
regenerated that grid and the four others about fields, glued lists and stray closers: nothing moves. So this branch needs nothing from #2260, and the two can
land in either order.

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
what follows a stray closer for the body of the `let` before it (`let w =⏎)let y = 2`). The `let` ended before that
closer, so it no longer does. Without that condition the edits had 53 worse and 45 better in two million.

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
declarations, members and expressions, a good third of them valid. It ran on `main` at `62ba4c1f5`, before #2247.

| input | sources | differ | worse | better |
|---|---|---|---|---|
| edited files | 14,000,000 | 24,584 | 187 | 1,537 |
| composed programs | 4,200,000 | 221 | 4 | 72 |

**The 191 worse ones are all files that F# rejects.** Nearly all have a closer that closes nothing, or an unfinished
`type`, and then a second break. By class, for the issues that the new rule asks for:

| class | how many | smallest example | on `main` |
|---|---|---|---|
| a `namespace` after the broken line | 75 | `[⏎)⏎namespace` loses the `[` | `x⏎)⏎namespace P` throws away the `x` |
| a declaration after a stray closer in a block, or what is inside one | 114 | `type T() =⏎    x.⏎    }⏎    let x = 1` loses the last `let` | `type T() =⏎    x⏎    let x = 1` loses it: an expression ends the type's body |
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

None of the three new sets has anything worse than `main`, with a loss in valid code counted too.

## Tests

`lexfilter_diff::swallowed_tokens` (the streams), and `recover_a_let_that_a_stray_closer_ended_is_a_declaration` (the parser). They pass with the change and fail without it.

## Checks

The parser code is the same in all of these. What came between is the test branch's last rounds, and changes of `main` that
don't touch the parser.

On the final commit:

- `cargo fmt --check`, and clippy over `borzoi-cst` with all targets and features
- the three new sets, and `borzoi-oracle-harness` (290 tests), which checks the new row

On `main` at `edcfcac12`:

- clippy over the workspace, and for `borzoi-cst`'s library alone; the docs of `borzoi-cst`
- `borzoi-cst`: 1,369 unit tests, and 4,241 integration tests. `record_field_grid` failed at first, with the 680 lines
  above, and passes with the manifest regenerated, as do the other grids and the streams (306 tests, run again)
- the sweeps `parser-corpus`, `parser-corpus-diff`, `decl-sequence-streams` and `layout-perturbation`

On `main` at `73edd2cdc`, on 26 December:

- on this branch: the other eight `cst` sweeps, `borzoi-oracle-harness` (285 tests) and `borzoi-print` (60)
- on the five filter branches together, and not on each: `borzoi-sema` (2,295 tests), its eight sweeps, and `borzoi`
  (1,980). One line moved, in `infer_corpus_dump`. It is 2124d's, and that branch has it.

## What I didn't check

- The whole-project gate (`project-corpus-gate.sh`), `borzoi-corpus-diff`, and anything on macOS.
