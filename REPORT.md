# Report: port of #1419 (unclosed-`begin` key), BLOCKED

**Outcome: not ported. No commit.** `claude/unclosed-begin-key-1419` was pushed empty at
`origin/main` (`15a59e8`) and is still there. It has no change on it.

## Why

Commit `5010d2de6` ("cst tests: key a declaration by its unclosed `begin` (#1419)")
replaces the body-start rule (`unclosed_begin_body_start`, `impl_decl_unclosed_begin`,
`Unit::unclosed_begin`) with a rule that reads FsYacc's reconstructed parser engine: it finds
"the one `Expr` of FCS's that starts inside an `Expr` the engine keeps whose first terminal is
a `begin`". The engine it reads, `borzoi_cst::parser::fsyacc::{engine, tables, terminals, units}`,
and the test group `crates/cst/tests/all/fsyacc_units.rs` are **not on today's `main`**.
They come from five earlier commits for issue #2 on `origin/claude/night/train-cst`, between
the merge base `6d7b573a1` and this commit:

| commit | subject | size |
|---|---|---|
| `185a57b` | cst: check in FCS's parser tables, held to the FCS we test against (#2) | 8 files, +5529 |
| `3441a36` | cst: the lex filter records each token it swallows (#2) | 8 files, +423 |
| `c0d7e9d` | cst: grade the exact terminal stream FCS's parser reads (#2) | 12 files, +1481 |
| `1be81a0` | cst: port FsYacc's engine, with the errors its actions report (#2) | 15 files, +1906 |
| `978b2d2` | cst: read module-level declarations off FsYacc's reductions (#2) | 9 files, +1350 |

(The other two commits in that range, `68d5a2c` (#951) and `4b99bd0` (#648), are unrelated
to this one.)

What I checked on `origin/main`:

- `git cat-file -e origin/main:crates/cst/tests/all/fsyacc_units.rs` fails: the file doesn't exist.
- `git ls-tree -r origin/main --name-only | grep -i fsyacc` finds nothing, and
  `crates/cst/src/parser/` has no `fsyacc` module.
- `git grep` on `origin/main` finds `unclosed_begin_body_start` and `impl_decl_unclosed_begin`
  in `common/range_audit.rs`, and `Unit::unclosed_begin` in `common/recovery.rs`. `main`
  still uses the old body-start rule that this commit replaces.
- `git log origin/main --grep 'fsyacc\|(#2)'` finds no landed commit from that series.

`git cherry-pick 5010d2de6` stopped with a modify/delete conflict on
`crates/cst/tests/all/fsyacc_units.rs` (deleted on our side). The other six files applied, but
they call `engine_units`, which uses the missing engine. I aborted the cherry-pick.

This hits the brief's "its approach no longer fits" stop condition. The change, and the fix
the review asks for (which is about which declarations the *engine* drops), only make sense
once the #2 engine is on `main`. The only way to port it now would be to port the #2
series with it, about 11k lines and a separate claim, or to design a rule that doesn't use
the engine. Both are new work beyond this ticket's one claim.

## Commands run

- `git fetch origin main claude/cloud-brief claude/night/train-cst`: ok
- `git checkout -b claude/unclosed-begin-key-1419 origin/main && git push -u origin ...`: ok (empty branch)
- `git cherry-pick 5010d2de6`: conflict (DU on `fsyacc_units.rs`), then `git cherry-pick --abort`
- the inspection commands listed above

## Not run

No build, tests, clippy, doc, corpus sweeps or mutation runs. There was no change to check.
The review's defect (`type U =\n  | A\n  type T = int\nbegin x\n`: the engine drops the
`begin` expression, so we report a false divergence at byte 36) was not reproduced or
addressed.

## For the coordinator

- Land #2's engine series first (`185a57b`…`978b2d2`), then re-run this port. Or decide
  whether #1419's claim can be met without the engine, which would be a new design.
- When this is ported again, the brief's points still apply: cross each `begin` body with
  earlier errors that make the engine drop declarations (the review's indentation-error case
  is one), and add a mutation showing that a misplaced declaration is still caught.
