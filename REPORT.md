# #2120: a base file loses the keys that no longer diverge

Model: Claude Opus 5.6 (`claude-opus-5-6`, as this session is configured).

**Please don't review it yet: its base files want one more refresh, after #2260, #2268 and 2124g have merged.** #2260 brings a grid with a base of
its own. The code won't change. Branch `claude/base-keys-gone-2120`, one commit, `2191f7032`, on 2124g (`3b106b5cb`). It changes tests and
one document, and no parser code.

## What it does

A grid's base file was checked one way: a key that diverges must be in it. Now a key in it must still diverge, too.

- **A key that no longer diverges fails the grid,** and the message says how to take it out.
- **`BORZOI_UPDATE_MANIFESTS=1`,** which regenerates the grid's manifest, takes it out of the base. It never puts one in.
- **Only `tools/cst-grid-base.sh` puts keys in,** and it runs over `main`'s parser, as before.

So a parser change shrinks the bases of the grids that it improves, in its own diff. It holds for all 13 grids with a base, as
they share one function.

## It works on a real change

I regenerated the bases over `main` (`d609041da`), which doesn't have 2124g, and ran the grids with 2124g's parser. The check
failed for the three grids that 2124g improves, and for the very keys whose lines leave their manifests: 9 in
`module_recover_grid`, 680 in `record_field_grid` and 2 in `random_edits_recovery`. After an update run, all pass.

## The base files

| grid | checked in | over `main` | shrunk |
|---|---|---|---|
| `brace_field_equals_grid` | 605 | 251 | 251 |
| `bracket_leftovers_grid` | 352 | 352 | 352 |
| `composed_pairs` | 5,882 | 5,882 | 5,882 |
| `composed_programs` | 1,875 | 1,875 | 1,875 |
| `debris_grid` | 1,136 | 1,126 | 1,126 |
| `decl_sequence_grid` | 2,502 | 2,356 | 2,356 |
| `glued_brack_pat_recovery` | 177 | 81 | 81 |
| `module_recover_grid` | 3,135 | 3,075 | 3,066 |
| `nested_module_scope` | 1,334 | 1,334 | 1,334 |
| `random_edits_recovery` | 3,825 | 3,825 | 3,823 |
| `record_field_grid` | 19,157 | 18,161 | 17,481 |
| `rhs_error_grid` | 17,311 | 16,656 | 16,656 |
| `unfinished_followers` | 1,410 | 664 | 664 |

**5,094 keys that `main` already gets right were still excusing,** 2,988 of them in `record_field_grid`.

Two bases also gain keys, which are `main`'s and weren't in the files yet:

- **`record_field_grid`, 1,992:** the losses that #2247 accepted. Its accepted list still names them too. That does no harm: a
  key in it that no longer diverges fails as well, and has to be taken out by hand.
- **`unfinished_followers`, 39:** cells that this grid lets be worse than its base by a rule of its own, where the finished
  form of the construct loses the same thing.

## Tests

`a_base_only_loses_keys`: a key that is gone leaves, the header and the rest stay as they are, and a new key doesn't come in.

## Checks so far

- every grid with a base, three times: failing as above, with the update, and passing after it (83 tests)
- the `recovery` sweeps, the same three ways (6 tests)

I'll run the rest after the refresh. Nothing was run on macOS.
