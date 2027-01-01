# #2120: take fixed cells out of the recovery grids' base files

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**To land last,** after the parser changes that are on their way. Branch `claude/base-keys-gone-2120`, one commit, `679abfd18`, on `main` at `ba7d25dde`. It changes tests and one document, and no parser code.

**Since the first review:** in a base file with Windows line ends, a fixed line stayed in the file, and nothing said so. An update now splits lines as `Manifest::parse` does. `a_base_only_loses_keys` has a case for it, which fails without the fix. I ran that test, `cargo fmt --check` and workspace Clippy again, and nothing else: the rest of the checks below are from `61ec99d1b`. None of our base files has such a line end.

**Still to do:** run `tools/cst-grid-base.sh` once more when the others are in.

On the 27th I asked you to wait, as it sat on 2124g. It no longer does, so you can review it and merge it by itself.

## What it does

Each recovery grid has a base file with the places where `main`'s parser differs from F#. A branch may not differ anywhere else. Until now nothing checked that a line in that file is still a difference, so a place that had been fixed could break again and pass.

- **A line that's no longer a difference now fails the grid,** and the message says how to take it out.
- **`BORZOI_UPDATE_MANIFESTS=1`** takes it out, along with regenerating the grid's manifest. It never puts one in.
- **Only `tools/cst-grid-base.sh` puts lines in,** with `main`'s parser, as before.

All 14 grids with a base file share this check.

## What it finds today

I regenerated the base files with today's `main`:

| grid | before | after |
|---|---|---|
| `operator_field_grid` | 35,490 | 4,020 |
| `record_field_grid` | 19,157 | 18,161 |
| `rhs_error_grid` | 17,311 | 16,656 |
| `unfinished_followers` | 1,410 | 664 |
| `brace_field_equals_grid` | 605 | 251 |
| `decl_sequence_grid` | 2,502 | 2,356 |
| `glued_brack_pat_recovery` | 177 | 81 |
| `module_recover_grid` | 3,135 | 3,075 |
| `debris_grid` | 1,136 | 1,126 |

The other five don't move.

- **36,564 lines go.** `main` gets all of those places right, and could have broken any of them unnoticed. On the 27th there were 5,094. The rest are in `operator_field_grid`, whose base file was made without #2260, the change that it came with.
- **2,031 lines come.** They're faults that `main` has already: 1,992 in `record_field_grid` that #2247 accepted, and 39 in `unfinished_followers`, which that grid allows by a rule of its own.

## It works on a real change

I ran the grids with `main`'s parser, and then with #2275's:

| | result |
|---|---|
| `main`'s parser | all pass |
| #2275's parser | eight tests fail |
| after an update run | 1,106 lines leave eight base files, and none comes |
| again, with the list of accepted losses from #2275 | all pass |

`a_base_only_loses_keys` tests the check by itself, with and without an update: which lines leave, that no new difference comes in, and what fails.

## What this means for the other branches

**If this lands first, #2275 and 2124g fail until their base files shrink.** Run their grids and the `recovery` sweep once with `BORZOI_UPDATE_MANIFESTS=1` after the rebase, and commit the result. That's true of any branch that improves recovery. If those two land first, this branch needs `tools/cst-grid-base.sh` once more, which took 11 minutes here.

## Checks

| check | result |
|---|---|
| `cargo fmt --check`, workspace Clippy, featureless Clippy for `borzoi-cst`, strict rustdoc | pass |
| `borzoi-cst`: unit tests | 1,377 pass |
| every grid with a base file, and the new unit test | 73 pass |
| the `recovery` sweep's three tests with a base file | 3 pass |

## The subagent

It had the code and the issue. It confirmed that an update takes out exactly the right lines, and that the regenerated files are right. I changed these after its review:

- Nothing tested the check itself, only its helper. The decision is now a function of its own, and the test covers it.
- A failure now lists every problem at once. If a branch takes a fix back after an update run, the message says to restore the base file from `main`.
- Some comments weren't true any more, for example that `operator_field_grid`'s base has files that F# accepts.

**I left one gap, which `main` has too:** `unfinished_followers` accepts any loss that the finished form of the same code has. So 29 of its 1,584 cells could still break without failing this check, and only the exact manifest would move. The commit message says so.

## Left to CI

- The rest of `borzoi-cst`'s tests, which this change doesn't touch, and all other suites and sweeps.
- macOS.
