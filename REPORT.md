# #1046: a doubted import is no certain duplicate

- Branch: `claude/doubted-import-no-duplicate-1046`, commit `07734195b7b5c3b0d9cab8046e4cc5dcda1d2c6a`, one commit on `6e70d189`.
- Source: `c24b3fb5d`. Test only. No conflicts; the code is the reviewed code unchanged, and the message is new.

## Is the test worth landing?

Yes, narrowly. One mutation fails the new test and no other: 1 failure among the crate's 1,659 unit tests, and none among its 438 non-ignored integration tests.

Mutation F, in `walk_import_file` (`crates/msbuild/src/evaluator.rs`), in the branch that doubts an import made after hidden content:

```diff
     if state.directory_build.fallback.is_none()
+        && state.reach_doubted == 0
         && let Some(hidden) = state.walk_opaque.clone()
```

This is the mistake of thinking that an import reached on a doubted path needs no doubting of its own, because the walk latches opaque after it anyway. It is the bug the ticket suspected.

Every other mutation I tried is already caught by an existing test:

| Mutation | Existing tests that also fail |
|---|---|
| A: `register_import` puts a doubted import in `imports_seen` (the reviewed commit's own mutation) | 5, e.g. `an_import_made_inside_a_followed_undecided_import_is_not_a_certain_duplicate` |
| B: the whole branch above disabled | `an_import_after_hidden_content_may_be_a_duplicate_of_a_hidden_one` |
| C: as F, but on `taken_import_path_certain` | `an_sdk_element_beside_a_resolvable_root_sdk_leaves_its_values_untrusted` |
| D: `doubted_duplicate` skips without withdrawing anything | 2 in `hidden_content_readers` |
| E: `register_import` treats followed imports as certain | 2 in `hidden_content_readers` |

A, B, D and E ran against 142 unit tests only, which was enough to show they are caught. C ran against all unit tests.

So the reviewed commit's message was misleading: its mutation (A) does not justify the test. F does.

## Does the argument still hold?

Yes. On `6e70d189` I read `walk_import_file`, `within_followed_import`, `register_import` and `doubted_duplicate`: an import made while the walk is opaque is still registered as doubted.

I also ran the shape through `dotnet msbuild -getProperty:X`, to check the test's doc comment. X is `between` when the hidden file leaves `Side` alone (with MSB4011 on the second import), and `from-a` when it rewrites `Side`.

## Commands

All through `nix develop --command`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`.

| Command | Result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-msbuild --lib -- -D warnings` | pass |
| `cargo doc` for `borzoi-msbuild`, `-D warnings`, private items, with `--all-features` and without | pass |
| `cargo test -p borzoi-msbuild --no-fail-fast` on the commit | pass: 1,659 unit, 438 integration (45 ignored), 1 doc |
| the same with mutation F | the new test fails, everything else passes |

`main` moved to `8d072e9a` (#2071, which edits `evaluator.rs`) during the work. I did not rebase. All three branches of this session merged into it without conflict; the merge passes clippy for this crate and the `hidden_content_readers` tests.

## Not checked

- The ignored corpus sweeps.
- `fsproj_stale_gate_diff`'s generator, where the ticket suggested adding the shape. It still does not draw it.
- Mutation F on the new `main`.
