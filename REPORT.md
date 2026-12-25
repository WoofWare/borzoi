# #551: four leftovers in `borzoi-msbuild`

- Branch: `claude/four-leftovers-551`, commit `f71ea89f40b50cd649d2e126d85490fae36f5a70`, one commit on `6e70d189`.
- Source: `bd3c05ae9`.
- **All four remain on today's `main`; none was dropped.**
- **No answer changes.** The one product change replaces a predicate with one that accepts the same names.

## The four

1. **A test that asserted nothing.** `unreadable_band_directory_degrades` checked whether the directory was unreadable after restoring its permissions. It now checks while they are withdrawn.
2. **One predicate written twice.** `is_referenceable_name` is deleted and `is_valid_name` is used in its place.
3. **The crate's module documentation** said it expands no globs, follows no imports and models no property functions.
4. **The `UnsupportedLayout` documentation**, and the same text in two other places, said workload sets and install-state pins are always declined.

## Differences from the reviewed commit: please look at these

- `main` has a second use of the deleted predicate, in `computing_expressions` (`properties/expr.rs`). It now calls `is_valid_name` too, so `properties/expr.rs` imports from `crate::evaluator`, which it did not before.
- The last part of the module documentation is reworded. The reviewed text said everything unmodelled emits a `Diagnostic`. On today's `main` some constructs are skipped without one (`HidingConstruct::Skipped`), so it now says most do. It also points at the gaps that the fields' own documentation lists, and names package references among what the crate evaluates.

## Conflicts

- `properties/mod.rs`: the list of re-exports. I kept `main`'s list without `is_referenceable_name`, and did not bring in the source branch's extra `MAX_EXPRESSION_NESTING` export.
- `sdk_resolver/workloads/tests.rs`: `resolve_targets` takes one argument fewer on `main`. I kept `main`'s call inside the new closure.

## `evaluator.rs`

The change there is one call and the comment above it, in the environment loop of `State::new`. #2071 (`TreatAsLocalProperty`) has since landed on `main` in the same file; this merges with it without conflict.

## Proof

- **Item 1.** With `read_dir_or_degrade` changed to read an unreadable directory as empty, `main`'s version of the test passes and the repaired one fails. Without that change, the repaired one passes. It needs `setpriv`: for a plain root user it still asserts nothing, because permission bits do not bind root.
- **Item 2.** I compared copies of the two functions on 6,545,408 names: every Unicode character alone and in three positions beside ASCII letters, and every three-character ASCII string. They agree on all of them.
- **The environment filter.** Turning it off fails `fsproj_environment_diff::certain_environment_reads_are_exact` and `generated_environment_snapshots_are_certain_implies_exact`. I learned this by accident (see "Commands"). None of the 29 unit tests with `env` in their name catches it; I did not try the others on purpose.
- Items 3 and 4 are documentation, so there is nothing to mutate.

## Commands

All through `nix develop --command`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

| Command | Result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-msbuild --lib -- -D warnings` | pass |
| `cargo doc` for `borzoi-msbuild`, `-D warnings`, private items, with `--all-features` and without | pass |
| `cargo test -p borzoi-msbuild --no-fail-fast`, run twice | pass both times: 1,658 unit, 438 integration (45 ignored), 1 doc |

I ran the full suite twice because the first run shared a target directory with other worktrees, and Cargo gave their artifacts the same names. That let another branch's run link this branch's library with the environment filter turned off. The second run had its own directory.

`main` moved to `8d072e9a` during the work. I did not rebase. All three branches of this session merged into it without conflict; the merge passes clippy for this crate, its `workloads`, `properties`, `treat_as_local` and `hidden_content_readers` unit tests, and `certain_environment_reads_are_exact`.

## Not checked

- The ignored corpus sweeps.
- The tests of crates that depend on this one. The workspace clippy builds them.

## Left in the ticket

The parser's `{tok:?}` message, the `AGENTS.md` and NuGet-plan claims, the uncached refusal on `UnreadableCompileItem`, and the may-throw pruning from #1036. I did not check whether `main` has already fixed any of these. The `Display` text of `UnsupportedLayout` still speaks only of a workload layout; it is shown to users, so I left it.
