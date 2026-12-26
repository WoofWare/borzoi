# Report: #1049, a toolset seed never fills a slot the project may have written

- **Commit:** `0596c3f` on `claude/toolset-seed-1049`, one commit on `origin/main` `d9c46e2`. It was cherry-picked from `020d89103` (`origin/claude/night/train-msbuild`) onto `a6b183f`, then rebased three times as `main` moved (`55629dd`, `bf50daf`, `d9c46e2`). All three rebases were clean.
- **`main` had already done the product change.** `a4be00d`, "msbuild: a toolset slot a doubted write emptied stays empty (#1816)", added `&& self.trust_of(name).is_certain()` to the seeds of `MSBuildExtensionsPath32`, `MSBuildSDKsPath` and `MSBuildExtensionsPath`, as `020d89103` did. It also made `an_overridable_toolset_seed_keeps_a_refused_writes_uncertainty` an oracle test. So the commit is now **tests and two doc fixes**, with a new message. No product code changes.

## Conflicts and how they were resolved

Every conflict in `src/` came from `main` having moved on:
- **`evaluator.rs`:** `main` has the same trust check, with its own comment; I kept `main`'s. Its second walk (`rewritten_after_refusal`, `is_certain_setting_aside_refusal`, `Trust::is_certain_but_for_refusal`), whose comments the overnight commit reworded, no longer exists, and neither do the two `ImportGroup` / `follow_explicit_import` comment hunks' context. Taken from `main`.
- **`directory_build.rs` and `properties/trust.rs`:** the same; `main`'s side.
- **`with_imports_tests/toolset_seed.rs`:** the three #1153 tests the overnight commit renamed are gone on `main`. I kept `main`'s file and added the new test, and `canonical_sdk_with_targets`, which it needs.
- **`tests/all/toolset_seed_provenance.rs`:** `main`'s rewrite is stronger than the overnight change (it asks MSBuild), so I kept it, and its now-stale module doc took the overnight wording.

What the port keeps:
- `a_seed_never_fills_a_slot_the_project_may_have_written`, widened to a grid, with the review's assertion (below);
- the `sdk-refused-toolset-seed` route in `fsproj_global_perturbation_diff`, pinned to MSBuild's `xDebug`;
- the doc of `PropertyMap::insert` and the module doc of `toolset_seed_provenance.rs`. Both said an overridable seed goes into a slot a refused write left unbound and keeps the refusal, which hasn't been true since #1816.

## The review's P3: the raw value on undecided rows

**It's real on the port.** I removed the trust check on the overridable pair and skipped the refused rows. On the first undecided row (`<MSBuildExtensionsPath32 Condition="'É' == 'é'">1.0</…>`, explicit import), the old assertions all pass, `!is_exact` and `A` untrusted. The test fails only at the new raw-value check: `A holds the toolset's seed Some("…/dotnet/sdk/10.0.100")`. The same happens with the check removed on `MSBuildExtensionsPath` alone (`…/10.0.100/`).

**The rest of its class.** `a_seed_never_fills_a_slot_the_project_may_have_written` is now a grid of **30 rows**:
- the three names;
- five ways to write one that the walk can't settle: a refused body; an undecided `Condition` on the element, on its `<PropertyGroup>`, or on a `<When>`; a refused body under a decided `<When>`;
- two placements: an explicit `Sdk.props` import before the read, or `<Project Sdk>` with the read in `Sdk.targets`.

Each row checks the name is not exact and `A` is untrusted. Each refused row also checks `UnsetInexact(Refused)`. Each row where no seed came before the write checks the raw values: neither the name nor `A` holds the toolset's path, and `A` is `""`.

**One exception, which is not a defect.** Under `<Project Sdk>`, the implicit `Sdk.props` seeds the slot before the body runs. That is what MSBuild does too: the toolset defines these names before it reads the project. So an undecided write there leaves the earlier value bound and doubted, and those rows check the reads only. My first version asserted the raw value there too, and failed on exactly that.

**The same blind spot in `main`'s oracle test.** `an_overridable_toolset_seed_keeps_a_refused_writes_uncertainty` only asserted `!is_exact`. With both trust checks removed, it still passes on its undecided rows. It now also writes `<C>$(name)</C>`, holds MSBuild's `C` to `/custom`, and holds our raw `C` to anything but the seed that the same project without the write gets. The published table holds no toolset names, so the copy is the only way to see the raw value. Under the mutation it fails: `C copies the toolset's seed`, `…/sdk/10.0.401/Sdks`.

## Mutations

| Mutation | Caught by |
|---|---|
| No trust check on `MSBuildExtensionsPath32` / `MSBuildSDKsPath` (refused rows skipped) | the grid, by the raw value alone (`A` holds the seed) |
| No trust check on `MSBuildExtensionsPath` (refused rows skipped) | the grid, by the raw value alone |
| No trust check on `MSBuildExtensionsPath` (all rows) | the grid: `MSBuildExtensionsPath reads Value(…)` on the refused row |
| Both checks removed | `toolset_seed_provenance`'s new `C` check |

## Commands run

All under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

1. `git checkout -b claude/toolset-seed-1049 origin/main` (`a6b183f`), pushed empty; `git cherry-pick 020d89103`: conflicts as above.
2. `cargo test -p borzoi-msbuild --lib toolset_seed`, with the four mutations above (each reverted after):
   - 1st: 10 passed, 1 failed (the `<Project Sdk>` undecided row, as described);
   - then 11 passed.
3. `cargo test -p borzoi-msbuild --test all toolset_seed_provenance::`:
   - 1st: failed, because the published table holds no toolset name;
   - then passed with `C`, and failed under the mutation as described.
4. `cargo fmt`; `cargo test -p borzoi-msbuild` on `a6b183f`: 1660 unit and 445 integration tests passed (45 ignored), `sdk_chain_properties_are_exact_or_declined_under_every_global_set`, with the new route, among them.
5. Rebased onto `55629dd` (`main` had moved, with changes to `crates/msbuild`). The gate on `59a1cd6`:
   - `cargo fmt --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings` and `cargo clippy -p borzoi-msbuild --lib -- -D warnings`: clean;
   - `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-msbuild --no-deps --document-private-items`, with and without `--all-features`: clean;
   - `cargo test -p borzoi-msbuild`: 1660 unit and 445 integration tests passed (45 ignored).
6. Rebased onto `bf50daf` (another msbuild change on `main`). On `42002c4`: both clippy runs clean; `cargo test -p borzoi-msbuild`: 1661 unit and 450 integration tests passed (45 ignored).
7. Rebased onto `d9c46e2`, which changes `crates/cst` only; `borzoi-msbuild` and the crates its tests build do not depend on it. Workspace clippy on `0596c3f`: clean. The msbuild tests were not run a third time.

## Not checked

- `bash tools/ci/corpus-sweeps.sh msbuild` and the whole-project gate: the change is tests and doc comments only, and moves no answer of the evaluator.

## For the reviewer

- The commit claims less than the overnight one, because `main` already had the product change. If you'd rather not land a tests-only change, the parts most worth keeping are the review's raw-value assertion and the `C` check in the oracle test.
