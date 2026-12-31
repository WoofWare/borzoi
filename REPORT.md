# 2e, after Codex round 6: the two test fixes

**Commit:** `f207a77ef` on `claude/fsyacc-units-2e`. It's one commit on `origin/main` `39acbb98b`, and it replaces `6f9900be3`.

1. **The coverage test now counts the rows the walker read.**
   - `units::units_and_rows` returns the units plus the index into `RULES` of each row the walk dispatched. `units` calls it.
   - Both `every_row_is_reached_by_a_compared_source` and its two direct-terminal rows count those rows, not the engine's reductions. All 48 are still read.
   - When I made the walker drop the `hashDirective` row, the test failed, naming `moduleDefnOrDirective: hashDirective`.
   - `family_reductions`, which read pars.fsy, is gone. The long-run test also counts the rows read, except for `topSeparators`, which has no row.
2. **The long-run test no longer computes positions.** It uses `fcs_terminal_tags_at` and takes the names from `TERMINALS`, in a new `run_of_tags`. The test now takes 2.5 s of wall time.

**Checks on `f207a77ef`, all passing:**
- fmt `--check`, workspace clippy `-D warnings`, featureless clippy for cst, and strict rustdoc for cst (all features and none);
- `cargo test -p borzoi-cst`: 1,374, 4,356 and 17 passed;
- `corpus-sweeps.sh cst`: the same figures (724 compared, 3 differing, 3 only in a start);
- `cst-grid-base.sh 39acbb98b`.

No manifest moved. There was no subagent and no codex.
