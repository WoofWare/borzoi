# Report: 2e, FCS's module-level declarations read off FsYacc's engine (#2)

**Branch:** `claude/fsyacc-units-2e`, one commit `f0054555` on the restarted engine's round 2
(`beff9598`, `claude/fsyacc-engine-error-places-2`), on `main` at `c914fea7`. It keeps its credit
line, and was pushed with a lease over `52541897`. Every check below passed on `f0054555`.

It will need rebasing onto the restart's round 3 when that lands. The restart's round 3 touches
only the engine's tests, not `engine.rs`'s moves.

## What changed for the restart

- **No raise arm:** `units.rs` replays `Event::Pop` alone, since the engine no longer has an
  `Event::Raise`.
- **No `uncertain` label:** every difference is pinned as `differs missing(…) extra(…)`, and every
  one counts against the 1% go/no-go limit.
- **Docs:** the limit's docs no longer say "for no named reason".
- **Terminals:** `engine_units` reads the terminals through `common::fcs_terminals_at` at
  `LanguageVersion::DEFAULT`, since the engine test's wrapper went in the restart.

## The count, as you asked

| Graded | Differ | Share | Limit |
|---|---|---|---|
| 724 rejected corpus files | **6** | **0.83%** | 1%: not raised |
| 14,330 grid cells | **0** | 0% | |

**The 6 corpus files:**
- the two `E_orderingOfAccessibilityKeyword` files;
- `E_InvalidAbbrevName02`;
- `E_IndexedPropertySetter01`;
- `match01.fs`;
- `E_AsModuleName.fsx`.

The first four are the ones round 3 labelled `uncertain`; each reduces an action that can raise
`RecoverableParseError`.

**Also in the manifest:** the corpus manifest pins the file count, and its one rejected non-UTF-8
file (`libCodepage.fs`) as declined. It has no byte spans to key units by, and it doesn't count
as rejected for the limit.

**Mutations, rerun on the restart:**

| Rule taken out | Corpus | Grids |
|---|---|---|
| namespace rule | 38 differ: the 1% limit fails | 1,327 cells |
| `error EOF` rule | 28 differ: the limit fails | 609 cells |

## The 1419 question, from before the restart

This was measured on round 3's engine. Its moves are the same, so it still holds, but I haven't
rerun it.
- **The 96 bodies that must be claimed:** all reduce `beginEndExpr: BEGIN typedSequentialExpr
  recover` at the `begin`. The engine's kept unit starts at the `begin`, and 2e's units agree with
  FCS on all 96. The engine settles them, with no rule.
- **The 12 that mustn't:** it would claim 10, because the declaration is that `begin`'s.
  - Only `match` and `struct` (no `beginEndExpr` reduction, no FS0553) decline.
  - The 1419 list declined the other 10 to keep a difference visible, not because the
    declaration belonged elsewhere.
- **A gap:** 2e's own matcher goes by the `BEGIN` token, not by that reduction.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

```
cargo fmt --check                                                     ok
cargo clippy --workspace --all-targets --all-features -- -D warnings  ok
cargo clippy -p borzoi-cst --lib -- -D warnings                       ok
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst   ok
the same, featureless                                                 ok
cargo test -p borzoi-cst --all-features (1369 unit, 4244 integration) ok
bash tools/ci/corpus-sweeps.sh cst                                    ok
tools/cst-grid-base.sh c914fea7 (own target directory)                ok (9 bases written, reverted)
```
