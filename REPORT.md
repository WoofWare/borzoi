# #2096: ON HOLD, as asked. State when it was put down

Branch `claude/offside-in-parens-keeps-declarations-2096`, one commit, `5207311`,
on `a143e35`.

**What it does.** It never needed an offside line: `(f ,)` did the same. The
lex filter swallows the `)`, so after the comma the next filtered token is the
module's own `OBLOCKSEP`, and the tuple loop stepped over it to look for an
element. It now stops where the raw stream has the closer next (`declExpr COMMA
ends_coming_soon_or_recover`).

**Results.** The new grid (46,512 sources, about 40 s) pins 303 lost
declarations where `main` loses 2,189. No other recovery grid moves.

**Checked:** the recovery grids, fmt, workspace and featureless clippy, both doc
runs: ok. Undoing the change moves the new grid by about 1,900 lines.

**Not run:** the full `borzoi-cst` suite, all sweeps, sema, lsp. They were
stopped when this was put on hold. The grid's helper here is older than the one
on #2095 and #2094: it does not pin sources only we accept.
