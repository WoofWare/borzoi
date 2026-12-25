# #2095: ON HOLD, as asked. State when it was put down

Branch `claude/semicolon-line-keeps-declarations-2095`, one commit, `1f5cb7f`, on
`a143e35`.

**What it does.** FCS's `sequentialExpr: declExpr seps sequentialExpr` puts a
separator only after an expression, and `typedSequentialExprBlock` and
`declExprBlock` have no error production after their `OBLOCKBEGIN`. So a block
or `let` body with no expression in it no longer takes the `;` and all that
follows. FCS recovers further out (`declExpr AMP_AMP recover`,
`hardwhiteLetBindings error`).

**Results.** The new grid (10,800 sources, about 15 s) pins 309 lost
declarations where `main` loses 1,148, and no source FCS rejects is newly
accepted (60 on `main`, 60 now). `rhs_error_grid` loses 4 lines;
`recovery_sweep`'s `ByteString02.fs` goes from `divergent 1/8/11` to
`outside-damage 8/8/11`. No existing manifest gains a line, and nothing is
worse than `main`. Each of its three rules is caught by the new grid when
undone, the first two by `rhs_error_grid` as well. What is left is mostly inside
a bracket that is still open, or the known swallowing of `type` and `module`.

**Checked:** `cargo test -p borzoi-cst` and `-p borzoi-oracle-harness` ok;
every cst sweep ok (after regenerating the one improved line above); fmt,
workspace and featureless clippy, both doc runs ok. After those, only the
grid's shared helper and its two manifests changed, and only the grid was
re-run.

**Not known:** sema. The `borzoi-sema` test process was killed for lack of
memory, with other builds running beside it, so it gave no result. The sema
sweeps did not run. No lsp tests.
