# 2124d: the end of the file is offside of everything, on any line

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for review.** Branch `claude/end-of-file-position-2124d`, one commit, `a04400b02`, on the test branch `claude/composed-sources-2124` (`14e547173`), which
lands first. Both are on `main` at `6b956d272`. It doesn't need 2124g. No file is accepted, rejected or given
another tree than on `main`, but for the shape below, which we now reject as F# does.

## What it does

F#'s filter reads the end of the file as a token at column -1 of its line, so it closes every block. We put it one column
left of the end of the text, which is the same only where the file ends in a line break.

**What it's for.** It stops us accepting files that F# rejects, when the last line has no line break:

```fsharp
type C =
  | A
  with
```

F# says that the `with` has nothing after it. An editor's buffer often ends like this.

## The random search

Two hours, with both kinds of input, against `main`. Edits start from 60,000 real sources that F# accepts; the
composed programs are nested declarations, members and expressions, a good third of them valid.

| input | sources | differ | worse | better |
|---|---|---|---|---|
| edited files | 11,000,000 | 2,653 | 0 | 2,629 |
| composed programs | 3,000,000 | 332 | 0 | 332 |


## Over the fixed sets

Every source our `cst` tests send to F# (205,753), the corpus (6,761 files), 27,000 pairs of class members and a grid of
broken files: one corpus file is no longer wrongly accepted, and nothing else changes. In the filter's stream, 1,403 sources that differed from F#'s now agree, and none that agreed differs.

## Moved manifest lines

Four lines go and five come, for three corpus files. All three are improvements.

- **`du_with01.fs`** ends in the shape above, with no line break. `main` wrongly accepts it. Its lines in `parser_corpus`,
  `parser_corpus_diff`, `print_roundtrip_corpus` and `version_dependence_census` now say that it is rejected.
- **`loadfail1.fsx`** leaves `version_dependence_census`: it no longer parses differently at old language versions. On
  `main` our tokens for it differ from F#'s at version 6.0, and now they are the same at every version.
- **`Typed LetBang 17.fs`** changes its hash in `sema`'s `infer_corpus_dump`. It is a broken file, and its error now starts
  where the last line does. Its tokens differed from F#'s at version 4.6, and now they are the same at every version.

## Tests

`lexfilter_diff::end_of_file`. They pass with the change and fail without it.

## Checks

On the new `main`, on this branch:

- `cargo fmt --check`; clippy over the workspace, and for `borzoi-cst`'s library alone; the docs of `borzoi-cst`
- `borzoi-cst`: 1,367 unit tests and all 4,206 integration tests
- the sweeps `recovery`, `parser-corpus`, `parser-corpus-diff`, `decl-sequence-streams` and `layout-perturbation`

Before the rebase, on `main` at `73edd2cdc`:

- on this branch: `version-dependence`, `print-roundtrip` and `infer-corpus-dump`
- on the five filter branches together, and not on each: the other `cst` sweeps, `borzoi-oracle-harness` (285 tests),
  `borzoi-print` (60), `borzoi-sema` (2,295), its other seven sweeps, and `borzoi` (1,980). Nothing moved but the lines
  above.

## What I didn't check

- The whole-project gate (`project-corpus-gate.sh`), `borzoi-corpus-diff`, and anything on macOS.
