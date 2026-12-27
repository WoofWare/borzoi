# Composed and random sources, held to what `main` reads (tests only, goes first)

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its sixth review.** Branch `claude/composed-sources-2124`, one commit, `b6975594e`, on `main` at `edcfcac12`.
It changes tests and one document, and no parser code. The filter branches sit on it, so please land it before them.

## Since the fifth review: one digest for each set

The header of each of the three base files now has a line such as `# Sources: 12000, fnv1a64:…`. It is the 64-bit FNV-1a hash of
every name and source in turn, each after its length, so it is the same on every platform and version. It is checked before
anything is parsed or compared. A base made from other sources fails, and the message says to run
`tools/cst-grid-base.sh`.

- **The test** (`a_base_is_of_its_own_sources_alone`) changes a source, renames one, swaps two, drops one, and moves a
  letter from a name to its source. Each is refused, and so is a base with no digest.
- **For real:** with another seed in `random_edits.rs`, the sweep fails with that message alone.
- No key moves in the three base files. Nothing else in the branch has changed, but for one number in the commit message:
  **the table has 24,123 programs, not 25,245.** I had given you the full product. 1,122 of its cells can't exist, as nothing
  starts left of column 0. The counts out of it (4,217, 2,652, 1,850) are counts of real programs and stand. #2242 quotes
  the wrong total.

**Six other grids with a base have the same gap,** for you to file. They name a cell by labels and not by its whole text:
`bracket_leftovers_grid`, `debris_grid`, `glued_brack_pat_recovery`, `module_recover_grid`, `nested_module_scope` and
`rhs_error_grid`. The other four have the whole source in the key: `brace_field_equals_grid`, `decl_sequence_grid`,
`record_field_grid` and `unfinished_followers`. The six could use the same function, with the pairs that they already build.

## Since the fourth review

**A case that doesn't exist is refused.** With `BORZOI_COMPOSED_EXPLAIN`, a number goes to the random programs and anything
else to the table. The sweep that a case is for fails on one that it doesn't have. I tried `6000`, `5999`, a real and a
made-up name, and an empty one. `BORZOI_RANDOM_EDITS_EXPLAIN` already refused `12000`.

**Rebased on #2247, and no line moves,** in the manifests or the base files. Only the revision in the three headers changes. So the sweep passes over #2247, but says nothing about it: none of its sources has a record
field that is cut short at its `}`. #2247's own grid is what holds that. I had also run the three sets over #2247's branch
before it merged, with the same result.

## After the third review and the design review: less is graded

What is inside a declaration is no longer looked at in code that F# rejects. The file for it, its tests, and the special rule for
accepted lines are deleted.

| asked for | done |
|---|---|
| Broken code: what we have at each of F#'s declarations | `loses Let@99, we have nothing`, `loses Let@99, we have Expr in module[0]`, or `moves Let@99 from …, we have Let in …`. Only `loses` is held to `main`, with a key that leaves our side out |
| File headers, by name | `loses module M@0, we have nothing` in random edit 161. A header is matched by its keyword's place and its name. 75 random edits have such a line |
| Valid code: two keys | `misread`, and `misread without an error` as well for a wrong tree or one that can't be compared. A wrong tree may become a rejection, and not the reverse |
| Nothing accepted for valid code | An accepted key of a source that F# accepts fails the sweep |
| The check that the lines are whole | For every random case, what we have at each of F#'s declarations is put together again from the lines, and must equal what our tree has |
| The base script itself | Run three times, the last over `edcfcac12`: it works. It also refreshes nine other grids' base files, which `main` has outgrown. I left those out, as they have nothing to do with this |

**I tried the whole-lines check** by making the lines drop a distinction, twice: always saying "nothing", and ignoring which
module. The sweep fails at once, each time.

"The gates" in `docs/parser-recovery-oracle.md` has the sweeps, with the limits you gave.

## What it adds

Three sets of sources in the existing `recovery` sweep step. Each source goes to F#'s compiler, and may not differ from
it where the parser on `main` agrees.

| set | sources | what is compared |
|---|---|---|
| `composed_pairs`: every declaration after every other | 24,123 programs: 17 first ones, 11 second ones, three ways to give attributes, nine ways to follow, five containers | verdicts, and trees of accepted files |
| `composed_programs`: random nested programs | 6,000, a good third valid | the same, and what we have at each module-level declaration and file header that F# keeps |
| `random_edits_recovery`: random damage | 12,000 | the same |

The three take about two minutes together. In their first form they found what the two reviews of 2124a had found: 89 and
28 programs of the table worse than `main`, for its two reviewed versions.

## What it says about `main`

Of the 24,123 programs, `main` rejects 4,217 that F# accepts, has another tree for 429, and accepts 807 that F# rejects.

- **In 2,652 of the 4,217 the first declaration has two members on one line** (`member _.M = 1; member _.N = 2`). `main`
  then rejects what follows. This is #2242.
- **924 follow a `module C = begin … end` or an `extern`.** The change to module declarations is for those.

## Checks

| check | result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` | pass |
| `cargo doc`, `-D warnings`, `borzoi-cst` and `borzoi-oracle-harness` | pass |
| `cargo test -p borzoi-oracle-harness` (it wants a row for each new generator) | 290 pass |
| `cargo test -p borzoi-cst --test all`, the case groups' check, `common::` and every grid with a base file | 81 pass |
| `bash tools/ci/corpus-sweeps.sh recovery` | 6 pass, the three new ones among them |

I didn't run the other tests: no code of theirs has changed. Nothing was run on macOS.

## `main` panics on two broken files (#2231)

Both are debug assertions, and both have a line that is only a backtick. The first is random edit 11767, and the manifest pins
it. The second I reported on `claude/cloud-report/2124-order`.

```text
type T() =
    `
    member val V = 1
```

"bump_into stamped VAL_TOK onto the layout virtual BlockSep" (`decls_member.rs`). It is the same after `{ new I with`.

```text
type T with
 [<
`
let
```

"Virtual::Let must be backed by a raw Token::Let" (`expr_atom.rs`).

## #2242, two members on one line

**It is one fault, and no filter branch fixes it.** The lex filter opens a block for the first member's right-hand side and
none for the second's. We take the end of the type's block for the end of the second member, so the type runs on and
takes what follows. If that can stand in a class (`let`, `do`), it is lost with no error, as in #2242's example. If it
can't (`type`, `module`, `open`), it is rejected, as in the table's 2,652.

The correction in the parked 2124a fixes both, and #2242's own example. As a change of its own, on these sets:

- 1,850 more of the table's 24,123 programs are read right: 1,540 that `main` rejects and 310 that it gives the wrong tree. Another 106 go from
  the wrong tree to a rejection, and wait for the change to module declarations. None that `main` reads right changes.
- Of the random edits, 218 more valid ones are read right, and hundreds of declarations are no longer lost.
- Five keys are worse, all in broken code, and each named with its reason. **One needs an issue:** `main` accepts
  `{ new I with member _.P with get () = 1; member _.S() = 1 }`, which F# rejects.

It still has to have its full checks. It goes right after 2124h.

## The order after this

One at a time: 2124g, 2124e, 2124d, 2124f, 2124h, then #2242. All five filter
branches pass these sets with nothing worse than `main`. Their last checks wait for this base, so please hold each until its report names this commit.
