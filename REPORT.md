# Report for #2152, restart round 5 rebased: on today's main

Branch `claude/one-error-for-a-directive-number-2152` = **acd0c6b**, one commit on `origin/main`
6688e48. It replaces fb2cf39. I did not run codex.

## The rebase

One conflict, in `crates/cst/src/parser/cursor.rs`. #2457 gave `Parser::new` the lex filter's
`adjacent_prefix_ops` and the stop height as parameters (`tree_height_stop` from the caller).
I kept main's fields and added `directive_numbers: Vec::new()` after them. `restart` still
builds its parser with `Self::new`, so a parse that starts over still starts with none.

One test needed the new signature: `a_restarted_parse_starts_with_no_directive_numbers`
(`parser/tests/directive_numbers.rs`) now calls `Parser::new(src, raw, run.tokens,
run.adjacent_prefix_ops, TREE_HEIGHT_STOP)`, as `depth_latch.rs` does on main. Nothing else
changed.

## Checks

On acd0c6b, in `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`:

| Command | Result |
|---|---|
| `cargo fmt --all --check` | passed |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | passed |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` (featureless) | passed |
| `cargo test -p borzoi-cst --lib` | 1382 passed |
| `cargo test -p borzoi-cst --test all -- parser_diff_directive_numbers:: parser_diff_hash_directive:: all_case_groups` | 17 passed, 1 ignored (the full grid) |
| the quick grid alone, twice | 14,700 files in 11.6 s and 11.7 s; counts as pinned |
| `cargo test -p borzoi-sema --test all -- infer_literals_diff::` | 34 passed |

## Not checked

- The full grid, the rest of the cst integration tests, sema, print and the sweeps on this
  commit: left to CI. Nothing in them changed with the rebase but main's own commits.
- Codex: you do that.

## Notes

- `1346` follows on `claude/cloud-report/1346`.
