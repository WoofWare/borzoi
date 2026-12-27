# 2124g: a token the filter hides still ends the fetch it is in

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for review.** Branch `claude/swallowed-closer-2124g`, one commit, `45c7fe0bc`, on the test branch `claude/composed-sources-2124` (`14e547173`). Both are on `main`
at `6b956d272`, and the test branch lands first. No file is accepted, rejected or given
another tree than on `main`.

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

Two hours, with both kinds of input, against `main`. Edits start from 60,000 real sources that F# accepts; the
composed programs are nested declarations, members and expressions, a good third of them valid.

| input | sources | differ | worse | better |
|---|---|---|---|---|
| edited files | 11,000,000 | 19,242 | 152 | 1,254 |
| composed programs | 3,000,000 | 146 | 2 | 28 |

**The 154 worse ones** are all files that F# rejects, and no verdict got worse but one. Nearly all have a closer that closes
nothing, or an unfinished `type`, and then a second break.

- **84 have a `namespace` after that.** `main` has this fault already: in `x⏎)⏎namespace P` it throws away the `x`, which
  F# keeps. More broken files now reach that code, `[|⏎type⏎namespace P` among them.
- **24 more are shown to be faults of `main`:** it loses the same declaration once the lines above it are gone, or once a
  half-typed member is made whole.
- **46 I didn't trace to one cause.** An example is `module A =⏎  )⏎    type V = |⏎    let a, b = 1, 2⏎    let y = 1`, which loses `y`.
- **The one verdict is a panic, and `main` has it too.** Both panic, in a build with debug assertions, on
  `type T with⏎ [<⏎(a backtick)⏎let`: "Virtual::Let must be backed by a raw Token::Let" (`expr_atom.rs`). With a stray `}` before it
  `main` happens to miss it. It needs an issue of its own.


## Over the fixed sets

Every source our `cst` tests send to F# (205,753), the corpus (6,761 files), 27,000 pairs of class members and a grid of
broken files: no verdict, tree or declaration is worse. In the filter's stream, 1,045 sources that differed from F#'s now agree, and none that agreed differs.

## Moved manifest lines

**Nine lines leave `module_recover_grid`, an improvement:** a `let` indented under a definition, after a stray `)`, is in
that definition's module, as in F#. It was taken into the definition's expression.

The three lines in `random_edits_recovery` say "is not compared", each for a `{` with a stray `)` straight after it, as
in the source above. **An improvement:** the declaration after it is kept in the right place. What the comparison can't
read is the empty braces that are left.

## Tests

`lexfilter_diff::swallowed_tokens` (the streams), and `recover_a_let_that_a_stray_closer_ended_is_a_declaration` (the parser). They pass with the change and fail without it.

## Checks

All on the new `main`, on this branch:

- `cargo fmt --check`; clippy over the workspace, and for `borzoi-cst`'s library alone; the docs of `borzoi-cst`
- `borzoi-cst`: 1,367 unit tests and all 4,207 integration tests
- the sweeps `recovery`, `parser-corpus`, `parser-corpus-diff`, `decl-sequence-streams` and `layout-perturbation`

Before the rebase, on `main` at `73edd2cdc`:

- on this branch: the other eight `cst` sweeps, `borzoi-oracle-harness` (285 tests) and `borzoi-print` (60)
- on the five filter branches together, and not on each: `borzoi-sema` (2,295 tests), its eight sweeps, and `borzoi`
  (1,980). One line moved, in `infer_corpus_dump`. It is 2124d's, and that branch has it.

## What I didn't check

- The whole-project gate (`project-corpus-gate.sh`), `borzoi-corpus-diff`, and anything on macOS.
