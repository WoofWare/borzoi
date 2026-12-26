# Report: #2114, the base-class half, after review round 1

- **Branch:** `claude/static-overloads-elsewhere-decline-2114`, one commit, `74fcacc`. It sits on `claude/static-group-declines-2114c` (`c1d0396`), which sits on `origin/main` `8b90ee6`.
- **History:** the coordinator's rebuild `2e788a977` sat on 2114a. 2114a has merged into `main` (`a6b183f`), so this branch is now 2114c's commit plus this one.
- **Rebase:** onto `main` once 2114a and #1336p had merged. No conflicts.
- **Credit:** `Co-Authored-By: Claude Opus 5.5` and `Claude Opus 5.6`, kept from the rebuild.
- **Review answered:** `refs/reviews/claude/static-overloads-elsewhere-decline-2114/1`.

## The rule (the coordinator's)

`static_lookup` keeps the type's own static as the answer only in three cases:

- **a module's static:** FCS walks no hierarchy for it;
- **a field:** in the grid, FCS binds the type's own field in all 244 field cells, at every depth and beside every base or middle kind;
- **no base declares the name:** no base declares any non-private member of the name, of any kind, and every level of the chain could be read. That means `base_chain` is `Complete`, or `ObjectCapped` for a name that is not an `Object` method, and no level has a skipped member of the name.

There is no hiding by signature, no property over property and no accessor reasoning.

Where the resolver declines, inference's `static_method_group` answers. 2114c holds that to FCS first.

## The review's findings, each now a grid cell

| Finding | Cells | Before | Now |
|---|---|---|---|
| P1 a middle level of another kind (`Middle.Tail` property) | `C2*_m{sp,ip,sf,if,…}` | resolver WRONG; inference WRONG on main | resolver declines; inference declines or agrees |
| P1 accessor hiding | `C{1,2}p_*_a{own}{base}`, read and ` <- 1` | resolver WRONG | resolver declines; inference has no answer |
| P1 measure-erased signatures | `F{1,2}m_smmm_*`, `F{1,2}m_smms_*` | resolver WRONG; inference WRONG on main | both decline or agree |
| P2 binder check | the whole grid | absent | `unmodelled_binder_failures` empty |

## The grid

- 1318 calls, gated on **both** the resolver and inference: **0 wrong** on each.
- Against 2114c, the manifest moves as follows:
  - the 68 resolver `WRONG` calls become declines;
  - 862 resolver commits that agreed with FCS become declines;
  - inference commits on 141 of those 862 (inference's own answers do not move).
- The grid is built to put a member of the name in a base almost everywhere, so the corpus figures below are what this costs in practice.

## Companion corpus

The 17 INHERITED_OVERLOAD wrong answers become declines (BASE_OVERLOAD). No row becomes wrong.

## Cost

Run on `336dfc2`, which has this commit's code before the rebase (the only difference is the base), with nothing else running:

| Command | Result |
|---|---|
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-sema` | ok |
| `cargo test -p borzoi-sema --no-fail-fast` | ok |
| `cargo test -p borzoi --no-fail-fast` | ok |
| `bash tools/ci/corpus-sweeps.sh sema lsp` | ok, no manifest moved: `resolve_corpus_diff`, `infer_corpus_diff` and `infer_corpus_dump` unchanged |
| `bash tools/ci/project-corpus-gate.sh resolution` | **failed on the manifest:** 8248 → 8244 assembly matches, 0 divergences |
| the same, with `BORZOI_UPDATE_MANIFESTS=1`, then again without | ok, 8244 |
| `project-corpus-gate.sh` steps `corpus-diff-tests`, `assembly-projection`, `existence-index`, `restore-graph`, `restore-cone`, `xml-doc-source`, `project-load` | each ok |

**The four answers lost**, all `RuntimeHelpers.GetHashCode x`:

- `WoofWare.Incremental/Types.fs:409`; go-to-definition there also declines now;
- `WoofWare.LiangHyphenation/SuffixCompression.fs:51`, `:59` and `:84`.

`Object` declares an instance `GetHashCode()`, so under this rule the static no longer stands alone. I judged four to be a handful and pinned them in `crates/corpus-diff/manifests/project_corpus.txt`.

The same rule declines any static named like an `Object` method on any class, such as `String.Equals(a, b)`. These corpora only show these four.

After each rebase (main moved `55629dd` → `d9c46e2` → `8b90ee6`):

| Base | Command | Result |
|---|---|---|
| `55629dd` | `cargo fmt --check` | ok |
| `55629dd` | workspace clippy, featureless sema lib clippy, sema doc | ok |
| `55629dd` | `cargo test -p borzoi-sema --no-fail-fast` | ok: lib 370, `all` 1925 passed, 40 ignored |
| `55629dd` | `project-corpus-gate.sh resolution` | ok: 8244 |
| `d9c46e2` | workspace clippy | ok |
| `d9c46e2` | `cargo test -p borzoi-sema --no-fail-fast` | ok: lib 370, `all` 1925 passed, 40 ignored |
| `8b90ee6` | workspace clippy | ok |
| `8b90ee6` | `cargo test -p borzoi-corpus-diff --lib` | ok |
| `8b90ee6` | `project-corpus-gate.sh resolution` | ok: 8244 assembly matches, 0 divergences |

On `8b90ee6` I did not rerun the sema tests: #2173 touches only `crates/corpus-diff` and a doc. The LSP tests and the sweeps were not rerun after any rebase.

## Mutation

I removed the "no base declares the name" clause (`… .any(|&level| false && …)`). The grid then shows 68 wrong answers, and `companion_head_diff::companion_head_choice_is_sound_against_fcs` fails with 147 wrong. Both pass again once the clause is restored.

## Worth looking at

- **The `Object`-named statics.** A narrower rule could let a static stand beside `Object`'s instance methods of another parameter count, as 2114c's arity rule does for the group. I did not do this, because the rule given says "any member of that name".
- **2114b** (the extension half) is parked until this is back in review.

## Not run

Codex (BRIEF.md).
