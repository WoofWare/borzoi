# Report: `claude/broken-record-fields`, a record field cut short at its own `}` takes nothing past it

Branch `claude/broken-record-fields`: one commit, **`b9a5147`**, on
`origin/main` at `9f8a24a`. A new change, asked for by the coordinator
after 1055's first review, to go under 1055.

## What `main` did, for plain names

The coordinator asked me to check 1055's three findings with plain names on
`main`:

1. **A later field with no value, then something after the brace**
   (`{ a = b; c = } + y⏎let z = 2`). On `main` the field reads `+ y` as
   `c`'s value, past the record's swallowed `}`. But with `let z` at
   column 0, `main` loses no declaration: the grid on `main` has no loss
   for that cell. So with a plain name this is a wrong tree on broken
   input, not a lost declaration. (1055's operator-named version lost
   `z`; that is 1055's own path.)
2. **`{ a = b; c }⏎    let z = 2`** (an indented `let` after a record with
   a broken later field). `main` loses `z`, where FCS keeps it: the same
   as 1055's 168.
3. **`let!` in a field value** (`{ a =⏎ let! q = g⏎ q }`). **FCS's parser
   accepts this** with a plain name (`fcs-dump ast`: `ParseHadErrors:
   false`), and so do `main` and this branch. With `let!` in a later field
   (`{ a = 1; b =⏎ let! … }`), FCS, `main` and this branch all reject. So
   for plain names there is nothing to do. The 1055 finding is about the
   operator-named path, which FCS rejects there.

## The change

In `parse_record_field`:

- **Name guard.** After the field's name, if the next significant raw token
  is the record's own `}` (`record_closer_next`), report the missing `=` at
  that `}` and end the field. Before, the parser looked at the filtered
  stream, which skips the swallowed `}`, and took the next line's or the
  enclosing expression's tokens for this field's `=` and value.
- **Value guard.** After the `=`, likewise: if the `}` is next, report the
  missing value there.
- **In-place errors.** The field's errors (these two, and the existing
  missing-`=` and missing-value errors) go through
  `push_in_place_recovery_error`, as 1054's FS0609 does. So the binding
  around a record that reaches its own `}` stays clean, and
  `parse_module_let` still takes an indented `let` after it as the next
  declaration, as FCS does. A record that doesn't reach its `}` still
  reports the closer's ordinary error, so its binding stays unclean, as on
  `main`.

**Steps, measured on the grid:**

| version | losses (`main` 926) |
|---|---|
| guards alone | 926 (they fire, but the errors still made the binding unclean) |
| guards' own errors in place | 782 |
| every field error in place | **734** |

Nothing new was lost at any step.

## The grid

New: `crates/cst/tests/all/parser_diff_record_field_grid.rs`, with its row
in `boundaries.tsv` and a line in `tools/cst-grid-base.sh`.
- **Heads**: `a`, `M.a`, `global.a`.
- **Openers**: `seq {`, `{`, `{ r with`.
- **Values**: `b`, nothing, `b; c = d`, `b; c =`, `b; c`, `b; c d`, `b;`, an
  offside `b`, and `b⏎      c`.
- **Followers**: nothing, ` y`, ` + y`, and `⏎  + y`.
- **Cuts at every token end** (`borzoi_cst::lexer::lex`).
- **7 surroundings**: a stray `;` line, a `do ()`, and an indented `let`
  with and without a declaration after it, among them.

The base is `main`'s parser (`tools/cst-grid-base.sh`).

**Result:** no cell differs from FCS (verdict, or tree where both accept),
on `main` or here. Losses: `main` 926, here **734, all of them `main`'s**
(the base check holds, with no exemption). Of the 734, by hand:
- **432**: the dedented `⏎  + y` follower. The whole `let x` is lost even
  for a whole record (`seq { M.a = b }⏎  + y`), so it is a layout gap, not
  about fields.
- **57**: records with no `}` at all (cut short). The closer's error leaves
  the binding unclean, as on `main`.
- **245**: copy-and-update cells. They have their own mechanisms:
  - An offside value after `{ r with a =` breaks the copy-and-update's own
    layout (`expected expression after record field`, then an offside
    diagnostic at the value).
  - The copy-and-update path refuses a `global`-rooted field after `with`
    (`expected a field binding in record expression` at `global`), so
    `{ r with global.a =  } + y` loses `let x` itself.

  Neither is a field reading past its `}`. **These three classes are not
  addressed here**, and need more than this change's rule.

**Plain field lists that reach their `}` keep every declaration FCS keeps**
in this grid.

**The FS0609 grid** (`brace_field_equals_grid`, from 1054) keeps 18 more
declarations here than on `main`, each an indented `let` after a record
with a broken later field. Its manifest lost those 18 lines; its base check,
tree hashes included, holds.

## Mutations

- **The guards without the in-place errors**: the grid shows no
  improvement (926), so the in-place part is what keeps the declarations.
- **The guards removed, in-place kept**: not run separately. The tree
  change for `{ a = b; c = } + y` (no longer reading `+ y` as `c`'s
  value) is not graded by this grid, which counts only verdicts, trees
  where both accept, and lost declarations.

## Commands and results

All under `nix develop --command`; tests under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

| command | result |
|---|---|
| `tools/cst-grid-base.sh` | wrote the base (other grids' base files reverted) |
| `fcs-dump ast` on the two `let!` probes | `{ a =⏎ let! …}` accepted; `{ a = 1; b =⏎ let! … }` rejected |
| our parser on the same two, this branch and `main` | 0 errors; 5 errors (both) |
| `cargo fmt --check`; workspace clippy; `cargo clippy -p borzoi-cst --lib`; `cargo doc` (both feature sets) | clean |
| `cargo test -p borzoi-cst -p borzoi-print -p borzoi-sema` | first run: `brace_field_equals_grid`'s manifest moved (18 losses fewer, above), regenerated; then cst lib 1353, all 4201 (73 ignored); print 55 + 5; sema lib 370, all 1925 (40 ignored) |
| `bash tools/ci/corpus-sweeps.sh cst sema` | all 22 steps ok; no manifest moved |

## Not checked

- The whole-project gate and `cargo test -p borzoi`.
- A grid of broken *values* inside a field (an unclosed parenthesis in a
  value, say) under the in-place rule. Those errors come from the
  expression parser, not `parse_record_field`, so they stay as on `main`.

The trailer is `Co-Authored-By: Claude Opus 5.5`.
