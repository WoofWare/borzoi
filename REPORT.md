# Port report: #1336, first commit (tests only, pinned), round 3

- **Branch:** `claude/companions-below-the-head-pinned-1336a`
- **Commit:** `9106e1f`, one commit on `origin/main` `a349e07`.
  - It amends the coordinator's `852d2c1` (`refs/reviews/…/2`'s parent).
  - Both credit lines are kept, as asked: `Co-Authored-By: Claude Opus 5.5` and `… 5.6`.
- **This round:** the union cells move out to #2116, as the coordinator asked, and every segment is now graded.

## What changed against `852d2c1`

### Union cells removed

`CarrierCell` is removed, with everything only it needed:

- in the corpus: `LOW_NS`, `HIGH_NS`, `CARRIER_LEAF`, `Side`, `UnionDepth`, `carriers()`, and their namespaces in `Generated.fs`;
- in the fixture `.fsproj`: the comment;
- in the test: `Probe::of_carrier`, the causes `UNION_CARRIER` and `UNION_HEAD_OVER_MODULE`, the gap cause `UNION_OPENS_DECLINE`, and their 7 wrong-target and 20 gap rows.

### The two rules the union cells needed

I checked whether any remaining cell needed them by running the test with a temporary print at each rule. Neither fired: no cell had FCS report several symbols at a site, and no cell took the last-segment fallback.

- **Several symbols at one site.** The any-of comparison is removed. A site where FCS reports more than one distinct symbol now **fails the harness**, naming the cell. It does not take the first symbol, which was the round-1 flaw.
- **Constructors.** The last-segment fallback and the constructor rule are removed.

Both come back with the union cells on the #2116 branch.

### Every segment graded

A plant's path has one segment besides its namespace, head and leaf: the outer module `O<name>` of the cells below a module.

- `Site::Segment(i)` grades each such segment as the head is graded.
- This adds 174 graded sites: 143 agree with FCS, and 31 commit where FCS reports nothing on a path that does not type-check.
- No new gap or wrong-target row.

## Totals

1594 cases:

| Outcome | Cases |
|---|---|
| Agree | 821 |
| Silent on both sides | 192 |
| Ill-typed | 167 |
| Gaps | 262 |
| Wrong targets | 152 |

The 152 wrong targets, by cause:

| Cause | Issue | Rows |
|---|---|---|
| MODULE_BELOW_HEAD | #1336 | 26 |
| GENERIC_BELOW_HEAD | #1336 | 48 |
| EXTENSION_OVERLOAD | #2114 | 17 |
| INHERITED_OVERLOAD | #2114 | 17 |
| EXTENSION_HEAD | #2115 | 24 |
| MODULE_TAIL_FOR_TYPE | 8 under #2115's heads, 12 under #1336's | 20 |

The union rows (#2116, 7 wrong targets and 20 gaps) are no longer in this commit.

## Commands and results

All were run through `nix develop --command …`, with tests under `setpriv --bounding-set=-dac_override,-dac_read_search`, in a separate worktree with its own target directory.

**While working:**

- `cargo test -p borzoi-sema --test all companion_head_diff::` with the temporary prints: passed, and neither rule fired.
- The same, after the edits: passed.
- `cargo test -p borzoi-sema --test all companion_head_diff::report_companion_head_choice -- --ignored --nocapture`: used to count the segment sites and the totals.

**Final checks on `9106e1f`:**

| Command | Result |
|---|---|
| `cargo fmt --check` | ok |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-sema` | ok |
| `cargo test -p borzoi-sema` | ok: lib 370 passed; `all` 1923 passed, 40 ignored |

`origin/main` was `a349e07` when pushed.

## Not run

- **Codex:** BRIEF.md forbids it.
- **`cargo test -p borzoi`, the sweeps and the corpus gate:** this is a test-only change to `borzoi-sema`.
