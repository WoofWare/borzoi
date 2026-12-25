# Report: #1286, "the client file URI property draws no hostile names"

- Branch: `claude/hostile-file-uris-1286`
- Commit: `fc89a38426d4165769bf56c48abb009b38dca980`, the only commit on top of `origin/main` at `6e70d189`. `main` has since gained `2d89a663` and `616014e0`, which touch only `crates/assembly`, `crates/sema` and `docs`; the branch merges with them cleanly and I did not rebase.
- Ported from: `0e91d2193` on `claude/night/train-lsp`
- Result: ported, and every check run passes.

**No product code changes.** The edits to `server.rs` and `uri.rs` are inside their `#[cfg(test)]` modules, so a user would notice nothing. The new test found no wrong answer from `to_file_path`, so no case is pinned as a known fault.

## Conflict

One, in `crates/oracle-harness/src/hostile/coverage.rs`: `PENDING_BACKLOG`, the ceiling on pending rows. The commit had `(2, 83), (3, 234)` and `main` has `(2, 82), (3, 235)`. I took `(2, 82), (3, 234)`: `main`'s level 2, and one fewer at level 3 for the row this change decides. Counting the table's pending rows gives exactly 82 and 234, on the branch and in its merge with `main` at `616014e0`. Another change that lowers the same line will conflict with this one or need the same recount.

The added and removed lines under `crates/lsp` are the same as the original commit's.

## Does the argument still hold on today's `main`?

- The non-test code of `uri.rs` is the same on `main` as under the original commit (the whole file is), so the property still describes the code.
- The library's file names are the same. Only the reasons beside two of them, and the descriptions of two property-value dimensions, were reworded.
- The new manifest was not regenerated. The test passes against the original file, on Linux.

## Commands and results

All through `nix develop --command`. `S` stands for `setpriv --bounding-set=-dac_override,-dac_read_search`.

| Command | Result |
|---|---|
| `cargo fmt --check` | pass |
| `S cargo test -p borzoi --lib` (includes `uri::` and `server::`) | 1146 passed, 0 failed, 2 ignored |
| `S cargo test -p borzoi-oracle-harness` | pass: 255 unit tests (4 ignored) and 29 in the other targets, none failed; all but one of the sandbox's tests are macOS-only, so they did not run |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi -p borzoi-oracle-harness` | pass |

## Planted faults

There is no product change to undo, so I planted faults and put each back. "`main`" is `6e70d189` without this commit, running `cargo test -p borzoi --lib uri::`.

| Fault | This branch | `main` |
|---|---|---|
| `to_file_path` refuses a path with a name over 254 bytes | `every_hostile_name_in_a_file_uri_denotes_its_segments` fails | **all 20 pass, so the fault was invisible before** |
| `to_file_path` refuses a path holding `Lib`, the stem of the hostile names | the new test and `client_file_uri_denotes_one_component_per_segment` fail | **all 20 pass** |
| `to_file_path` drops one trailing space | the new test and `file_path_round_trips_like_url` fail | `file_path_round_trips_like_url` fails |
| the new test skips names that are not UTF-8 before counting them | the census fails, naming `name.non-utf8` | not applicable |
| the row in `boundaries.tsv` goes back to `pending 3` | `the_checked_in_table_matches_the_workspace` fails | not applicable |

## For the reviewer

- **The existing property catches a fault only if it hits many hostile names.** `client_file_uri_denotes_one_component_per_segment` now mixes one name, picked at random, into about one case in four. That caught the `Lib` fault but not the two that need particular names (over 254 bytes, a trailing space). The new enumerating test catches those reliably.
- With `..` after the hostile directory, `url` removes the name while parsing, so that position tests the removal and not the decoding, except for the dot names. The test's comment says so. The position with a plain directory covers decoding.
- Both tests run on Unix only, as the property did before.

## Not checked

- The integration tests of `borzoi`, the ignored sweeps and `project-corpus-gate.sh`: nothing they run changes.
- macOS and Windows.
- No codex review was run, as the brief asks.
