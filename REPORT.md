# Report: shapes from real code that our parser rejects

Each open branch has one commit and its own report on `claude/cloud-report/`, with the details and the PR text.

| Shape | Branch | Commit | Report | State |
|---|---|---|---|---|
| `{\| f 1 with Age = 41 \|}` (and #1861) | | | `real-code-parser-anonymous-copy-and-update` | Merged, #2556 |
| `let (<@@ @@>) x = x` (#1057) | | | `real-code-parser-quotation-names` | Merged, #2581 |
| `AST.(mod) a b` | | merged as `272198a` | `1859` | Done |
| `extern int f(byte[] \| null value)` | `claude/parser-shapes-from-real-code-extern-null` | `897f7b7` | `real-code-parser-extern-null` | No findings in round 4; waits for a place |
| `(f none<int>: int option)` | `claude/type-application-colon-grid-2457` (tests only) | `3727145` | `colon-grid` | Fixed by #2546; keep or drop the grid |
| `{ new IDisposable` with `interface Meh …` below | none of mine: `claude/interface-right-of-new-2019` covers it | | | |

From the same brief, but not one of these shapes, in the order to merge them:

| What | Branch | Commit | Report | State |
|---|---|---|---|---|
| No `/` in a signature's type | `claude/no-slash-in-a-top-type` | `2810740` | `no-slash` | Open, #2595 |
| No attributes on a constraint's subject | `claude/no-attributes-on-a-constraints-subject` | `8d7cc5d` | `subject-attributes` | Ready for round 1 |
| A signature's literal is one expression (#1956) | `claude/a-signatures-literal-1956`, on the one before | `3861995` | `signature-literal` | Ready for round 1 |
| Constraints that end a body (#2462) | `claude/constraints-end-a-body-2462`, on the one before; needs `no-slash` | `5003dba` | `constraint` | Ready for round 1 |

`claude/parser-shapes-from-real-code-after-type-application` isn't needed any more.

**Merging:** each merges cleanly with `main` at `822ce00`. Merging one may make another conflict in `boundaries.tsv`, where rows sort next to each other: keep both.

**Left undone:** #1860 and #1404, which you replaced with this list.
