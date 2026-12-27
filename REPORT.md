# Report: 2e round 2 (#2)

**Branch:** `claude/fsyacc-units-2e`, one commit `71305fe5` on the engine's reviewed head `1408260e` (PR #2270),
on `main` at `265d09cf`. It starts from `e2ea96c0`, the parent of
`refs/reviews/claude/fsyacc-units-2e/1`, and keeps both credit lines. Round 1 of 2e's report
follows below.

## The figure

**Unchanged: 6 of 724 compared rejected files, 0.83%, the same six files.** All 14,330 grid
cells agree.

## 1. Every corpus file has a verdict, a rejection, or is listed

**The shared check:** `parser_corpus_diff::fcs_verdict(path, json)` returns `Rejects`, `Accepts`
or `None(why)`. It checks the record exactly as `classify` does:
- a record for another path, or the other kind of file, panics;
- otherwise the result is fcs-dump's own error, a malformed record, a missing status, or the
  status itself.

The engine's `grade` now uses it, so there's one function for both.

**In the units' corpus test:**
- every file is counted as accepted, rejected or neither;
- the three are pinned, and asserted to add up to the corpus;
- every file with no verdict is pinned with why.

| Accepted | Rejected | No verdict | Total |
|---|---|---|---|
| 5,670 | 725 (724 compared, 1 declined: `libCodepage.fs`, not UTF-8) | 2 (`ComparersRegression.fs`, `LargeSequential-maxtested.fs`: fcs-dump's own error) | 6,397 |

The two no-verdict files were before counted as accepted, as you said. They don't move the share.

**The grid cells** go through the same check, and a cell with no verdict would be pinned. None has.

## 2. The whole key in the manifest

A differing unit is pinned by its whole key, as `recovery::UnitKey`'s `Display` writes one, for
example `module[0]/nested@81/Let@114`. Every line of `fsyacc_units_corpus.txt` moved to that
form. Two explicit expectations in `recovered_declarations_are_fcs_s` now carry the scope too
(`module[0]/ModuleAbbrev@0`, `module[0]/nested@0/Expr@11`).

## 3. Each unclosed `begin` followed

`range_audit::unclosed_begin_body_start` works on our own parser's tree, and declines most
bodies (#1419), so it can't key the engine's units. Instead, the adjustment now walks the unit's
leading `BEGIN` terminals one by one. It takes the first body at which FCS starts a declaration,
where FCS starts none at the unit's own start.

**New cases:** `begin begin a` and `begin // c⏎  begin a` agree. With the old one-step
adjustment, `begin begin a` fails (`missing module[0]/Expr@12, extra module[0]/Expr@0`). Neither
the share nor any pin moved.

## 4. `.gitattributes`

`fsyacc_units.txt` and `fsyacc_units_corpus.txt` each have a `merge=borzoi-manifest` line.

## The audit: could this test pass while the units and F#'s declarations disagree?

1. **The record is for another file or kind, or has no verdict.** It panics, or is listed
   (1 above).
2. **The two sides read different streams.**
   - The terminals come from fcs-dump at `LanguageVersion::DEFAULT`, held to FCS's default by
     `language_features.rs`.
   - The script rule is fcs-dump's own (`is_fcs_script_path`, the restart's round 3).
3. **A unit counted twice on one side.** Compared as multisets, so it shows.
4. **A unit in the wrong enclosing module.** The scope is in the key, and now in the pinned line
   too (2 above).
5. **A start moved within trivia.** Both sides snap to the first terminal at or after the start.
   A difference of a token or more shows. One inside a token, or in trivia only, doesn't: that is
   the claim's resolution.
6. **The `begin` adjustment hides a difference.** It moves the engine's key only onto a key FCS
   has and when FCS lacks the unmoved one, and the multiset comparison then shows any second claim
   on that key.
   - It goes by the `BEGIN` token, not by the `beginEndExpr: … recover` reduction. I noted this
     before; it's still open.
   - A closed `begin` whose body FCS ranges from the body would be matched the same way. None of
     the gradings has one that differs.
7. **Ends of units.** Not graded (stated in the claim).
8. **Popped units.** Listed, not graded (stated).
9. **Namespaces and top-level modules.** Compared by ordinal only (stated).
10. **F#'s parse stops (FS0192/FS0193).** FCS's tree is then the empty input, the engine's units
    aren't, and the file is listed as differing. No corpus file is like that.
11. **Accepted files.** Not compared in the corpus (the claim is over rejected files). The grids
    compare every cell, accepted or not.
12. **The 1% limit counts too few.** Every difference counts. The denominator is the rejected
    files whose units are compared: the declined and no-verdict files are listed and left out.
13. **The two rules (namespace, `error EOF`).** Each, taken out, fails the limit (round 1).

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

```
cargo fmt --check                                                     ok
cargo clippy --workspace --all-targets --all-features -- -D warnings  ok
cargo clippy -p borzoi-cst --lib -- -D warnings                       ok
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst   ok
the same, featureless                                                 ok
cargo test -p borzoi-cst --all-features (1371 unit, 4250 integration) ok
bash tools/ci/corpus-sweeps.sh cst                                    ok
tools/cst-grid-base.sh 265d09cf (own target directory)                ok (11 bases written, reverted)
```

---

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
