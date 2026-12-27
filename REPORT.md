# Composed and random sources, held to what `main` reads (tests only, goes first)

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Ready for its third review.** Branch `claude/composed-sources-2124`, one commit, `78c04fd4f`, on `main` at `62ba4c1f5`.
It changes tests alone, and no parser code. The filter branches sit on it, so please land it before them.

## The second review's three finds, all fixed

| find | fix |
|---|---|
| Members were compared by how many there are | Each thing inside a declaration now has a kind, a start and what holds it, and is matched by kind and start: members, object members, types and bindings after `and` |
| One construct that a normaliser doesn't model hid them all | All four come from the raw trees on both sides (new file `common/inside.rs`), so nothing is skipped, and the line `is not compared` is gone. The first point and this one are one change |
| A declaration kept in another place failed the gate | It is in the exact manifest, and is no longer held to `main` |

**Your two cases are fixed tests.** In random edit 10598, F#'s `N` is reported lost although we keep `M`
(`another_member_does_not_make_up_for_a_lost_one`). In case 2246, taking the object expression's member out of our tree
is reported, beside the `[<A` that can't be normalised (`a_loss_shows_beside_what_no_normaliser_models`). A third test holds the
rule about places.

**The two sides are checked against each other.** Where both accept a program and the trees are equal, the lists of what
is inside must be equal too, or the sweep fails. Over 19,318 real sources with equal trees I found one shape where they
aren't: a type extension on a tuple (`type (A * B) with …`), whose start the two sides give differently. None of the three
sets has one, and one that came in would fail loudly.

**The gate, read against the whole of "What recovery must match":**

| what differs | what happens |
|---|---|
| Code F# accepts, and `main` reads right | a hard failure, and the accepted list is refused for it |
| Code F# accepts, and `main` already misreads | a new kind of misreading fails, and may be accepted by name |
| Code F# rejects: a loss, or a new wrong accept | fails unless it is in the accepted list, with its issue |
| Code F# rejects: a declaration kept elsewhere | recorded in the manifest only |

**One judgement to check, in the second row.** #2242's fix alone turns 106 of the table's programs from "accepted, with the
wrong tree" into "rejected". `main` reads none of them right. I let such a line be accepted by name, and don't let it
pass in silence.

## What it adds

Three sets of sources in the existing `recovery` sweep step. Each source goes to F#'s compiler, and may not differ from
it where the parser on `main` agrees.

| set | sources | what is compared |
|---|---|---|
| `composed_pairs`: every declaration after every other | 25,245 programs: 17 first ones, 11 second ones, three ways to give attributes, nine ways to follow, five containers | verdicts, and trees of accepted files |
| `composed_programs`: random nested programs | 6,000, a good third valid | the same, and the declarations kept and what is inside them, by kind and start |
| `random_edits_recovery`: random damage | 12,000 | the same |

The three take about two minutes together. In their first form they found what the two reviews of 2124a had found: 89 and
28 programs of the table worse than `main`, for its two reviewed versions.

## What it says about `main`

Of the 25,245 programs, `main` rejects 4,217 that F# accepts, has another tree for 429, and accepts 807 that F# rejects.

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
| `cargo test -p borzoi-cst --test all`, the case groups' check and the groups that use `common/recovery.rs` | 74 pass |
| `bash tools/ci/corpus-sweeps.sh recovery` | 6 pass, the three new ones among them |

I didn't run the other tests: no code of theirs has changed. I didn't run `tools/cst-grid-base.sh` itself, which would
regenerate every base file. I made these three the way it does, over `62ba4c1f5`'s parser, and its new lines are checked
with `bash -n` alone. Nothing was run on macOS.

## #2242, two members on one line

**It is one fault, and no filter branch fixes it.** The lex filter opens a block for the first member's right-hand side and
none for the second's. We take the end of the type's block for the end of the second member, so the type runs on and
takes what follows. If that can stand in a class (`let`, `do`), it is lost with no error, as in #2242's example. If it
can't (`type`, `module`, `open`), it is rejected, as in the table's 2,652.

The correction in the parked 2124a fixes both, and #2242's own example. I'm preparing it as a change of its own, to go
right after 2124h, as you asked.

## The order after this

One at a time: 2124g, 2124e, 2124d, 2124f, 2124h, then #2242. 2124g and 2124d are running over these corrected sets now,
and their searches will be repeated with the same comparison. Please hold them until their reports name this commit.
