# Report: #1336, the restart (`1336p`): which of a plain type and its module a path means below the head

- **Branch:** `claude/pairs-below-the-head-pinned-1336p`
- **Commit:** `bc2a54b`, one commit on `origin/main` `5041286`. It starts from the coordinator's `9107725d6`, rebased with no conflicts.
- **Restart:** this restarts `claude/companions-below-the-head-pinned-1336a`, which took five review rounds, after the independent design review named this narrower claim. On this branch it is round 1. Codex is not run here (BRIEF.md); the coordinator runs the reviews.
- **Credit:** `Co-Authored-By: Claude Opus 5.5`.

## Removed, as asked

- `Hazard`, with:
  - `EXT_NS`;
  - the base and extension declarations;
  - `hazard_valid`;
  - the hazard branches of the probe and the fixture;
  - the `EXTENSION_*` and `INHERITED_*` causes;
  - `MODULE_TAIL_FOR_TYPE`;
  - the fixture comment about `Companion.Ext`.
- `Committed`, `Cause.commits` and the mislabelled-cause check. The causes are plain reasons again.
- `Site::Segment`. It added no rows on 1336a: 143 of its 174 sites agreed, and the other 31 were ill-typed paths.
- `companion_wrong_targets.txt`, which is superseded by the full manifest below. Its `.gitattributes` merge line now names the new manifest.

What remains: 50 wrong answers, as expected.

| Cause | Rows |
|---|---|
| MODULE_BELOW_HEAD | 26 |
| GENERIC_BELOW_HEAD | 24 |

The declaring entity and the type positions are kept.

## Evidence made compulsory

What each side answers at a site is read into one `Target`, and the two agree only when every field is equal. There is no optional comparison left.

1. **Kind at every site, the leaf included.** The kind is `module`, `type`, `member` or `unioncase`: FCS's `SymbolKind`, and ours read off the resolution.
2. **Arity as an `Option` everywhere, heads included.** An entity's arity and a member's or case's declaring entity must be present. `Target::same` refuses a target missing the evidence its kind calls for, so a missing field agrees with nothing.
3. **Every cell in `tests/manifests/companion_head_diff.txt`.** Each line has the key, the verdict (`agree`, `gap`, `wrong`, `silent`, `ill-typed`) and both answers.
   - The test asserts that FCS answers wherever the path type-checks, apart from a terminal head.
   - A terminal path has no leaf site. Its only segment is its head, and reading the "leaf" there would read the head twice. Without this, the assertion fired on all 20 terminal leaf sites.
4. **An expression's leaf read at the last segment too.** Our leaf is the commit at the last segment, the smallest range and what the server shows, when there is one there; otherwise the record over the whole path.
5. **Constructors and unreadable uses.**
   - A constructor is read as its class only where the oracle's `is_constructor` says so, with the arity of the entity it is declared in.
   - An FCS use missing its assembly, full name or kind (or, for a constructor, its declaring entity) fails the sweep.
   - A site where FCS reports more than one distinct symbol fails it too.

KNOWN_GAPS (138 rows) and KNOWN_WRONG_TARGETS (50 rows) keep their reasons and their two-sided ratchet, on top of the manifest.

## Totals

1034 cases:

| Verdict | Cases |
|---|---|
| agree | 544 |
| gap | 138 |
| wrong | 50 |
| silent | 166 |
| ill-typed | 136 |

## The tests catch what they claim to

1. **The comparison ignoring the declaring entity** (`Target::same` without its `declaring` clause): the test failed. Four wrong rows went stale (`CB1BRMX/leaf`, `CB1BSMX/leaf`, `CB1eBRMX/leaf`, `CB1eBSMX/leaf`): the module's `Tail` and the generic type's render alike, so they then read as agreement. Reverted.
2. **Product mutation, `union_case_tail` returning `None` for `Tail…`:** the test failed with 150 moved rows: agree went from 544 to 442, gap from 138 to 189, and wrong from 50 to 101. Reverted.

## Commands and results

All were run through `nix develop --command …`, with tests under `setpriv --bounding-set=-dac_override,-dac_read_search`, in a worktree with its own target directory.

**While working, `cargo test -p borzoi-sema --test all companion_head_diff::`:**

- First run: failed, "FCS reports nothing at 20 sites": the terminal leaf sites, handled as above.
- Second run: failed with 20 wrong targets on terminal leaves, read at the last segment, which for a terminal path is the head. Fixed by giving terminal cells no leaf site.
- Third run: failed only for the missing manifest.
- With `BORZOI_UPDATE_MANIFESTS=1`: passed, and the manifest was generated.

**Final checks on `bc2a54b`:**

| Command | Result |
|---|---|
| `cargo fmt --check` | ok |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-sema` | ok |
| `cargo test -p borzoi-sema` | lib: 370 passed. The integration binary was **killed by SIGKILL** after about 33 min, with no test failed up to then. It was very likely out of memory: it ran beside another branch's full suite on a 15 GB machine. A rerun on its own follows, and this report will be updated with its result. |

## Not run

- `cargo test -p borzoi`, the sweeps and the corpus gate: this is a test-only change to `borzoi-sema`.
- Codex (BRIEF.md).

## What follows on this chain

- `claude/static-overloads-elsewhere-decline-2114` is pushed: the hazard cells, then the change. It stopped at the cost; see `claude/cloud-report/2114`.
- #2116 and #1336's own change are not started on this chain.
