# Composed and random sources, held to what `main` reads (tests only, goes first)

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its second review.** Branch `claude/composed-sources-2124`, one commit, `6f24f5036`, on `main` at `f5a34d63d`.
It changes tests alone, and no parser code. The filter branches sit on it, so please land it before them.

## The first review's three finds, all fixed

| find | fix | what the fix showed |
|---|---|---|
| A case without an attribute was indented twice, so its name was wrong | The prefix is written only when there is one. Each program's layout is now also read back from its text and held to the case's name, so a wrong indent fails at once (I put the mistake back to see it fail) | `main` rejects 4,217 valid programs of the table, not 3,747 |
| A file that both accept, with a tree that can't be compared, passed in silence | It is a finding of its own, `both accept, and a tree cannot be compared` | – |
| An exception's members weren't counted | I went through every declaration that can hold others. Counted now: members of types **and exceptions**, members of **object expressions**, and what follows an **`and`**, for types and for bindings | The search I run outside the repo had the same gap, and I corrected it too |

Unit tests cover the last two: `an_accepted_tree_that_cannot_be_compared_is_a_finding` and
`what_is_inside_a_declaration_is_counted`.

**The filter branches pass the corrected sets:** 2124g, 2124e, 2124d, 2124f and 2124h, each by itself, have nothing worse.

## What it adds

Three sets of sources in the existing `recovery` sweep step. Each source goes to F#'s compiler, and may not differ from
it where the parser on `main` agrees.

| set | sources | what is compared |
|---|---|---|
| `composed_pairs`: every declaration after every other | 25,245 programs: 17 first ones, 11 second ones, three ways to give attributes, nine ways to follow, five containers | verdicts, and trees of accepted files |
| `composed_programs`: random nested programs | 6,000, a good third valid | the same, and the declarations kept, with their modules and what is inside them |
| `random_edits_recovery`: random damage | 12,000 | the same |

The three take about two minutes together. In their first form they found what the two reviews of 2124a had found: 89 and
28 programs of the table worse than `main`, for its two reviewed versions.

## What it says about `main`

Of the 25,245 programs, `main` rejects 4,217 that F# accepts, has another tree for 429, and accepts 807 that F# rejects.

- **In 2,652 of the 4,217 the first declaration has two members on one line** (`member _.M = 1; member _.N = 2`). `main`
  then rejects what follows. This is #2137 in valid code, and much commoner than its issue says.
- **924 follow a `module C = begin … end` or an `extern`.** The change to module declarations is for those.

## Checks

| check | result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` | pass |
| `cargo doc`, `-D warnings`, `borzoi-cst` and `borzoi-oracle-harness` | pass |
| `cargo test -p borzoi-oracle-harness` (it wants a row for each new generator) | 290 pass |
| `cargo test -p borzoi-cst --test all`, the case groups' check and the groups that use `common/recovery.rs` | 72 pass |
| `bash tools/ci/corpus-sweeps.sh recovery` | 6 pass, the three new ones among them |

I didn't run the other tests: no code of theirs has changed. I didn't run `tools/cst-grid-base.sh` itself, which would
regenerate every base file. I made these three the way it does, over `f5a34d63d`'s parser, and its new lines are checked
with `bash -n` alone. The rebase onto that `main` moved nothing in them. Nothing was run on macOS.

## The order after this

One at a time: 2124g, 2124e, 2124d, 2124f, 2124h. I'll put each up, with its report, as its checks finish.
