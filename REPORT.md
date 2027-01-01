# Report for directive-arguments: report a rejected number after any argument, not only the first

`main` does accept `#foo "hi" 3I`, for the reason you gave. #2152 remembers a number only when
it is the first thing after the name (`arguments == 0`). On main, #2152's own grid lists every
`#foo "s"` / `#foo x` / `#foo 1` / `#r "a.dll"` cell with a rejected number in its class "after
an argument": F# rejects those files and we accept them. So #1346's `#foo "hi" ٣I` isn't #1346's
own mistake.

Branch `claude/numbers-after-a-directives-argument` = **152bd09**, one commit on `origin/main`
1375e0e. I did not run codex.

## The change

In `parse_hash_directive` (`decls_binding.rs`), the argument count is gone. A flag,
`fsharp_takes_them`, is cleared when the loop takes a byte string (a `String`,
`VerbatimString` or `TripleString` whose text ends in `B`), which we take as an argument and F#
doesn't. The number where the loop stops is remembered if the flag still holds.

The rest of the rule is unchanged: a name, not `light`/`indent`, the same line, no tab or lone
CR before the number, and the end-of-parse check that no other error starts between the `#` and
the number's end.

Without the byte-string exception we'd be back at round 4's finding (`#foo "s"B 1L`: F# blames
the byte string).

## The grid

A new test, `numbers_after_other_arguments_read_as_fcs_reads_them`, uses #2152's `check_grid`
with a `heads` dimension added to `Grid`. The heads are `LATER_HEADS`:
- one argument: `#foo "s"`, `#foo x`, `#foo 1`;
- two arguments: every pair of string, identifier and `INT32` (9).

Each is followed by a space, every number of the full grid (18), and every ending (4), in every
context of both file kinds. That's **8,640 files in 7.9 s** here. The same assertions hold:
- our error never where F# accepts;
- at most once;
- never at another error's start;
- where it's our only error, at F#'s first error's span;
- every file F# rejects and we accept in a named class.

| Class | Files |
|---|---|
| **our error alone** | **2,304** |
| `..` (we don't report it) | 96 |

No other file differs from F# in verdict, and no span differs. That includes `-1L` after an
argument.

In #2152's grids, "after an argument" is now "after `1l`" alone (we stop at `1l`, which F# takes).
The counts move:
- quick grid: our error alone 64 → 192;
- full grid: our error alone 912 → 2,800.

The files that grids' "after an argument" class held now fall into:
- our error alone;
- the lone CR, tab, glued-sign and `..` classes, which come after it in the order and now take
  what it used to.

The quick grid still takes 11.0 s alone; the full one 62 s.

**Undo checks:**
- With the flag cleared after every argument (first argument only, as on main), the new grid
  fails: "F# rejects and we accept 2304 files in no class", e.g. `#foo "s" 1L`.
- Without the byte-string exception, the quick grid fails: "our only error is not where F#'s
  first error is, in 40 files", e.g. `#foo "s"B 1L` (F#'s first error at 5..9).

## Checks

On 152bd09's tree, in `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`:

| Command | Result |
|---|---|
| `cargo fmt --all --check` | passed |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | passed |
| `cargo clippy -p borzoi-cst --lib -- -D warnings` (featureless) | passed |
| `cargo test -p borzoi-cst --lib` | 1391 passed |
| the quick grid, the new grid, the full grid (ignored), each alone | passed: 11.0 s, 7.9 s, 62 s |
| `cargo test -p borzoi-cst --test all -- parser_diff_hash_directive:: all_case_groups` | 16 passed |
| `cargo test -p borzoi-sema --test all -- infer_literals_diff::` | 34 passed |

## Not checked

- The rest of the cst integration tests, sema, print and the sweeps: left to CI.
- Codex: you do that.

## Notes

- The commit says "part of #2152", since #2152's PR closed the issue. Change it to #2459 if
  you'd rather.
- `1346` goes on top of this next; its report follows on `claude/cloud-report/1346`.
