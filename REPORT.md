# Valid code, on top of the exact filter (2124)

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Status: work in progress, updated 26 December 08:40 UTC.** Steps 1 to 3 are written and measured.
The crate's own tests haven't been run on the result yet, and their expectations aren't updated.

## Where it stands

Each row is the whole stack up to that branch. *Suite* is every source our `borzoi-cst` tests send to FCS
(205,753 of them, captured once), which includes the three grids. *Members* is 27,000 pairs of class
members, made for this work. *Corpus* is 6,761 of its files.

| | valid, rejected | valid, another tree | rejected by FCS, accepted by us |
|---|---|---|---|
| three grids, `main` | 2,424 | 5 | 189 |
| three grids, now | **20** | **0** | **0** |
| suite, `main` | 2,582 | 18 | 369 |
| suite, now | **24** | **1** | **29** |
| members, `main` | 20 | 270 | 1,340 |
| members, now | **0** | **0** | **0** |
| corpus, `main` | 17 | 0 | 20 |
| corpus, now | **10** | **0** | **15** |

No source is wrongly accepted now that `main` rejects, in any of these sets.
The 20 grid sources are all one thing, `extern` in a class body (below).

## Branches

On the rebased filter stack (`…-r2`, seven branches, no conflicts, patches unchanged):

| branch | what |
|---|---|
| `claude/valid-code-panics` | every filtered token is consumed once; the panics |
| `claude/valid-code-member-rhs` | a second member on a line has no block of its own |
| `claude/valid-code-class-body` | what ends a member, and what an implementation holds |
| `claude/valid-code-module-decls` | the declaration loop (`ModulePlace`) |

The class body went below the loop on purpose: the loop alone would have wrongly accepted 24 sources
that `main` rejects only by accident.

## A question for you

`extern` in a class body is valid to FCS's parser. Representing it means a new variant on `MemberDefn`,
an enum of the published, frozen facades. I've left it rejected and haven't touched the facades.
