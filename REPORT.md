# Composed and random sources, held to what `main` reads (tests only, goes first)

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for review.** Branch `claude/composed-sources-2124`, one commit, `479e5e2e`, on `main` at `73edd2cd`. It
changes tests alone, and no parser code. The five filter branches sit on it, each by itself, so please land it before
them.

## What it adds

Three sets of sources in the existing `recovery` sweep step. Each source goes to F#'s compiler, and may not differ from
it where the parser on `main` agrees. The base files are `main`'s, through `tools/cst-grid-base.sh`.

| set | sources | what is compared | time |
|---|---|---|---|
| `composed_pairs`: every declaration after every other | 25,245 programs: 17 first ones, 11 second ones, three ways to give attributes, nine ways to follow, five containers | verdicts, and trees of accepted files | about 60 s |
| `composed_programs`: random nested programs | 6,000, a good third valid | the same, and the declarations and members kept, with their modules | 20 s |
| `random_edits_recovery`: random damage | 12,000 | the same | 40 s |

**It finds what the two reviews found.** Over the two versions of 2124a that were reviewed:

| version | `composed_pairs` | `composed_programs` | `random_edits_recovery` |
|---|---|---|---|
| `abea0c586` | 89 programs worse than `main` | 2 | 14 lines |
| `25e79cafd` (the attributed `let` before a real `end`) | 28 | 1 | 5 lines |

The second review's find 1 is the first line of the table's output there: `begin: class ;, below, [<A>] let`.

**Your points 3 and 4 are in the shared grader,** `common/recovery.rs`. A declaration is named with its offset, so two
alike are two lines. Where either tree has a node that the comparison doesn't model, that is a line of its own, and is
held to the base like the rest.

## What it says about `main`

`main` rejects 3,747 of the 25,245 programs that F# accepts, and has another tree for 343.

- **2,069 of them have two members on one line before** (`member _.M = 1; member _.N = 2`): after such a class, `main`
  rejects a `type`, a `module`, an `open`, an `exception` or an expression. This is #2137 in valid code, and much
  commoner than its issue says. 2124a fixes it.
- **944 follow a `module C = begin … end` or an `extern`.** That is `module-decls`' ground.

## Checks

| check | result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` | pass |
| `cargo doc`, `-D warnings`, `borzoi-cst` and `borzoi-oracle-harness` | pass |
| `cargo test -p borzoi-oracle-harness` (it wants a row for each new generator) | 285 pass |
| `bash tools/ci/corpus-sweeps.sh recovery` | 6 pass, the three new ones among them |
| `cargo test -p borzoi-cst --test all -- all_case_groups …` | 2 pass |

I didn't run the other tests: no code of theirs has changed. I didn't run `tools/cst-grid-base.sh` itself, which would
regenerate every base file. I made these three the way it does, over the same parser, and its new lines are checked
with `bash -n` alone.

## The searches outside the repo

The branches after this one are searched for longer, with the same two generators and a pool of 60,000 real sources:
both parsers read every case, and F# is asked where they differ. Each branch's report has its figures.

**First figures for the filter branches,** a million edited files and a million composed programs each: 2124d has
nothing worse and 249 better among the edits, 2124e, 2124f and 2124h have nothing worse, and 2124g had more worse than
better, which one condition in the parser turned round (15 worse, 103 better). Their two-hour searches and checks are
running.

**The order I suggest:** this branch, then 2124g with 2124e on it, 2124d, 2124f, 2124h. Each filter branch touches the
manifests of this one at most in a few lines.
