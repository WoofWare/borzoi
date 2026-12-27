# Report: 2e round 4, the narrower claim (#2)

**Branch:** `claude/fsyacc-units-2e`, one commit `1824f163` on `main` at `fb138396`. It starts from
`312dc7a6`, the parent of `refs/reviews/claude/fsyacc-units-2e/3`, which was already on today's
`main`, and keeps both credit lines. Every check below passed on `1824f163`. Round 3 follows below.

## The claim

Over the 724 rejected corpus files compared, F#'s tables, run by the engine, give the same
module-level declarations as FCS's tree, by kind and enclosing module, in all but **N = 3**. In
**M = 3** more, only a start differs. Not claimed: abbreviations, and where a declaration ends.

**The share:** 6 of 724, **0.83%** (both kinds count), under 1%, as you read it.

## The six, by F#'s source (your reading, which the pins match)

| File | Pin | Why |
|---|---|---|
| `E_InvalidAbbrevName02` | `extra(NestedModule@105, nested@105/Expr@125)` | an action raises, FCS drops the declaration |
| `E_IndexedPropertySetter01` | `extra(Expr@532)` | an action raises |
| `E_AsModuleName.fsx` | `extra(Module@0)` | lost after the parser (ParseAndCheckInputs.fs:139) |
| `E_orderingOfAccessibilityKeyword_let01` | `starts-later(Let@104→114, @151→161, @198→208)` | pars.fsy:1319 |
| `E_orderingOfAccessibilityKeyword_type01` | `starts-later(Types@102→110)` | pars.fsy:1332 |
| `match01.fs` | `starts-later(Expr@217→223)` | pars.fsy:4298 |

**The grids:** none of the 14,330 cells differs in a declaration. **106** differ only in a start:
all unclosed-`begin` cells, where FCS starts at the body (you expected about 110). They're pinned
in the exact `fsyacc_units.txt`, with no 1% assertion.

## Deleted

- **From `units.rs`:** `Path`, `path`, `qualified`, `is_star`, `is_abbreviation`, the old `rhs`,
  and the `ModuleAbbrev` branches.
- **From the tests:** `module_abbreviations_are_fcs_s`, the `begin` rule, and the grids' 1%
  assertion.

## Changed

**`RULES`, a table with no fallback.** It has 48 rows, one per production of the 13
nonterminals, each `(lhs, rhs, Makes)`. A reduction of the family with no row panics.
- `doBinding` makes `Attributes` of its free attributes, if it has any, at the binding's range
  (`mkDefnBindings`'s `attrsm`, ParseHelpers.fs:957–979), then a `Let`.
- `namedModuleDefnBlock: path` makes the path's `Expr`.
- No cell reaches either.

A child's symbol for the table comes from the reduction, the terminal's name, or `error`.

**No units when the run ends in `Threw`.**

**The enumeration test,** `every_production_of_the_module_family_has_a_row`:
- `fsyacc_tables`'s reader now keeps each action's text;
- the test holds `RULES` to pars.fsy's productions of the 13 nonterminals, set for set, with no
  duplicates;
- it pins all 48 actions in `fsyacc_units_actions.txt`, with a `.gitattributes` row.

**Comparison:**
- **Abbreviations:** F#'s `ModuleAbbrev` becomes a `NestedModule` plus an `Expr` at its path's
  first name. That position comes from FCS's own record, through a new
  `recovery::fcs_abbreviation_paths`.
  - A first try took "the first token after `=`", and was wrong for `module M =⏎    #⏎    A.B`.
- **Starts:** exact matches first. Then, parents first (FCS's scopes renamed by matched nested
  modules), the rest are paired by kind and scope, where FCS's start is inside ours and after its
  start. Each pair is listed as `starts-later(ours→FCS's)`, and counted.
- **Corpus:** the 1% assertion counts differing and starts-only files together.

## Your examples

All are in `recovered_declarations_are_fcs_s`, each with its expected pin.

**These agree:**
- round 3's three: `module M =⏎    #⏎    A.B`, ``module M = `` `` (two backticks), `A.( *; )`;
- `A.global.B`, `base.X`.

**Your three starts:**

| Source | Result |
|---|---|
| `private module N = A.B` | `starts-later(module[0]/NestedModule@0→8)`, as you said |
| `match 3` | `starts-later(module[0]/Expr@0→6)`, as you said |
| `[<A>]⏎let x = 1` | **agrees**, not a pair |

For `[<A>]⏎let x = 1`, FCS's `Let` starts at the attributes too: the binding's range takes them
in. Our `moduleDefn` starts there as well, so nothing differs. I pinned it as agreeing.

**Also pinned:** the two unclosed-`begin` cases give `Expr@0→12` and `Expr@0→19`.

## Docs

`docs/parser-recovery-oracle.md` no longer mentions `verdict`. It says what `engine` and `units`
are graded on, and what `units` doesn't claim.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

```
cargo fmt --check                                                     ok
cargo clippy --workspace --all-targets --all-features -- -D warnings  ok
cargo clippy -p borzoi-cst --lib -- -D warnings                       ok
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst   ok
the same, featureless                                                 ok
cargo test -p borzoi-cst --all-features (1371 unit, 4266 integration) ok
bash tools/ci/corpus-sweeps.sh cst                                    ok
tools/cst-grid-base.sh fb138396 (own target directory)                ok (14 bases written, reverted)
```

---

# Report: 2e round 3 (#2)

**Branch:** `claude/fsyacc-units-2e`, one commit `17c64831` on `origin/main` at `7fc3ba09` (the
engine is in, as `440c5781`, #2270). It starts from `d5c0a936`, the parent of
`refs/reviews/claude/fsyacc-units-2e/2`, and keeps both credit lines. Round 2 follows below.

## The figure

**Unchanged.** 6 of 724 compared rejected files differ (0.83%), the same six. All 14,330 grid
cells are compared, and none differs.

## 1. The start index leaves the layout's tokens out

The lex filter's tokens take a neighbour's span. Probing `module M⏎/// d⏎let a = 1⏎/// e⏎let b = 2`:
- `OBLOCKSEP` carries the XML comment's span, 25..31;
- the `let` is at 31;
- F# starts the declaration at 25.

The index of starts is now built only from the source's own tokens (`is_layout`). It leaves out:
- `OBLOCKBEGIN`, `OBLOCKEND`, `OBLOCKEND_IS_HERE`, `OBLOCKSEP`, `ODECLEND`, `OEND`,
  `ORIGHT_BLOCK_END`, `ODUMMY`, `ORESET`;
- `HIGH_PRECEDENCE_*`;
- `EOF`;
- every `*_COMING_SOON`.

The renamed keywords (`OLET`, `OTHEN`…) and `*_IS_HERE` are real tokens and stay. That source, and
the same inside a nested module, are now cells. With the layout tokens put back, they fail.

## 2. Abbreviations by the reductions, as pars.fsy's action says

F#'s rule (pars.fsy:1440–1464): `OBLOCKBEGIN moduleDefnsOrExpr oblockend` is an abbreviation when
the declarations are exactly `[SynModuleDecl.Expr(LongOrSingleIdent(false, path, None, _))]`.

**`LongOrSingleIdent`** (SyntaxTreeOps.fs:145) takes:
- an `Ident`;
- a non-optional `LongIdent`;
- a `DiscardAfterMissingQualificationAfterDot` of either.

So `A.global` is an abbreviation to F#, and `A.global.B` isn't.

**`is_abbreviation` reads what the expression's reductions build, as the actions build it:**
- **Pass-through:** `declExpr: minusExpr` (5014), `minusExpr: appExpr` (5361),
  `appExpr: atomicExpr` (5368) and `atomicExpr: identExpr` (5466) pass their child's value up.
- **Start a path:** `identExpr: ident` is an `Ident` (7181); `identExpr: opName` (7187) and
  `atomicExpr: GLOBAL` (5460) are `LongIdent`s; `BASE DOT …` (5447) starts with the `Ident` `base`.
- **Qualify** (`atomicExpr DOT atomicExprQualification`, 5443; `mkSynDot`, SyntaxTreeOps.fs:549):
  - `identOrOp`, and a bare `( * )`, extend the path;
  - `GLOBAL`, nothing, and `recover` discard (`mkSynDotMissing`, :560);
  - anything after a discard is no path.
- **The declaration list:** it's one `Expr` for `opt_attributes opt_access declExpr [topSeparators]`
  with no attributes. An access is reported and dropped (1255, 1262). It's also one `Expr` with a
  rest that makes no declaration, which can only be `opt_attributes error` with no attributes
  (1272), since every `moduleDefn` makes one.

**New test, `module_abbreviations_are_fcs_s`:**
- 5 first names (plain, `global`, `base`, `(+)`, a backticked one), crossed with 10 rests (none,
  `.B`, `.global`, `.global.B`, `.(+)`, a backticked name, `.B.C`, `.`, `.B` then an error, and
  `.( * )`), on one line and indented;
- also attributes before the path.

All agree. That's 73 abbreviations and the rest not, among them `A.global.B` and `base` alone.
`module M = A.(+)` and `A.B⏎    private`, which round 1 pinned as differences, now agree.

## 3. Popped units are gone

Nothing read `kept: false` units. The comparison filtered them out, and the abbreviation rule now
reads reductions, not popped units. So the `kept` field, the list of reductions and the popped
units are deleted, and the finding with them. Units are now only those of the tree the parse ends
with.

## 4. The grid's share is of the compared cells

The share's denominator is now the grid cells whose records have a verdict (all 14,330). The test
fails if there are none.

## The audit: every rule of `units.rs`, its source, and what holds it

"Held" means taking the rule out (each once) fails the named tests. Corpus is
`fsyacc_units_over_the_corpus`; grids is `units_over_the_recovery_grids`.

| Rule | pars.fsy | Held by |
|---|---|---|
| `implementationFile: error EOF` makes one empty anonymous module | 1145 | grids, corpus, abbreviations |
| with namespaces after it, the first fragment is no module | 1155–1169 | grids, corpus |
| `fileModuleImpl` is a `Module` | 1189 | every test |
| `moduleDefnOrDirective: hashDirective` is a `HashDirective` | 1302 | corpus |
| `moduleDefnsOrExpr`'s attributes are an `Attributes` decl | 1248–1273 | grids, corpus |
| `moduleDefnsOrExpr`'s `declExpr` is an `Expr` | 1248–1267 | every test |
| `moduleDefn: defnBindings` is a `Let` | 1311 | recovered, grids, corpus |
| `moduleDefn: hardwhiteLetBindings` is a `Let` | 1318 | recovered, grids, corpus |
| `moduleDefn: … typeKeyword …` is `Types` | 1331 | recovered, grids, corpus |
| `moduleDefn: … exconDefn` is an `Exception` | 1344 | grids, corpus |
| `moduleDefn: … moduleIntro EQUALS namedModuleDefnBlock` is a `NestedModule` or `ModuleAbbrev` | 1354 | every test, through the abbreviation rows below |
| `moduleDefn: … moduleIntro error` is a `NestedModule` | 1383 | grids, corpus |
| `moduleDefn: attributes recover` is `Attributes` | 1393 | recovered (`[<A>]` alone, new) |
| `moduleDefn: openDecl` is an `Open` | 1398 | recovered, grids, corpus |
| a nested module's units are scoped in it | 1354 / `wrappedNamedModuleDefn` 1483 | every test |
| abbreviation: a rest with no declaration | 1248, 1272 | recovered, abbreviations |
| abbreviation: attributes make it none | 1252 | abbreviations |
| abbreviation: `opName` starts a path | 7187 | abbreviations |
| abbreviation: `GLOBAL` starts a path | 5460 | recovered, abbreviations |
| abbreviation: `BASE DOT …` | 5447 | abbreviations |
| abbreviation: a missing qualification discards | 5504–5517; SyntaxTreeOps.fs:145, 560 | recovered, abbreviations |
| abbreviation: nothing after a discard | SyntaxTreeOps.fs:549–558 | abbreviations |
| abbreviation: `( * )` extends a path | 5526–5537 | abbreviations |
| test: layout tokens left out of the start index | — | recovered |
| test: each unclosed `begin` followed | pars.fsy 5595 (`beginEndExpr … recover`) | recovered |

**Rules deleted, because nothing can hold them:**
- **`moduleDefn: … doBinding`** (1325, `DO`);
- **`namedModuleDefnBlock: path`** (1478).

Both are for sources without the layout. Through fcs-dump at the default language version, the lex
filter always sends `ODO` and opens a block after `module M =`, even under `#light "off"` (probed:
the terminals still carry `OBLOCKBEGIN`). So no cell can reach them. If F# ever handed the parser
such a source, these would show as differences, not pass.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

```
cargo fmt --check                                                     ok
cargo clippy --workspace --all-targets --all-features -- -D warnings  ok (see note)
cargo clippy -p borzoi-cst --lib -- -D warnings                       ok
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-cst   ok (see note)
the same, featureless                                                 ok
cargo test -p borzoi-cst --all-features (1371 unit, 4266 integration) ok
bash tools/ci/corpus-sweeps.sh cst                                    ok
tools/cst-grid-base.sh 7fc3ba09 (own target directory)                ok (14 bases written, reverted)
```

**Note.** The gate ran on `d6cd8f7e`, where workspace clippy failed (a `for` over one element in
the new abbreviation test) and the doc build failed (a module doc linking the private
`is_abbreviation`). `17c64831` fixes both. On it I reran fmt, workspace clippy, both doc builds and
the changed test, and all pass. The full suite and sweeps above are from `d6cd8f7e`: the fix
changes no logic, only the shape of one test and one doc link.

---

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
