# Report: #1419 (unclosed-`begin` key), round 3

**Commit:** `bd261ebe` on `claude/unclosed-begin-key-1419`, one commit on `fa9e47c1`
(the parent of `refs/reviews/claude/unclosed-begin-key-1419/2`, `255532915`). It keeps
both credit lines. Every check below passed on `bd261ebe`.

## The two asks

1. **A report `#line` maps to more than one place claims nothing.**
   `fcs_diagnostic_places` gives each FS0553 report every physical place its line maps to.
   The key takes a report only where that is exactly one place. `fcs_diagnostic_spans`, used
   by the rest of the relation, is unchanged: it is the flattened places.
   - The case is in `each_condition_of_the_begin_key_holds`:
     `module A = begin⏎    fun x⏎end⏎# 1 "a.fs"⏎let test = begin x;;⏎`, where line 1 is
     two `begin`s at once. Nothing is claimed.
   - Round 2's code claimed one of the two there.
2. **The bodies that must be claimed, pinned by hand.**
   `parser_diff_unclosed_begin_grid::each_kind_of_body_is_keyed_at_the_begin` has a
   hand-written `MUST_BE_CLAIMED` list. It holds 52 complete expressions, one for each kind
   of token that can start one:
   - names;
   - every literal form and interpolated strings;
   - each bracket, `(1)` among them;
   - the prefix operators;
   - the expression keywords.

   Each is put after an unclosed `begin`, and every one must be keyed at the `begin`.
   Round 2's probe test is gone.

   A probe while writing the list found five bodies the rule does not claim, because FCS
   ranges each from elsewhere: `?x`, `fun`, `fun x`, `match a` and `match`. They are not in
   the list.

## One defect of my own, found by the gate and fixed

The first draft of this round also turned round 2's "no `begin` token at the reported
place → skip" into a panic, on the reasoning that only that rule reports 553. The full
suite proved that wrong. In `recover_debris_grid_matches_fcs`, the cell
`module M⏎let a = 0⏎-> foo  begin⏎let after = a⏎let z = 2⏎` has FCS reporting 553 at the
`begin` (offset 27), but our tree holds no `begin` token there. I restored round 2's skip,
so nothing is claimed, and the message says so. The panic was not something you asked for.

## Manifests

None move against round 2 (`255532915`): the diff is `common/recovery.rs` and
`parser_diff_unclosed_begin_grid.rs` only.

## Checks (in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

```
cargo fmt --check                                                     ok
cargo clippy --workspace --all-targets --all-features -- -D warnings  ok
cargo clippy -p borzoi-cst --lib -- -D warnings                       ok
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst   ok
the same, featureless                                                 ok
cargo test -p borzoi-cst   1343 unit + 4174 integration passed (70 ignored)
bash tools/ci/corpus-sweeps.sh cst                                    ok
```

## Mutations

These were run on the draft before the fix above. The fix touches neither the place filter
nor the bodies, but I did not rerun them on `bd261ebe`.

- Taking a report's first place instead of requiring exactly one fails
  `each_condition_of_the_begin_key_holds`.
- Claiming nothing for a source with a `(` fails `each_kind_of_body_is_keyed_at_the_begin`,
  on `(1)`, `struct (1, 2)`, `for i in 1..2 do ()` and `new T()`.
