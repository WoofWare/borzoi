Checked by the coordinating session, 2026-12-27.
- The final copy (`v2/`) on 80 fresh seeds (700000-700079): no wrong name.
- With one fault put in at a time, each run found wrong names: modules before types in patterns (1), types not sorted by number of parameters (3), a value at a path's head not first (2), `open` of only the newest module (14). So the comparison can fail.
- Of the 170,427 names, 51,486 are a declaration that both name, 9,593 a new name, and 109,348 nothing on either side. About 4,470 more are "silent": the copy finds something that F# refuses and doesn't record. They aren't counted as wrong.
- Not checked: the issue table (48 of 117 were run by the subagent, the rest sorted by reading), the figures for borzoi's `main`, and the runs over compiled libraries.
- Runs in parallel share `tmp/` and break each other: run one at a time, or set NR_TMP for each.
