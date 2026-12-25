# Port of #1474 (`cffcb5792`, empty references list means none): blocked

**No commit.** `claude/empty-references-means-none-1474` is still at
`origin/main` (`a143e35`), as it was when pushed empty to show the port had
started. I added nothing to it.

## Why it is blocked

`cffcb5792` is the last stage in a chain of #1474 stages on
`origin/claude/night/train-lsp`. None of the earlier stages are on `main`.
Between the merge base and `cffcb5792~`, these commits touch the files it
changes, and `git log origin/main --grep` finds none of them, under any subject:

| commit | subject | size |
|---|---|---|
| `f026bc4` | lsp tests: hold an empty references answer to FCS | 1 file, +82/−6 |
| `007c7bb` | lsp: find-references lists the left of an equality argument wherever the resolver resolved it | 13 files, +148/−240 |
| `4f2aca3` | lsp tests: pin what find-references answers beside what hover says (adds `references_refusals.rs` and its manifest) | 4 files, +697 |
| `a8277bd` | lsp: the references handler returns why it has no list | 10 files, +405/−128 |
| `0042673` | lsp: find-references answers an error with hover's reason for a name it can't identify | 6 files, +258/−84 |
| `4d1d903` | lsp: find-references never answers null, and gives a list only for a symbol it identified | 9 files, +315/−206 |

On today's `main`, `crates/lsp/src/handlers/references.rs:58` is still
`pub fn handle(state, params) -> Option<Vec<Location>>`, with no refusal
reason type and no error path. `cffcb5792` adds two new reasons
(`OneFileSearched`, `UndecidedUse`, plus `UnsearchableName`) to an error enum
that `a8277bd`/`0042673`/`4d1d903` introduce. It also edits
`references_refusals.rs` and `tests/manifests/references_refusals.txt`, which
`4f2aca3` creates.

`git cherry-pick cffcb5792` onto `a143e35` conflicts in six files:

- `crates/lsp/src/handlers/references.rs`: 6 hunks. HEAD has the
  `Option<Vec<Location>>` handler where the commit expects the `Result<…, UsesUnknown>` one.
- `crates/lsp/tests/all/handlers_references.rs`: 1 hunk.
- `crates/lsp/tests/all/handlers_references_diff.rs`: 5 hunks.
- `crates/lsp/tests/all/references_served_target_exhaustive.rs`: 2 hunks.
- `crates/lsp/tests/all/references_refusals.rs`: deleted by us (DU). The file
  does not exist on `main`.
- `crates/lsp/tests/manifests/references_refusals.txt`: DU, for the same reason.

The conflicts cannot be resolved "by understanding what `main` now does". To
resolve them I would have to port the error-returning handler, the refusal
reasons and the refusals test group, which is the content of the six
prerequisites above. BRIEF.md says to keep the change to its one claim and not
to invent a new design. So I aborted the cherry-pick (`git cherry-pick --abort`)
and stopped.

## What I did not do

- None of the four review findings (parser-recovery `ERROR` leaf hiding a
  use, the per-file sweep cost, standalone `\r` line counting, scan telemetry
  on refusal) was reproduced or fixed. Each one is a finding against code
  (`every_spelling_answered`, the `UndecidedUse` line computation, the
  `scan` mapping in `handle_watched`) that only exists once the prerequisites
  are on `main`.
- No builds or tests were run, because there was nothing to build.

## Commands run

- `git fetch origin main claude/cloud-brief claude/night/train-lsp`: ok
- `git checkout -b claude/empty-references-means-none-1474 origin/main && git push -u origin …`: ok (empty branch)
- `git cherry-pick cffcb5792`: conflicts, listed above
- `git log origin/main | grep 1474` and a `--grep` for each prerequisite's subject: no matches
- `git cherry-pick --abort`: ok

## Suggested next step for the coordinator

Port the #1474 chain in order: `f026bc4`, `007c7bb`, `4f2aca3`, `a8277bd`,
`0042673`, `4d1d903`, then this one. You could do this as one ticket per
stage, or treat the chain as a unit if the user prefers. Then re-issue this
brief against a `main` that has `4d1d903`'s handler. The four findings in
`tickets/1474.md` should still apply to `cffcb5792`'s code unchanged.

## Note on attribution

BRIEF.md asks for `Co-Authored-By: Claude Opus 5.6`. This session runs as
Opus 5.5. If a commit had been made, I would have used the accurate name.
