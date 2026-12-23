# Valid layouts our own parser rejects

Stack `cst-valid-layouts`. Branch: `claude/night/cst-valid-layouts`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**This stack starts somewhere else.** Don't cut your branch from the common base. Start from commit `2b0d9acea9dcde33c0718c89d8aa2fa336df14cc`, the second commit of another session's branch, which this work needs: `git fetch origin claude/night/cst-recovery-units && git switch -c claude/night/cst-valid-layouts 2b0d9acea9dcde33c0718c89d8aa2fa336df14cc`. Leave that session's later commits alone.

**Why these belong together.** WHAT THE CODE DOES. `Parser::parse_module_decls` (crates/cst/src/parser/decls.rs) sets `needs_sep` after every declaration, and turns the next one into error tokens unless a layout separator came first. FCS's `moduleDefns` (pars.fsy) lets one definition follow another with nothing between them; only an expression needs a separator before or after it. The lex filter's `clause_offside_pops` also pops a non-block `let` on offside, which LexFilter.fs:1943 never does.

WHY THE EARLIER ATTEMPTS FAILED.
- `origin/claude/lexfilter-nonblock-let-offside` makes FCS's filter change for every file. On broken files the wrong pop had been producing extra OBLOCKSEP and ODECLEND tokens, and those clear `needs_sep`. Without them the loop can't take a raw `let` after a broken type's block end, and everything after it becomes errors. By its own measurement about 6,450 declarations are lost.
- `origin/claude/parser-let-rhs-leftovers` isn't about valid code. It imitates FCS's panic mode after an error in a `let` body, with a list of exceptions. By its own measurement it loses nothing `main` keeps. Its grids landed as #749; nothing else in it is needed here.
- `e-offside-recovery` has no commit of its own. Its worktree holds five uncommitted tests and no implementation. The heuristic abandoned earlier is in Stage 6 of docs/offside-diagnostics-plan.md: it accepted declarations FCS rejects.
- The two branches #558 names are gone from origin. The issue says relaxing the rule changed how nested modules recover after an error.
In each case one loop and one token stream served valid and broken files alike, so a rule for valid code also moved recovery.

WHAT CHANGES. The parser gets two readings of a file. The recovering reading is today's, unchanged. If it reports an error and FCS's rules would have decided something differently, an accepting reading runs with those rules and stops at its first error. Its tree is used only if the whole file reads cleanly; otherwise the result is today's, byte for byte. So a file that parses today keeps its tree, and a file we go on rejecting keeps every declaration it has now. What can still go wrong is accepting a file FCS rejects. V1a checks that against FCS over every grid and the corpus before the product uses the reading.

WHAT THE REVIEW CHANGED. The reviewer was right on every main point.
- V4 is cut.
- V1 is split into V1a (graded, not used) and V1b (used).
- The choice of reading no longer varies between language versions that share a shape band.
- The rules now cover a `#` directive and `let … in body`.
- The missed tests, manifests and sweeps are listed.
I also cut two more stages. V1a's check does G2's job. V3 needs no code here once C2 exists, so it is now a note for whichever lands second.

SHOULD IT WAIT FOR THE TABLE GRADER? No. A1 to A5 grade the token stream and the units recovered from broken files. This work is graded against FCS directly, and broken files keep today's result. It needs only S2, which is pushed.

WHERE TO START. Cut from 2b0d9acea (S1 and S2), not from the tip:
  git fetch --depth=3 origin 2b0d9acea9dcde33c0718c89d8aa2fa336df14cc
  git switch -c claude/night/cst-declaration-layouts FETCH_HEAD
Do the stages in order, in one session. The generated tables (A1) and A2 then don't have to land first.

WHAT BOTH STACKS EDIT.
- `filter_collect`, `FilterRun` and `Filter` in lexfilter/mod.rs: A2 (pushed), then L1 and V1a. A small merge.
- lexfilter/pushes.rs: A2 and C2 edit `module_type_pushes`; V1a edits `check_invalid_decl_in_type_defn` just above it.
- `parse_module_decls`: S2 is already underneath. No later stage of tonight's stack touches it.
- parser/mod.rs: A1 adds a module line; R2 and V1b edit `parse_tree`.
- Tests: common/mod.rs (A2, A3; L1, V1a), parser_diff_decl_sequence_grid.rs (A5; G1, L1, V1a, V1b), parser_diff_recovery.rs (A5, C2; V1a), parser_diff_module_recover_grid.rs and parser_diff_unfinished.rs (A5; V1a). common/recovery.rs is A5's and E2's; nothing here edits it.
- Later, if the tables ship: `parse_tree`, `parse_module_let` and the LetDecl arm of `clause_offside_pops` (B2, D2).

**Watch out for:**

- The maintainer decided that valid code is fixed in our own parser. The F# compiler's parser tables are only for files it rejects too, so don't use them here.
- In flight: Commits 3a76a3b31 (S1) and 2b0d9acea (S2) of `claude/night/cst-recovery-units`, both pushed. This work starts from the second, so they land first. S2 is needed for correctness: without it the accepting reading would take an attribute list with nothing after it. Nothing here waits for A1 to A5, C2 or E2.
- In flight: Stage C2 of the same stack (the unwind before `type` and `module`) is not needed, but the two interact. C2 closes the earlier declaration's block, so once both are in, V1b's rule should accept `type A = int type B = int` with no more code. Whichever lands second then moves about 64 same-line cells and `Same Line Declarations 01.fs` (parser_corpus, parser_corpus_diff, print_roundtrip_corpus and infer_corpus_dump). It must also give `recover_same_line_declaration_after_debris` in parser_diff_recovery.rs a source FCS still rejects, because its present one will parse cleanly and test nothing. Five ready tests are in the uncommitted diff of .claude/worktrees/parser-divergences: copy them, don't edit that worktree.
- In flight: Stack `cst-lexical-diagnostics` (98, 1059, 1412, 1321) edits `lexical_diagnostics` and the lines of `parse_tree` that R2 moves. Whichever lands second has a mechanical merge.
- In flight: Stack `cst-offside-patterns` (18, 19): 18 edits the MatchClauses arm of `clause_offside_pops`, L1 the LetDecl arm. 18's new error and 19's new warning are the same at every version, so they don't disturb the rule for which reading wins.
- Risk: I ran nothing. Counts come from sorting the checked-in manifests' keys, or from an issue or commit that measured them. FCS answers inferred from source are marked.
- Risk: V1a may find that a win is wrong because the first declaration alone is already wrongly accepted (what is left of #648 (A), for example). Decline that shape in the accepting rules; don't add it to a list. If declining takes more than two extra rules, stop at V1a and report.
- Risk: Where I narrowed the review's fixes: `#I "/tmp"` goes into the new grid only, not into `DECLS`. The pair grid and its base file then stay as they are while C2, A3 and A5 are working against them, and the new grid covers a directive as both first and second declaration.
- Risk: Also narrower than the review: V2 runs only the cst sweeps. If no corpus file's parse moves there, the sema and lsp sweeps have nothing new to see.
- Risk: G2 is cut. After V1b, a file is accepted either because today's reading is clean, which doesn't change, or because the accepting reading won, which V1a's assertion holds to FCS over the same recovery grids.
- Risk: At F# 8 and 9 we keep rejecting a file where a `type`, `module`, `exception` or `open` sits inside a type's body, although FCS accepts it there. From F# 10 FCS rejects it. Treating those versions alike is what keeps one tree per shape band, which the LSP's project fold relies on.
- Risk: A file whose only error is a bad `#nowarn` argument takes the accepting tree while still being reported as an error. FCS builds the same tree, but this is the one case where a file FCS rejects doesn't keep today's result exactly.
- Risk: `shape_depends_on_language_version` will be set on every file that uses one of these layouts. In a project whose language version is a guess, such a file is parsed again at the other bands. In one that switches a language feature separately from the version, the project's fold is refused. Both are sound.
- Risk: A file that uses one of these layouts and also has an unrelated syntax error behaves as it does today: the declaration after the layout is lost until the other error is fixed. That follows from claiming only files FCS accepts.
- Risk: A file using such a layout is read twice on every parse. A broken file is read again only when the second reading is wanted, and the parser then stops at its first error, though the lex filter still runs over the whole file. The lexer runs once. I have no measurement of the cost.
- Risk: Until C2, `Layout::Fcs` lacks the unwind before `type` and `module`, so same-line `type A = int type B = int` stays rejected and a wrong acceptance there is possible in principle. V1a's assertion is the check. If C2 is held because recovery loses declarations, the unwind could later go under `Layout::Fcs` alone.
- Risk: The corpus files V1b fixes may land in `range-divergent` instead of matching, if a nested module's range ends differently. Read those lines before regenerating the manifest.
- Risk: Still pinned and not covered: `extern` and `[<assembly: A>] do ()` in a type's body (about 39 cells), first declarations whose attribute is deeper than their keyword, and an expression after `[<Literal>] let L = 1`.
- Risk: Time on a 4-core machine: G1 adds about 7,000 FCS requests to an ordinary test, and `tools/cst-grid-base.sh` builds the crate a second time. V1b needs three suites of 17 to 35 minutes and three groups of sweeps. The stack file should say that the brief's 90-minute limit counts the work, not the waiting.
- Risk: Good stopping points: after V1a (nothing in the product has changed, and the reading is graded), and after V1b (all four issues settled). Leave V2 out if time is short: only grid cells need it.

**Order.** The stages are in the order they must be done. You may not reach the end; every stage leaves its crates' tests passing, so stopping early is fine.

## 1. A grid of three declarations in a row

Stage G1 of the plan for issue [557](https://github.com/WoofWare/borzoi/issues/557). Size M; tests only, pinning what we answer today.

**Claim.** A new grid grades a third declaration after each adjacent pair, and pins every cell where we differ from FCS with its kind: `we-reject`, `we-accept` or `tree`. Closed set, about 7,000 cells:
- First forms: open, type, union, exception, one-line module, `[<A>]` above an indented module, `[<Literal>] let L = 1`, `let x = 1 in`, `#I "/tmp"`, and three unfinished ones (`open`, `type T =`, `module N =`).
- Second forms: one-line let, multi-line let, open, type, exception, module, attributed module, `[<Literal>] let`, `#I "/tmp"`, `let x = 1 in ()`.
- Second's offset: same line, +1, +4, and -1 in the nested body.
- Bodies: `module M`, `module M =`, and `namespace N` for cells with no `let` or expression.
- Third: let, open, type, module or an expression, at the body's column and at the second's.

**First test.** `module M\nopen System\n    type T = int\nlet z = 0\n` must be pinned as `we-reject`. We report "unexpected token" at the type; FCS accepts the pair alone (it is a divergent cell of decl_sequence_grid.txt), and the third is separated. Two cells to generate for later stages: `module M\ntype T = int\n let x = 1\nlet z = 0\n` (both reject; FCS with FS0058, from #558) and `module M\nopen System\n    #I "/tmp"\n    ()\n` (we reject; FCS should too, since pars.fsy needs a separator before an expression).

**Done when.** The manifest is keyed `cell<TAB>kind`, and hand-changing one kind fails the test. The base file comes from `bash tools/cst-grid-base.sh 2b0d9acea9dcde33c0718c89d8aa2fa336df14cc`. That script rewrites every grid's base file, so commit only decl_sequence_third.base.txt and restore the others with `git checkout --`. The test is not `#[ignore]`d, because the script runs only ordinary tests; use `par_map`. The existing pair grid, its manifest and its base don't change. The commit gives the count of each kind.

**Files.** `crates/cst/tests/all/parser_diff_decl_sequence_grid.rs`, `crates/cst/tests/manifests/decl_sequence_third.txt`, `crates/cst/tests/manifests/decl_sequence_third.base.txt`

**Suites.** borzoi-cst

## 2. The lex filter can lay a file out as FCS does for a non-block `let`

Stage L1 of the plan for issue [557](https://github.com/WoofWare/borzoi/issues/557). Size M; no change in behaviour: manifests stay byte-identical.

**Claim.** The filter takes a `Layout`: `Recovering` (today's rule, still what `filter_collect` and the parser use) or `Fcs`, under which offside pops only a block `let`'s context, as LexFilter.fs:1943 does. `FilterRun::layouts_differ` is true exactly when the run reached a decision the two layouts take differently; when it is false their streams and diagnostics are the same. Closed set: that one rule.

**First test.** Unit test in crates/cst/src/lexfilter on `type T = int\n let x = 1\nlet z = 2\n`. Today the second `let` comes out as OBLOCKSEP then OLET, with no FS0058. Under `Layout::Fcs` it must be a raw LET with an FS0058 at it, which is what FCS gives (from #558's comments; the stream differential measures it). The arm to write is in `origin/claude/lexfilter-nonblock-let-offside`, offside_pops.rs.

**Done when.** Every existing manifest is byte-identical. Every lexfilter_diff fixture that agrees with FCS under `Recovering` also agrees under `Fcs`. The new manifest is a subset of the lines pinned today in decl_sequence_grid_streams.txt; #558 measured 322 fewer. A property over random token soup holds: `layouts_differ == false` implies identical streams and diagnostics. The remaining lines should all be the missing unwind before `type` or `module`, which is C2's; list any that aren't. Run `bash tools/ci/corpus-sweeps.sh decl-sequence-streams`, because that test is ignored.

**Files.** `crates/cst/src/lexfilter/mod.rs (`Layout`, `Filter`, `FilterRun`, a `filter_collect_as` beside `filter_collect`)`, `crates/cst/src/lexfilter/offside_pops.rs (the LetDecl arm of `clause_offside_pops` only)`, `crates/cst/src/lexfilter/undentation_tests.rs, or a new unit-test module`, `crates/cst/tests/all/common/mod.rs (`filtered_stream_divergence` and `assert_filtered_streams_match` cover both layouts)`, `crates/cst/tests/all/parser_diff_decl_sequence_grid.rs (`every_declaration_pair_streams` grades both layouts against one FCS reply)`, `crates/cst/tests/manifests/decl_sequence_grid_streams_fcs.txt`

**Suites.** borzoi-cst

## 3. The declaration loop knows what came before

Stage R1 of the plan for issue [557](https://github.com/WoofWare/borzoi/issues/557). Size M; no change in behaviour: manifests stay byte-identical.

**Claim.** `parse_module_decls` holds one value, `Boundary::{Separated, AfterDirective, AfterDefinition, AfterExpression}`, in place of `needs_sep: bool`, and every arm asks one helper whether its declaration may start. `parse_module_let` returns what it built (a definition, a definition whose follower needs no separator, or a `let … in` expression) in place of a bool.

Definitions are FCS's `moduleDefn`: let/use without a body, open, type, exception, module and extern, with or without attribute lists. A `#` directive has its own value, because today anything may follow one while FCS allows only a definition or another directive. `do`, `let … in body` and a bare expression are expressions. The helper answers exactly as `needs_sep` does today.

**First test.** No input fails today, because nothing changes. Before editing, record the debug tree and diagnostics of every cell of both sequence grids and every corpus file, in a scratch folder, and compare after. Commit a small unit test in parser/tests/structure.rs that `let x = 1 in ()` followed on its line by ` open System` is still rejected, as FCS rejects it (that pair agrees in the grid).

**Done when.** The before-and-after comparison shows no difference, and the commit says how many files and cells it covered. Every manifest is byte-identical.

**Files.** `crates/cst/src/parser/decls.rs`, `crates/cst/src/parser/expr_atom.rs (`parse_module_let`, `close_module_let_block`)`

**Deletes.**

- the eight copies of the `if needs_sep { push error; bump; continue }` block
- `needs_sep`

**Suites.** borzoi-cst

## 4. `parse_tree` lexes once, reads, then assembles

Stage R2 of the plan for issue [557](https://github.com/WoofWare/borzoi/issues/557). Size S; no change in behaviour: manifests stay byte-identical.

**Claim.** `parse_tree` becomes three steps: lex the source and collect the lexer's and the directives' errors; read the tokens under a given layout and rules, which covers the lex filter, the sign fold and the parser; assemble the `Parse`. The middle step can run twice over one lex. It runs once today, with today's rules.

**First test.** No input fails today. Use the same comparison as R1, and add signature files, a file over the tree-height limit and one over the recursion limit: those two return early from the middle of today's function. `parser/tests/depth_latch.rs` and `parser_tree_height.rs` must pass unedited.

**Done when.** The comparison shows no difference, every manifest is byte-identical, and `parse_tree` calls the reading step in one place.

**Files.** `crates/cst/src/parser/mod.rs (`parse_tree`)`, `crates/cst/src/parser/cursor.rs (`Parser::new`, `Parser::restart`)`

**Suites.** borzoi-cst

## 5. An accepting reading, graded against FCS but not used

Stage V1a of the plan for issue [557](https://github.com/WoofWare/borzoi/issues/557). Size M; no change in behaviour: manifests stay byte-identical.

**Claim.** Whenever the accepting reading wins on an implementation file or script, FCS accepts the file and builds the same tree. Closed set checked: both sequence grids, the six recovery grids, the token-deletion sample and the corpus. `parse_tree` doesn't call it yet.

THE READING. `Reading::{Recovering, Accepting}` on `Parser`. The accepting one uses `Layout::Fcs` and differs only in the declaration loop:
1. After a definition or a directive, at block depth 0, a definition or directive may start with no separator.
2. An attribute list started that way must lead a definition, and a `let … in body` started that way is an error, attributed or not.
3. After an expression nothing starts without a separator, as today.
4. A nested module whose `=` is followed by no OBLOCKBEGIN is an error. Today `parse_nested_module_body` returns silently there and relies on the missing separator to report it.
5. The first error ends the reading by draining the rest of the file, as the depth limit does, so no caller loops.

WHEN IT WINS. It has no production error, stays under the depth and height limits, and has no FS0058 error; and step one of `parse_tree` found no lexer or directive error. The nested-declaration check (`check_invalid_decl_in_type_defn`) counts as an error at every language version, not only from F# 10. `#nowarn` errors don't count: they vary by version, and FCS builds the same tree with or without them.

WHEN IT IS WANTED. The recovering reading has a production error, and either it refused a definition for want of a separator or `layouts_differ` is set.

**First test.** Pure Rust, parser/tests/structure.rs: on `namespace N\nopen System\n    type T = int\n` the accepting reading must win, with an OPEN_DECL and a type definition in N. Today nothing can say so, and `parse` reports "unexpected token". Then #556's source and both of #558's. It must not win on:
- `module M\ntype T = int\n let x = 1\nlet z = 0\n`
- `module M\nopen System\n    type T = int\n#I "/tmp" ()\n`
- `open System\n let x = 1 in ()\n`
- `module M\ntype T = int\n open System\n`, at any language version.

**Done when.** - The helper is a hard assertion with no manifest and no exception list: a win implies FCS accepts with an equal tree. If a cell fails, make the rules decline that shape.
- When both readings are clean their trees are equal, and every win was wanted.
- In shape_sensitivity.rs, the generator gains `type T = int`, `open System`, `module N =`, `[<A>]` and `#nowarn "foo"` lines. Two numbered versions in one shape band give equal trees, both from `parse` and from the accepting reading.
- Removing rule 2 or 4, letting an expression follow a directive, using `Layout::Recovering`, or limiting the nested-declaration check to F# 10 each fails a test.
- No manifest moves. The commit gives the number of wins in each grid; I expect about 2,050 in the pair grid.
- Run `bash tools/ci/corpus-sweeps.sh parser-corpus-diff recovery`, outside `nix develop`.
This is a safe place to stop.

**Files.** `crates/cst/src/parser/mod.rs (a `#[doc(hidden)] pub fn readings` returning today's parse, the accepting parse if it wins, and whether it was wanted; a cargo feature would leave the code dead in the featureless clippy run)`, `crates/cst/src/parser/cursor.rs`, `crates/cst/src/parser/decls.rs`, `crates/cst/src/lexfilter/pushes.rs (`check_invalid_decl_in_type_defn` records that it would fire, whatever the version)`, `crates/cst/src/lexfilter/mod.rs (the field on `FilterRun`)`, `crates/cst/src/parser/tests/structure.rs`, `crates/cst/tests/all/common/mod.rs (one helper taking a source and its FCS record)`, `crates/cst/tests/all/parser_diff_decl_sequence_grid.rs`, `crates/cst/tests/all/parser_diff_recovery.rs, parser_diff_module_recover_grid.rs, parser_diff_unfinished.rs, recovery_sweep.rs, parser_corpus_diff.rs (one call to the helper beside each existing `parse`; no new FCS request)`, `crates/cst/tests/all/shape_sensitivity.rs`

**Suites.** borzoi-cst

## 6. A definition may follow a definition with no separator

Stage V1b of the plan for issue [557](https://github.com/WoofWare/borzoi/issues/557). Size M; changes behaviour.

**Claim.** In an implementation file or script that FCS accepts, one definition may follow another with no separator, as FCS's `moduleDefns` allows. `parse_tree` runs the accepting reading when it is wanted and returns its tree when it wins. Otherwise the result is today's tree and errors, unchanged. Signature files never take the second reading: their loop asks for no separator.

`shape_depends_on_language_version` is set if either filter run set it, or if the accepting reading ended with no production error, whether or not it won.

**First test.** Pure Rust, parser/tests/structure.rs: `parse("namespace N\nopen System\n    type T = int\n")` must have no error. Today it reports "unexpected token"; FCS accepts it (pinned as divergent in decl_sequence_grid.txt). The guard `module M\ntype T = int\n let x = 1\nlet z = 0\n` stays rejected with today's tree.

With them write the property, in parser_diff_decl_sequence_grid.rs, over random sequences of the grid's declarations and stray tokens at random columns. If the recovering reading is clean, or the final parse has an error other than a `#nowarn` one, the final parse equals the recovering one.

**Done when.** - Every wanted win of V1a is now a clean parse, in every grid.
- No line is added to either sequence manifest. By my sorting of the pair manifest's keys, about 2,050 lines leave it.
- The recovery grids and recovery_sweep.txt move only on cells FCS accepts.
- In parser_corpus_diff.txt, RecordTypes.fs, basics-hw/test.fsx, recordResolution/test.fsx and neg25.fs leave `we-reject-fcs-accepts`, and no other file gets worse.
- A clean file, and `let x = )`, don't want the second reading.
- The shape_sensitivity properties pass with V1a's new generator lines, and fail if the flag ignores a production-clean accepting reading.
- `bash tools/ci/corpus-sweeps.sh cst sema lsp` passes, run outside `nix develop`. The night brief's finishing list leaves the sweeps out, and CI runs them. Read every moved line before regenerating.

**Files.** `crates/cst/src/parser/mod.rs (`parse_tree`, the docs of `Parse::shape_depends_on_language_version`)`, `crates/cst/src/parser/tests/structure.rs`, `crates/cst/tests/all/parser_diff_module_structure.rs`, `crates/cst/tests/all/parser_diff_decl_sequence_grid.rs`, `crates/cst/tests/all/parser_diff_bare_member_grid.rs`, `crates/cst/tests/all/parser_diff_offside_utf16_grid.rs`, `crates/cst/tests/all/shape_sensitivity.rs`, `crates/cst/tests/manifests/{decl_sequence_grid,decl_sequence_third,parser_corpus,parser_corpus_diff,print_roundtrip_corpus}.txt, which will move`, `crates/cst/tests/manifests/{module_recover_grid,recovery_sweep,accessor_coverage,version_dependence_census}.txt, which may move`, `crates/sema/tests/manifests/attr_resolution_corpus.txt (RecordTypes.fs is pinned there as `our-parse-errors`)`, `crates/sema/tests/manifests/infer_corpus_dump.txt (digests of RecordTypes.fs and neg25.fs)`, `docs/parser-recovery-oracle.md (the two readings, under "What recovery must match")`, `docs/offside-diagnostics-plan.md`, `crates/cst/AGENTS.md`

**Deletes.**

- the `#558` arm of `known` in parser_diff_bare_member_grid.rs
- the two 558 rows of `KNOWN` in parser_diff_offside_utf16_grid.rs, whose test fails once those cells agree
- Stage 6 of docs/offside-diagnostics-plan.md, after copying its tests into parser_diff_module_structure.rs: the small RecordTypes source, the attribute and type both at column 1 (both reject), and the two same-line guards (`while true do () done 42`, and an `open` on the line of a type's member)

**Settles.** [557](https://github.com/WoofWare/borzoi/issues/557), [556](https://github.com/WoofWare/borzoi/issues/556), [558](https://github.com/WoofWare/borzoi/issues/558), [20](https://github.com/WoofWare/borzoi/issues/20)

**Suites.** borzoi-cst, borzoi-sema, borzoi

## 7. A `type` or `module` straight after `let x = 1 in`

Stage V2 of the plan for issue [557](https://github.com/WoofWare/borzoi/issues/557). Size S; changes behaviour.

**Claim.** In the accepting reading, `let x = e in` followed directly by a `type` or `module` definition, on the same line or a deeper one, is a definition followed by a definition. Closed set: those two keywords, which the lex filter swallows. `open`, `exception` and `let` in that place already agree with FCS.

**First test.** Pure Rust, parser/tests/bindings.rs: `let x = 1 in type T = int\n` must read as a let definition and a type definition with no error. Today we take `T = int` as the `let`'s body, and `drain_raw_up_to` reports the swallowed `type` as an unsupported token. The cell is pinned as divergent and we reject it, so FCS accepts it.

**Done when.** The 60 or so cells whose first declaration is `let x = 1 in` and whose second starts with `type` or `module` leave the manifests. The recovering reading takes the same branch as before, but the second reading is then wanted. V1a's assertion still holds everywhere. `bash tools/ci/corpus-sweeps.sh cst` moves no corpus file. If one does move, run the sema and lsp sweeps as well.

**Files.** `crates/cst/src/parser/expr_atom.rs (`parse_module_let`: `body_follows` looks at the filtered stream only, so it takes the type's name for the body's first token)`, `crates/cst/src/parser/tests/bindings.rs`, `crates/cst/tests/manifests/decl_sequence_grid.txt`, `crates/cst/tests/manifests/decl_sequence_third.txt`

**Suites.** borzoi-cst, borzoi-sema, borzoi
