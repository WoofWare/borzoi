# Report: #2114c, the static method group declines

- **Branch:** `claude/static-group-declines-2114c`, one commit on `origin/main` `8b90ee6`: `c1d0396`.
- **What this is:** the change the coordinator asked to split off before the resolver's: inference's own `static_method_group` was wrong on `main` in two of the three review findings, so it is held to FCS first.
- **Base:** built on 2114a `31692fe`, then rebased onto `origin/main` once 2114a merged (`a6b183f`) and main moved to `55629dd`, then `d9c46e2` (#2166, cst) and `8b90ee6` (#2173, corpus-diff). No conflicts.
- **Credit:** `Co-Authored-By: Claude Opus 5.5`.

## What inference answered by itself on `main`, per review finding

| Finding | Inference on `main` |
|---|---|
| A middle level declares the name with another kind | wrong: names the base's method where FCS names the type's own |
| Signatures equal only after measure erasure | wrong: names the derived method where FCS names the base's |
| Property accessors (getter-only / setter-only) | no answer, so not wrong |

## The change

`method_group` (behind `static_method_group` and `instance_method_group`) now declines:

1. Where a level below the owning one declares the name, non-privately, as other than a method: a property, field or event.
2. Where a method of the name of the **other** membership kind, at the owning level or below it, has as many parameters as a public method of the call's kind at a deeper level.
3. Where the partial-signature dedup would drop a deeper level's method, unless both levels' member types keep their measures (`member_types_keep_their_measures`).

Rule 2 replaced two earlier attempts, each disproved by the grid or the gate:

- **Any level below that declares the name other than as wanted-kind methods declines.** This failed 5 test groups (`infer_extension_scope_grid` alone had 585 cells), because `"abc".Equals(1)` declined: `Object` declares a static `Equals(object, object)`.
- **Decline a level whose only methods of the name are of the other kind.** This cost `Type.GetType("…")` in `simplePatterns17.fs` (2 corpus answers, 6 commits in the inference dump). The grid's `C2m_sms_pub_mimu` shows FCS binds a base static `Tail("abc")` past a middle level's instance `Tail()`, so the decline was needless.
- **Then, dropping the clause** showed in `C2m_smu_pub_mimu` that a middle instance `Tail()` hides a base static `Tail()` from `D.Tail()` (FCS names D). Rule 2 covers that by parameter count, not by comparing signatures (the `member-resolution-soundness` skill's trap 3).

## The grid: `static_overload_grid`

It now plants:

- **Middle levels (C#, depth 2):**
  - the base has a static `Tail(unit|string)`;
  - a middle level declares the name as a static method `(unit|string|int)`, an instance method, a static or instance property, or a static or instance field;
  - the type's own member is a method, property or field.
- **Accessors (C#, depth 1 and 2):** a getter-only, setter-only or read-write property, against a base static property with each of the same three, each read and written (`<- 1`).
- **Measures (F#, depth 1 and 2):** an own `Tail(float<s>)` against a base `Tail(float<m>)` or `Tail(float<s>)`.
- **The binder check:** `oracle_binders(&uses)` into `unmodelled_binder_failures`, asserted empty.

Results:

- 1318 calls; inference is gated and has **0 wrong**, with 198 commits.
- The resolver's answers are pinned. The 68 calls it gets wrong on `main` are pinned as `WRONG`, until the resolver's own change (`claude/static-overloads-elsewhere-decline-2114`).
- All 244 field cells bind the type's own field in FCS, at every depth and beside every base or middle kind.

## Mutations (each undone after)

| Mutation | Caught by |
|---|---|
| Measure check disabled (`if false && !(…)`) | grid: 2 wrong, `F1m_smmm_pub_oms` and `F2m_smmm_pub_oms` with `(1.0<m>)` |
| Non-method middle check disabled | grid: 8 wrong, e.g. `C2m_smu_pub_msp`, `_mip`, `_msf` |
| Arity check disabled | grid: 1 wrong, `C2m_smu_pub_mimu` with `()` |

## Commands

The full gate ran on `c1d0396`'s tree before the rebase (`172e933`, which has the same code as the final commit and differs only in its message), alone on the machine:

| Command | Result |
|---|---|
| `cargo fmt --check` | ok |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-sema` | ok |
| `cargo test -p borzoi-sema --no-fail-fast` | ok |
| `cargo test -p borzoi --no-fail-fast` | ok |
| `bash tools/ci/corpus-sweeps.sh sema lsp` | ok, no manifest moved |
| `bash tools/ci/project-corpus-gate.sh resolution` | ok: 8248 assembly matches (unchanged), 0 divergences |

After each rebase:

| Base | Command | Result |
|---|---|---|
| `55629dd` | `cargo fmt --check` | ok |
| `55629dd` | `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `55629dd` | `cargo test -p borzoi-sema --no-fail-fast` | ok: lib 370, `all` 1925 passed, 40 ignored |
| `d9c46e2` | `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `d9c46e2` | `cargo test -p borzoi-sema --no-fail-fast` | ok: lib 370, `all` 1925 passed, 40 ignored |
| `8b90ee6` | `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |

On `8b90ee6` I did not rerun the sema tests. #2173 touches only `crates/corpus-diff` and a doc, and sema does not depend on either. The LSP tests and the sweeps were not rerun after any rebase.

**Cost: none on either corpus.**

Earlier runs, for the record:

- **First gate (the first rule).** clippy failed on a collapsible `if` in `static_overload_corpus.rs`. `cargo test -p borzoi-sema` failed 5 groups (`String.Equals`, above). The sweeps failed in `infer_corpus_diff` and `infer_corpus_dump`.
- **Second gate.** This one was invalid. A `;` in my launch line let it start after a failed `cargo fmt --check`, so two copies ran at once, in one worktree and one target directory. The sema binary was SIGKILLed for lack of memory, and four C# sidecar tests failed on the shared fixtures. Its sweep figures are the `Type.GetType` cost above.

## Not checked / worth knowing

- Rule 2's "at the owning level" part has no grid cell: no type in the grid declares both a static and an instance method of the name over a base static. It is the cautious choice.
- Rule 2 compares parameter counts, so it declines some groups FCS would bind. It gives 0 wrong and no corpus cost.
- Codex was not run (BRIEF.md).
